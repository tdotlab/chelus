package com.chelus.link;

import static com.chelus.link.Conversation.text;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Locale;
import java.util.Map;
import java.util.Set;

/**
 * The app's side of the link: sends requests, matches answers to them, and keeps conversations up to
 * date. Lives as long as the app process, so turning the phone or leaving the screen loses nothing.
 * Main thread only; {@link Later} brings what the link says over to it.
 */
public final class Chelus implements Link.Ear {

    public interface Watcher {
        /** Something about the open conversation or its state changed. */
        void changed();

        /** A different conversation is open now. */
        void opened();
    }

    /** Every command Chelus runs, in any conversation or job, for the terminal to show. */
    public interface Commands {
        void began(String step, String command, String folder, String by, String note);

        void said(String step, String text);

        void finished(String step, String how);
    }

    /** What may have to reach the person while they are doing something else. */
    public interface Bell {
        /** Called again for every question still open whenever the app is left. */
        void asked(Conversation.Ask ask);

        /** That question is answered, stopped or too old. */
        void settled(String ask);

        /** A turn ended with nobody watching. */
        void ended(long session, String words, boolean failed);

        /** A job has something to say. */
        void job(String job, String name, String words, boolean failed);

        /** The person is back in the app. */
        void back();
    }

    /** When Chelus next wants to be awake, in seconds, or 0. */
    public interface Alarm { void next(double at); }

    public interface Answer {
        /** Exactly one of the two is null. */
        void got(JSONObject result, Conversation.Problem problem);
    }

    /** Which model Chelus is set to use, and whether it can: from {@code hello} and later changes. */
    public static final class Model {
        public String provider = "", name = "", reasoning = "";
        /** What a person calls the provider. */
        public String service = "";
        /** There is a sign-in or a key for it. */
        public boolean ready;

        static Model from(JSONObject o) {
            Model m = new Model();
            if (o == null) return m;
            m.provider = text(o, "provider");
            m.service = text(o, "provider_name");
            m.name = text(o, "model");
            m.reasoning = text(o, "reasoning");
            m.ready = o.optBoolean("ready");
            return m;
        }
    }

    /** A ChatGPT sign-in: the code to type on the web, and how it went. */
    public static final class SignIn {
        public String code = "", url = "";
        /** Empty while waiting, then done, failed, expired or cancelled. */
        public String state = "";
        public String problem = "";

        public boolean waiting() { return state.isEmpty(); }
    }

    public static final class Row {
        public long id;
        public String title = "";
        public String snippet = "";
        public double updated;
    }

    public interface Rows {
        void got(List<Row> rows);
    }

    /** The answer to {@link #list}: the lines, or why there are none. */
    public interface Keeping {
        void got(List<Kept> kept, Conversation.Problem problem);
    }

    /** The answer to {@link #read}: the whole text, or why there is none. */
    public interface Reading {
        void got(String words, Conversation.Problem problem);
    }

    /** Tools that leave something behind. While one runs, Chelus is making something. */
    private static final Set<String> MAKES = new HashSet<>(Arrays.asList(
            "write_file", "edit_file", "note_write", "note_edit", "skill_manage"));

    /** A connection that comes back within this long was never worth a word. */
    static final long HUSH_MS = 5000;
    /** Chelus is brought back by itself at most once in this long, so one that keeps dying is seen. */
    static final long REVIVE_MS = 60_000;
    /** A look at what is due that isn't over by then won't be. A job that is running still counts. */
    static final long CHECK_MS = 120_000;

    /** A message typed before Chelus could take it. */
    private static final class Held {
        final String words, screen;
        final List<String> files;

        Held(String words, List<String> files, String screen) {
            this.words = words;
            this.files = files;
            this.screen = screen;
        }
    }

    /** How the phone writes a time of day. Android knows, this class does not. */
    public interface Clock { String time(double seconds); }

    private final Link link;
    private final Later main;
    private final Clock clock;
    private final Map<Long, Answer> waiting = new HashMap<>();
    /** Conversations with a turn under way, plus the open one. Events reach them while unseen. */
    private final Map<Long, Conversation> live = new HashMap<>();
    private final Map<Long, Conversation.Ask> asks = new HashMap<>();
    /** Which turn runs in which conversation. */
    private final Map<Long, String> busy = new HashMap<>();
    /** Turns that can't reach the model and will try again. */
    private final Set<String> retrying = new HashSet<>();
    /** Turns whose first lost connection hasn't been mentioned, with the event that would say it. */
    private final Map<String, JSONObject> hushed = new HashMap<>();
    /** Steps under way that are writing something, and whose conversation each is in. */
    private final Map<String, Long> making = new HashMap<>();
    private final Set<String> jobs = new HashSet<>();
    private long requests;
    private String folder;
    private Watcher watcher;
    private Commands commands;
    private Runnable activity;
    private Bell bell;
    private Alarm alarm;
    private Runnable packages;
    /** To do as soon as Chelus is there. */
    private final List<Runnable> onceUp = new ArrayList<>();
    /** Looks at what is due that haven't ended, by number, 0 for none. */
    private int checking, checks;
    /** A package is being added or removed. */
    private boolean changingPackages;
    /** The last thing the package manager said. */
    public String packageLine = "";
    /** Goes up whenever a job starts or ends, so a page about jobs knows to look again. */
    public int jobNews;
    private boolean started, greeted, front, revived;
    /** Counts starts, so an answer to an earlier one is known for what it is. */
    private int starts;
    private Held held;
    /** Conversations Chelus was working in when it went away. */
    private final Set<Long> cut = new HashSet<>();
    private JSONObject battery;

    public Conversation open = new Conversation(0);
    public String version = "";
    public Model model = new Model();
    /** The models last listed, or null when nobody asked since the service changed. */
    private Models offered;
    /** The sign-in under way or last tried, or null. */
    public SignIn signIn;
    public boolean connected;
    /** It was there and is gone, or never answered properly. Not connected and not lost is starting up. */
    public boolean lost;

    public Chelus(Link link, Later main, Clock clock, String home) {
        this.link = link;
        this.main = main;
        this.clock = clock;
        folder = home;
    }

    public void watch(Watcher w) { watcher = w; }

    public void commands(Commands c) { commands = c; }

    /** Does nothing if another screen has taken over since. */
    public void unwatch(Watcher w) { if (watcher == w) watcher = null; }

    /** Called on every change, screen or no screen, so the app can stay awake while there is work. */
    public void onActivity(Runnable r) { activity = r; }

    /** Hears what may be worth a notification. */
    public void bell(Bell b) { bell = b; }

    public void alarm(Alarm a) { alarm = a; }

    public void start() {
        started = true;
        lost = false;
        connected = false;
        greeted = false;
        int mine = ++starts;
        link.start(this);
        request("hello", json("protocol", 1, "app", "0.1", "folder", folder), (r, p) -> {
            if (mine != starts) return;
            if (r == null) { lost = true; open.cutOff(p); tell(); return; }
            connected = true;
            greeted = true;
            version = r.optString("chelus");
            model = Model.from(r.optJSONObject("model"));
            JSONObject why = r.optJSONObject("model") == null ? null : r.optJSONObject("model").optJSONObject("problem");
            if (why != null) model.ready = false;
            JSONArray running = r.optJSONArray("running");
            for (int i = 0; running != null && i < running.length(); i++) {
                JSONObject t = running.optJSONObject(i);
                if (t != null) busy.put(t.optLong("session"), t.optString("turn"));
            }
            if (battery != null) request("device.battery", battery, (x, y) -> {});
            JSONArray a = r.optJSONArray("approvals");
            for (int i = 0; a != null && i < a.length(); i++) {
                Conversation.Ask ask = new Conversation.Ask(a.optJSONObject(i));
                asks.put(ask.session, ask);
                if (bell != null && !front) bell.asked(ask);
            }
            // Back to where the person was, if there was such a place.
            long latest = r.optLong("session");
            if (open.id > 0 && open.id != latest) openChat(open.id, latest);
            else openChat(latest);
            List<Runnable> now = new ArrayList<>(onceUp);
            onceUp.clear();
            for (Runnable what : now) what.run();
            tell();
        });
        tell();
    }

    /**
     * Starts Chelus again if it's gone, or with {@code anyway} even if it isn't. The conversation
     * stays on screen meanwhile, and the same one is open afterwards.
     */
    public void restart(boolean anyway) {
        if (!started || !lost && !anyway) return;
        link.stop();
        connected = greeted = false;
        starts++;
        noteWork();
        List<Answer> left = new ArrayList<>(waiting.values());
        forget();
        open.quiet();
        start();
        for (Answer a : left) a.got(null, away());
    }

    /** The screen came to the front, or left it. */
    public void front(boolean now) {
        front = now;
        if (bell != null) {
            if (now) bell.back();
            else for (Conversation.Ask a : asks.values()) bell.asked(a);
        }
        if (!now) {
            // A job made in the terminal is news to it, and the alarm has to know before the phone sleeps.
            if (connected) request("job.check", new JSONObject(), (r, p) -> {});
            return;
        }
        // Android may have ended Chelus, and its connections, while the app was away.
        if (lost) restart(false);
        else wake();
    }

    /** The way to the network may have changed: old connections are no good, and waiting is over. */
    public void wake() { if (connected) request("device.wake", new JSONObject(), (r, p) -> {}); }

    private void whenUp(Runnable what) {
        if (connected) what.run();
        else {
            onceUp.add(what);
            if (lost) restart(false);
        }
    }

    /**
     * Has Chelus run what is due, starting it first if need be. {@link #holding} stays true until that
     * is over, so the phone can go back to sleep then.
     */
    public void check() {
        int mine = checking = ++checks;
        main.after(CHECK_MS, () -> {
            if (checking != mine) return;
            checking = 0;
            tell();
        });
        whenUp(() -> request("job.check", new JSONObject(), (r, p) -> {
            if (r == null) checking = 0;
            tell();
        }));
        tell();
    }

    /** Answers a question by its id, from outside the conversation it was asked in. */
    public void answer(String ask, String choice) {
        whenUp(() -> request("approval.answer", json("id", ask, "choice", choice), (r, p) -> {
            // Too late, or answered already: either way there is nothing left to press.
            if (r == null && bell != null) bell.settled(ask);
        }));
    }

    /** Opens a conversation now, or once Chelus is there. */
    public void show(long session) {
        if (connected) openChat(session);
        else if (open.id != session) open = new Conversation(session);
    }

    private void noteWork() {
        cut.addAll(busy.keySet());
        if (open.turn != null) cut.add(open.id);
        // These wait for an answer, and still will when Chelus is back.
        cut.removeAll(asks.keySet());
    }

    /** Everything that was only true of the program that is gone. */
    private void forget() {
        retrying.clear();
        hushed.clear();
        making.clear();
        jobs.clear();
        changingPackages = false;
        busy.clear();
        asks.clear();
        waiting.clear();
        live.clear();
        if (signIn != null && signIn.waiting()) {
            signIn.state = "failed";
            signIn.problem = "Chelus stopped before the sign-in finished.";
        }
    }

    // ---- What the screens ask for

    public void openChat(long id) { openChat(id, 0); }

    /** With another to open if this one is gone, or 0. */
    private void openChat(long id, long otherwise) {
        Conversation running = live.get(id);
        if (running != null && running.turn != null) { settle(running); return; }
        request("chat.open", json("session", id, "limit", 100), (r, p) -> {
            if (r == null && otherwise > 0) { openChat(otherwise); return; }
            if (r == null) { open.problem(p); tell(); return; }
            Conversation c = new Conversation(id);
            c.load(r);
            c.ask = asks.get(id);
            c.turn = busy.get(id);
            if (cut.remove(id) && c.turn == null && c.ask == null)
                c.problem(new Conversation.Problem("cut", "Chelus was stopped in the middle of this.", 0));
            settle(c);
        });
    }

    private void settle(Conversation c) {
        if (open.turn == null) live.remove(open.id);
        open = c;
        live.put(c.id, c);
        if (watcher != null) watcher.opened();
        if (held == null || !connected) return;
        Held h = held;
        held = null;
        send(h.words, h.files, h.screen);
    }

    /** A message is waiting for Chelus to be there. */
    public boolean holdsMessage() { return held != null; }

    public void newChat() {
        if (!connected) return;
        request("chat.new", new JSONObject(), (r, p) -> {
            if (r == null) { open.problem(p); tell(); return; }
            openChat(r.optLong("session"));
        });
    }

    public void chats(String query, Rows rows) {
        request("chat.list", json("limit", 100, "query", query), (r, p) -> {
            List<Row> out = new ArrayList<>();
            JSONArray a = r == null ? null : r.optJSONArray("sessions");
            for (int i = 0; a != null && i < a.length(); i++) {
                JSONObject o = a.optJSONObject(i);
                if (o == null) continue;
                Row row = new Row();
                row.id = o.optLong("id");
                row.title = text(o, "title");
                row.snippet = text(o, "snippet");
                row.updated = o.optDouble("updated", 0);
                out.add(row);
            }
            rows.got(out);
        });
    }

    /** Tells Chelus which folder the terminal is in, so "here" means the same to both. */
    public void folder(String path) {
        if (connected) request("shell.folder", json("path", path), (r, p) -> {});
        folder = path;
    }

    public void send(String words, List<String> files) { send(words, files, null); }

    /** With what the person wants to ask about from the terminal, or null. */
    public void send(String words, List<String> files, String screen) {
        StringBuilder text = new StringBuilder(words);
        if (!files.isEmpty()) {
            text.append(words.isEmpty() ? Conversation.FILES.trim() + "\n" : Conversation.FILES);
            for (int i = 0; i < files.size(); i++) text.append(i == 0 ? "" : "\n").append(files.get(i));
        }
        open.you(text.toString()).screen = screen == null ? "" : folder;
        if (!connected) {
            // It goes out once Chelus is up and the conversation is open again.
            held = new Held(words, new ArrayList<>(files), screen);
            if (lost) restart(false);
            tell();
            return;
        }
        dispatch(open, text.toString(), files, screen);
    }

    /** Sends the last thing the person said again, without repeating it on screen. */
    public void retry() {
        if (lost) {
            restart(false);
            return;
        }
        Conversation to = open;
        for (int i = to.items.size() - 1; i >= 0; i--) {
            Conversation.Item it = to.items.get(i);
            if (it.kind != Conversation.Kind.YOU) continue;
            int last = to.items.size() - 1;
            if (to.items.get(last).kind == Conversation.Kind.PROBLEM) to.items.remove(last);
            String text = it.text + (it.files.isEmpty() ? "" : Conversation.FILES + String.join("\n", it.files));
            dispatch(to, text, it.files, null);
            return;
        }
    }

    private void dispatch(Conversation to, String text, List<String> files, String screen) {
        JSONObject o = json("session", to.id, "text", text);
        for (String f : files) if (picture(f)) {
            put(o, "image", json("path", f));
            break;
        }
        if (screen != null) put(o, "terminal", json("text", screen, "folder", folder));
        // The button turns into Stop at once. The real id follows with the answer or the first event.
        to.turn = "";
        request("chat.send", o, (r, p) -> {
            if (r != null) to.started(r.optString("turn"));
            else {
                if ("".equals(to.turn)) to.turn = null;
                to.problem(p);
            }
            if ("".equals(to.turn)) to.turn = null;
            tell();
        });
        tell();
    }

    private static boolean picture(String path) {
        String p = path.toLowerCase(Locale.ROOT);
        return p.endsWith(".jpg") || p.endsWith(".jpeg") || p.endsWith(".png") || p.endsWith(".webp") || p.endsWith(".gif");
    }

    public void stopTurn() { request("chat.stop", json("session", open.id), (r, p) -> {}); }

    public void answer(Conversation.Ask ask, String choice) {
        request("approval.answer", json("id", ask.id, "choice", choice), (r, p) -> {
            if (r != null) return;
            open.problem(p);
            if (open.ask == ask) open.ask = null;
            asks.remove(ask.session, ask);
            tell();
        });
    }

    // ---- The model

    /** Any request whose answer a screen reads for itself: keys, models, signing out. */
    public void call(String method, JSONObject params, Answer a) {
        if (!connected) { a.got(null, away()); return; }
        boolean changes = method.equals("package.apply");
        if (changes) {
            changingPackages = true;
            packageLine = "";
        }
        request(method, params, (r, p) -> {
            if (changes) changingPackages = false;
            if (r != null && r.optJSONObject("model") != null) model = Model.from(r.optJSONObject("model"));
            // Another service has other models, and so may another key.
            if (r != null && (method.equals("key.save") || method.equals("provider.use"))) offered = null;
            if (r != null && method.equals("signin.out")) {
                signIn = null;
                if (model.provider.equals("codex")) model.ready = false;
            }
            a.got(r, p);
            tell();
        });
    }

    /** The models last listed for the service in use, or null. */
    public Models offered() { return offered != null && offered.provider.equals(model.provider) ? offered : null; }

    /** Asks which models there are. {@link #offered()} then has them. */
    public void listModels(Answer a) {
        String provider = model.provider;
        call("model.list", new JSONObject(), (r, p) -> {
            if (r != null) offered = new Models(provider, r);
            a.got(r, p);
        });
    }

    /** Changes the model, the reasoning level or both. Null leaves one as it is. */
    public void choose(String name, String reasoning, Answer a) {
        JSONObject o = new JSONObject();
        try {
            if (name != null) o.put("model", name);
            if (reasoning != null) o.put("reasoning", reasoning);
        } catch (JSONException e) {
            throw new IllegalStateException(e);
        }
        call("model.set", o, a);
    }

    /** Starts a ChatGPT sign-in. {@link #signIn} then holds the code, and later how it went. */
    public void signIn(Answer a) {
        call("signin.start", new JSONObject(), (r, p) -> {
            if (r != null) {
                signIn = new SignIn();
                signIn.code = text(r, "code");
                signIn.url = text(r, "url");
            }
            a.got(r, p);
        });
    }

    public void cancelSignIn() {
        if (signIn == null || !signIn.waiting()) return;
        signIn.state = "cancelled";
        call("signin.cancel", new JSONObject(), (r, p) -> {});
    }

    private void signedIn(JSONObject o) {
        if (signIn == null) return;
        signIn.state = text(o, "state");
        JSONObject error = o.optJSONObject("error");
        signIn.problem = error == null ? "" : text(error, "message");
        if (o.optJSONObject("model") != null) model = Model.from(o.optJSONObject("model"));
    }

    /** The phone's battery, which only Android knows. Chelus's battery tool answers from it. */
    public void battery(int percent, boolean charging, double temperature) {
        battery = json("percent", percent, "charging", charging, "temperature", temperature);
        if (connected) request("device.battery", battery, (r, p) -> {});
    }

    /** True while losing the app's process would lose work: a turn, a job, a package or a sign-in under way. */
    public boolean holding() {
        return checking != 0 || connected && (working() || changingPackages || signIn != null && signIn.waiting());
    }

    /** Whether that job is running now. */
    public boolean runs(String job) { return jobs.contains(job); }

    public boolean busy(long session) { return busy.containsKey(session); }

    public boolean asking(long session) { return asks.containsKey(session); }

    // ---- What Chelus is doing, over all its conversations and jobs

    /** Some conversation is waiting for an OK. */
    public boolean anyAsking() { return !asks.isEmpty(); }

    /** Not heard from yet, or waiting to try the model again. */
    public boolean reaching() { return !connected && !lost || !retrying.isEmpty(); }

    /** A turn or a job is under way. One that waits for an OK isn't working. */
    public boolean working() {
        if (!jobs.isEmpty()) return true;
        for (long session : busy.keySet()) if (!asks.containsKey(session)) return true;
        return open.turn != null && !asks.containsKey(open.id);
    }

    public boolean making() {
        for (long session : making.values()) if (!asks.containsKey(session)) return true;
        return false;
    }

    // ---- What Chelus keeps

    /** One of memory.list, note.list, skill.list or job.list. */
    public void list(String method, Keeping to) {
        if (!connected) { to.got(null, away()); return; }
        request(method, new JSONObject(), (r, p) -> to.got(r == null ? null : Kept.from(method, r), p));
    }

    /** note.read or skill.read. */
    public void read(String method, String name, Reading to) {
        if (!connected) { to.got(null, away()); return; }
        request(method, json("name", name), (r, p) -> to.got(r == null ? null : text(r, "text"), p));
    }

    private Conversation.Problem away() {
        return new Conversation.Problem("gone", lost ? "Chelus isn't running." : "Chelus is still starting.", 0);
    }

    /** Hears about every new {@link #packageLine}. */
    public void onPackages(Runnable r) { packages = r; }

    // ---- What arrives

    @Override
    public void line(String json) { main.after(0, () -> take(json)); }

    @Override
    public void closed(String why) {
        main.after(0, () -> {
            boolean was = connected, busyNow = working() || signIn != null && signIn.waiting();
            connected = false;
            greeted = false;
            lost = true;
            starts++;
            noteWork();
            // Whoever is still waiting for an answer gets one.
            List<Answer> left = new ArrayList<>(waiting.values());
            forget();
            // Nobody has to hear that an idle Chelus was ended. It is back before it's needed.
            if (was && !busyNow) open.quiet();
            else open.cutOff(new Conversation.Problem("gone", why, 0));
            for (Answer a : left) a.got(null, away());
            if (was && front && !revived) {
                revived = true;
                main.after(REVIVE_MS, () -> revived = false);
                restart(false);
            } else tell();
        });
    }

    private void take(String line) {
        JSONObject o;
        try {
            o = new JSONObject(line);
        } catch (JSONException e) {
            return; // Not ours. A stray print on the pipe must not take the app down.
        }
        String event = o.optString("event");
        if (event.isEmpty()) {
            Answer a = waiting.remove(o.optLong("id"));
            if (a == null) return;
            JSONObject r = o.optJSONObject("result");
            if (r != null || !o.has("error")) a.got(r == null ? new JSONObject() : r, null);
            else a.got(null, Conversation.Problem.from(o.optJSONObject("error")));
            return;
        }
        JSONObject asked = o.optJSONObject("approval");
        long session = event.equals("approval.asked") && asked != null ? Conversation.session(asked) : Conversation.session(o);
        switch (event) {
            case "signin.state":
                signedIn(o);
                tell();
                return;
            case "background.done":
                open.note(text(o, "text"));
                tell();
                return;
            case "job.next":
                // A look at what is due always ends with this one.
                if (alarm != null) alarm.next(o.isNull("at") ? 0 : o.optDouble("at", 0));
                checking = 0;
                tell();
                return;
            case "package.output": {
                for (String l : text(o, "text").split("[\r\n]+")) if (!l.trim().isEmpty()) packageLine = l.trim();
                if (packages != null) packages.run();
                return;
            }
            case "turn.start": busy.put(session, o.optString("turn")); break;
            case "turn.done": case "turn.stopped": case "turn.failed":
                busy.remove(session);
                asks.remove(session);
                making.values().removeIf(s -> s == session);
                if (bell != null && !front && !event.equals("turn.stopped")) {
                    JSONObject error = o.optJSONObject("error");
                    bell.ended(session, error == null ? text(o, "reply") : text(error, "message"), error != null);
                }
                break;
            case "step.start":
                if (MAKES.contains(o.optString("tool"))) making.put(o.optString("step"), session);
                break;
            case "step.end": making.remove(o.optString("step")); break;
            case "job.start":
                jobs.add(o.optString("job"));
                jobNews++;
                break;
            case "approval.asked": {
                if (asked == null) return;
                Conversation.Ask ask = new Conversation.Ask(asked);
                asks.put(session, ask);
                if (bell != null && !front) bell.asked(ask);
                break;
            }
            case "approval.closed":
                asks.remove(session);
                if (bell != null) bell.settled(o.optString("id"));
                break;
            case "job.done": {
                jobs.remove(o.optString("job"));
                jobNews++;
                making.values().removeIf(s -> s == session);
                String said = text(o, "text");
                JSONObject trouble = o.optJSONObject("error");
                if (bell != null && !front) {
                    if (trouble != null) bell.job(o.optString("job"), text(o, "name"), text(trouble, "message"), true);
                    else if (!said.isEmpty() && !o.optString("status").equals("silent"))
                        bell.job(o.optString("job"), text(o, "name"), said, false);
                }
                if (said.isEmpty() || o.optString("status").equals("silent")) { tell(); return; }
                open.job(text(o, "name") + ", " + clock.time(o.optDouble("finished_at", 0)), said);
                tell();
                return;
            }
            default:
        }
        if (event.equals("turn.waiting")) {
            if (hush(o)) return;
            retrying.add(o.optString("turn"));
        } else if (o.has("turn")) {
            // Anything more from a turn means it is no longer waiting.
            retrying.remove(o.optString("turn"));
            hushed.remove(o.optString("turn"));
        }
        command(event, o);
        Conversation c = live.get(session);
        if (c == null && event.equals("notice")) c = open;
        if (c == null) { tell(); return; }
        boolean changed = c.apply(o);
        if (c.turn == null && c != open) live.remove(session);
        if (changed && c == open || !event.endsWith(".delta")) tell();
    }

    /**
     * A phone that just woke up, or changed networks, often needs a second try. The first lost
     * connection of a turn is kept quiet, unless it is still lost a few seconds later or fails again.
     */
    private boolean hush(JSONObject o) {
        String turn = o.optString("turn");
        JSONObject why = o.optJSONObject("error");
        String type = why == null ? "offline" : why.optString("type");
        if (retrying.contains(turn) || hushed.remove(turn) != null) return false;
        if (o.optBoolean("said") || !type.equals("offline") && !type.equals("timeout")) return false;
        hushed.put(turn, o);
        main.after(HUSH_MS, () -> {
            if (hushed.get(turn) != o) return;
            put(o, "said", true);
            hushed.remove(turn);
            take(o.toString());
        });
        return true;
    }

    private void command(String event, JSONObject o) {
        if (commands == null) return;
        String step = o.optString("step");
        switch (event) {
            case "step.start": {
                String command = text(o, "command");
                if (command.isEmpty()) return;
                JSONObject ok = o.optJSONObject("approval");
                String note = "";
                if (ok != null) {
                    String choice = ok.optString("choice");
                    note = (choice.equals("once") ? "allowed once" : choice.equals("session") ? "allowed in this chat"
                            : choice.equals("always") ? "always allowed" : "allowed") + ", " + clock.time(ok.optDouble("at", 0));
                }
                commands.began(step, command, text(o, "folder"), o.optString("by", "chelus"), note);
                break;
            }
            case "step.output": commands.said(step, text(o, "text")); break;
            case "step.end": {
                int code = o.optInt("exit_code", 0);
                String status = o.optString("status");
                commands.finished(step, status.equals("stopped") ? "stopped" : code != 0 ? "exit " + code : "");
                break;
            }
            default:
        }
    }

    private void tell() {
        if (watcher != null) watcher.changed();
        if (activity != null) activity.run();
    }

    private void request(String method, JSONObject params, Answer a) {
        // Chelus must hear hello first, and before start() there is nobody to hear anything.
        if (!greeted && !method.equals("hello")) { a.got(null, away()); return; }
        long id = ++requests;
        waiting.put(id, a);
        link.write(json("id", id, "method", method, "params", params).toString());
    }

    public static JSONObject json(Object... pairs) {
        JSONObject o = new JSONObject();
        for (int i = 0; i + 1 < pairs.length; i += 2) put(o, (String) pairs[i], pairs[i + 1]);
        return o;
    }

    public static void put(JSONObject o, String key, Object value) {
        try {
            o.put(key, value);
        } catch (JSONException e) {
            throw new IllegalArgumentException(key, e);
        }
    }
}
