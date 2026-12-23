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

    private interface Answer {
        /** Exactly one of the two is null. */
        void got(JSONObject result, Conversation.Problem problem);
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

    public Conversation open = new Conversation(0);
    public final boolean standIn;
    public String version = "";
    public boolean connected;
    /** It was there and is gone, or never answered properly. Not connected and not lost is starting up. */
    public boolean lost;

    public Chelus(Link link, Later main, Clock clock, String home) {
        this.link = link;
        this.main = main;
        this.clock = clock;
        folder = home;
        standIn = link.pretends();
    }

    public void watch(Watcher w) { watcher = w; }

    public void commands(Commands c) { commands = c; }

    /** Does nothing if another screen has taken over since. */
    public void unwatch(Watcher w) { if (watcher == w) watcher = null; }

    public void start() {
        link.start(this);
        request("hello", json("protocol", 1, "app", "0.1", "folder", folder), (r, p) -> {
            if (r == null) { lost = true; open.cutOff(p); tell(); return; }
            connected = true;
            version = r.optString("chelus");
            JSONArray a = r.optJSONArray("approvals");
            for (int i = 0; a != null && i < a.length(); i++) {
                Conversation.Ask ask = new Conversation.Ask(a.optJSONObject(i));
                asks.put(ask.session, ask);
            }
            openChat(r.optLong("session"));
        });
    }

    // ---- What the screens ask for

    public void openChat(long id) {
        Conversation running = live.get(id);
        if (running != null && running.turn != null) { settle(running); return; }
        request("chat.open", json("session", id), (r, p) -> {
            if (r == null) { open.problem(p); tell(); return; }
            Conversation c = new Conversation(id);
            c.load(r);
            c.ask = asks.get(id);
            c.turn = busy.get(id);
            settle(c);
        });
    }

    private void settle(Conversation c) {
        if (open.turn == null) live.remove(open.id);
        open = c;
        live.put(c.id, c);
        if (watcher != null) watcher.opened();
    }

    public void newChat() {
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
        dispatch(open, text.toString(), files, screen);
    }

    /** Sends the last thing the person said again, without repeating it on screen. */
    public void retry() {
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

    private static Conversation.Problem away() { return new Conversation.Problem("gone", "Chelus isn't running.", 0); }

    // ---- What arrives

    @Override
    public void line(String json) { main.after(0, () -> take(json)); }

    @Override
    public void closed(String why) {
        main.after(0, () -> {
            connected = false;
            lost = true;
            retrying.clear();
            making.clear();
            jobs.clear();
            busy.clear();
            asks.clear();
            waiting.clear();
            live.clear();
            open.cutOff(new Conversation.Problem("gone", why, 0));
            tell();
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

    private void tell() { if (watcher != null) watcher.changed(); }

    private void request(String method, JSONObject params, Answer a) {
        long id = ++requests;
        waiting.put(id, a);
        link.write(json("id", id, "method", method, "params", params).toString());
    }

    static JSONObject json(Object... pairs) {
        JSONObject o = new JSONObject();
        for (int i = 0; i + 1 < pairs.length; i += 2) put(o, (String) pairs[i], pairs[i + 1]);
        return o;
    }

    static void put(JSONObject o, String key, Object value) {
        try {
            o.put(key, value);
        } catch (JSONException e) {
            throw new IllegalArgumentException(key, e);
        }
    }
}
