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
public final class Chelus {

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

    public interface Answer {
        /** Exactly one of the two is null. */
        void got(JSONObject result, Conversation.Problem problem);
    }

    /** Which model does the thinking. */
    public static final class Model {
        public final String provider, name, reasoning;
        /** False until there is a key or a sign-in for it. */
        public final boolean ready;
        /** Why it isn't ready, or null. */
        public final Conversation.Problem problem;

        Model(JSONObject o) {
            provider = text(o, "provider");
            name = text(o, "model");
            reasoning = text(o, "reasoning");
            problem = o.has("problem") ? Conversation.Problem.from(o.optJSONObject("problem")) : null;
            ready = o.optBoolean("ready", true);
        }
    }

    /** How the sign-in that was started ended: "done", or the problem. */
    public interface SignIn {
        void ended(String state, Conversation.Problem problem);
    }

    /** A message that is waiting for Chelus to be there. */
    private static final class Held {
        String words, screen;
        List<String> files;
    }

    /** Dying again this soon after a start means it won't get better by itself. */
    private static final long SOON_S = 20;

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
    /** Steps under way that are writing something, and whose conversation each is in. */
    private final Map<String, Long> making = new HashMap<>();
    private final Set<String> jobs = new HashSet<>();
    private long requests;
    private String folder;
    private Watcher watcher;
    private Commands commands;
    private SignIn signIn;
    private Runnable work;
    private final List<Held> held = new ArrayList<>();
    /** What ended a turn halfway, to say so once the conversation is back. */
    private Conversation.Problem cut;
    /** Goes up with every start, so an answer or an ending from an earlier one is told apart. */
    private int life;
    private boolean started;
    private long startedAt = -SOON_S;

    public Conversation open = new Conversation(0);
    public final boolean standIn;
    public String version = "";
    public boolean connected;
    /** It was there and is gone, or never answered properly. Not connected and not lost is starting up. */
    public boolean lost;
    /** Why it is lost, or null. */
    public Conversation.Problem trouble;
    /** Null until Chelus has said. The stand-in has none. */
    public Model model;

    public Chelus(Link link, Later main, Clock clock, String home) {
        this.link = link;
        this.main = main;
        this.clock = clock;
        folder = home;
        standIn = link.pretends();
    }

    public void watch(Watcher w) { watcher = w; }

    /** Hears about every change, whether a screen is up or not. */
    public void onWork(Runnable r) { work = r; }

    public void commands(Commands c) { commands = c; }

    /** Does nothing if another screen has taken over since. */
    public void unwatch(Watcher w) { if (watcher == w) watcher = null; }

    public void start() {
        started = true;
        startedAt = seconds();
        lost = false;
        trouble = null;
        int mine = ++life;
        link.start(new Link.Ear() {
            @Override public void line(String json) { main.after(0, () -> { if (mine == life) take(json); }); }

            @Override public void closed(String why) { main.after(0, () -> { if (mine == life) ended(why); }); }
        });
        request("hello", json("protocol", 1, "app", "0.1", "folder", folder), (r, p) -> {
            if (r == null) { gone(p, false); return; }
            connected = true;
            version = r.optString("chelus");
            learn(r);
            JSONArray a = r.optJSONArray("approvals");
            for (int i = 0; a != null && i < a.length(); i++) {
                Conversation.Ask ask = new Conversation.Ask(a.optJSONObject(i));
                asks.put(ask.session, ask);
            }
            JSONArray on = r.optJSONArray("running");
            for (int i = 0; on != null && i < on.length(); i++) {
                JSONObject o = on.optJSONObject(i);
                if (o != null) busy.put(o.optLong("session"), o.optString("turn"));
            }
            // After a restart the person stays where they were.
            openChat(open.id != 0 ? open.id : r.optLong("session"));
        });
        tell();
    }

    /** False until the tools it needs are there. */
    public boolean started() { return started; }

    /** Starts Chelus if it isn't there. Nothing happens if it is, or if it is on its way. */
    public void wake() { if (started && !connected && lost) start(); }

    private static long seconds() { return System.nanoTime() / 1_000_000_000L; }

    /** An answer that says which model is in use now. */
    private void learn(JSONObject r) {
        JSONObject m = r.optJSONObject("model");
        if (m != null) model = new Model(m);
    }

    // ---- What the screens ask for

    public void openChat(long id) {
        if (!connected) return;
        Conversation running = live.get(id);
        if (running != null && running.turn != null) { settle(running); return; }
        request("chat.open", json("session", id, "limit", 100), (r, p) -> {
            if (r == null) {
                open.problem(p);
                deliver();
                tell();
                return;
            }
            Conversation c = new Conversation(id);
            c.load(r);
            c.ask = asks.get(id);
            c.turn = busy.get(id);
            if (cut != null && c.ask == null && c.turn == null && id == open.id) c.problem(cut);
            cut = null;
            settle(c);
        });
    }

    private void settle(Conversation c) {
        if (open.turn == null) live.remove(open.id);
        open = c;
        live.put(c.id, c);
        deliver();
        if (watcher != null) watcher.opened();
    }

    /** Sends what the person said while Chelus wasn't there. */
    private void deliver() {
        List<Held> now = new ArrayList<>(held);
        held.clear();
        for (Held h : now) send(h.words, h.files, h.screen);
    }

    public void newChat() {
        if (!connected) { wake(); return; }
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
            Held h = new Held();
            h.words = words;
            h.files = new ArrayList<>(files);
            h.screen = screen;
            held.add(h);
            wake();
            tell();
            return;
        }
        dispatch(open, text.toString(), files, screen);
    }

    /** Sends the last thing the person said again, without repeating it on screen. */
    public void retry() {
        if (!connected) { wake(); return; }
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

    // ---- The model

    /** One of the setup requests. An answer that names the model in use is taken note of here. */
    public void setUp(String method, JSONObject params, Answer to) {
        if (!connected) { to.got(null, away()); return; }
        request(method, params, (r, p) -> {
            if (r != null) {
                learn(r);
                tell();
            }
            to.got(r, p);
        });
    }

    /** Who hears how a sign-in ended. There is one at a time. */
    public void onSignIn(SignIn s) { signIn = s; }

    private static Conversation.Problem away() { return new Conversation.Problem("gone", "Chelus isn't running.", 0); }

    // ---- What arrives

    /** The other end went away by itself. */
    private void ended(String why) {
        // Android may have ended it to get memory back. Once is an accident; twice in a row is not.
        boolean again = !standIn && seconds() - startedAt > SOON_S;
        gone(new Conversation.Problem("gone", why, 0), again);
        if (again) start();
    }

    private void gone(Conversation.Problem why, boolean again) {
        connected = false;
        lost = true;
        trouble = why;
        retrying.clear();
        making.clear();
        jobs.clear();
        busy.clear();
        asks.clear();
        waiting.clear();
        live.clear();
        // What was said into the void stays on screen, with the reason under it.
        if (open.turn != null) cut = why;
        if (open.turn != null || !held.isEmpty() || !again && !open.items.isEmpty()) open.cutOff(why);
        open.ask = null;
        held.clear();
        if (signIn != null) signIn.ended("failed", why);
        tell();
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
        if (event.equals("signin.state")) {
            learn(o);
            if (signIn != null) signIn.ended(o.optString("state"),
                    o.has("error") ? Conversation.Problem.from(o.optJSONObject("error")) : null);
            tell();
            return;
        }
        if (event.equals("background.done")) {
            open.note(text(o, "text"));
            tell();
            return;
        }
        JSONObject asked = o.optJSONObject("approval");
        long session = event.equals("approval.asked") && asked != null ? Conversation.session(asked) : Conversation.session(o);
        switch (event) {
            case "turn.start": busy.put(session, o.optString("turn")); break;
            case "turn.done": case "turn.stopped": case "turn.failed":
                busy.remove(session);
                asks.remove(session);
                making.values().removeIf(s -> s == session);
                break;
            case "step.start":
                if (MAKES.contains(o.optString("tool"))) making.put(o.optString("step"), session);
                break;
            case "step.end": making.remove(o.optString("step")); break;
            case "job.start": jobs.add(o.optString("job")); break;
            case "approval.asked":
                if (asked == null) return;
                asks.put(session, new Conversation.Ask(asked));
                break;
            case "approval.closed": asks.remove(session); break;
            case "job.done": {
                jobs.remove(o.optString("job"));
                making.values().removeIf(s -> s == session);
                String said = text(o, "text");
                if (said.isEmpty() || o.optString("status").equals("silent")) { tell(); return; }
                open.job(text(o, "name") + ", " + clock.time(o.optDouble("finished_at", 0)), said);
                tell();
                return;
            }
            default:
        }
        // Anything more from a turn means it is no longer waiting.
        if (event.equals("turn.waiting")) retrying.add(o.optString("turn"));
        else if (o.has("turn")) retrying.remove(o.optString("turn"));
        command(event, o);
        Conversation c = live.get(session);
        if (c == null && event.equals("notice")) c = open;
        if (c == null) { tell(); return; }
        boolean changed = c.apply(o);
        if (c.turn == null && c != open) live.remove(session);
        if (changed && c == open || !event.endsWith(".delta")) tell();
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
        if (work != null) work.run();
        if (watcher != null) watcher.changed();
    }

    private void request(String method, JSONObject params, Answer a) {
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
