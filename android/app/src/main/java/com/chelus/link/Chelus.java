package com.chelus.link;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;

/**
 * The app's side of the link: sends calls, matches answers to them, and keeps the conversation that
 * is open up to date. Lives as long as the app process, so turning the phone or leaving the screen
 * loses nothing. Main thread only; {@link Later} brings what the link says over to it.
 */
public final class Chelus implements Link.Ear {

    public interface Watcher {
        /** Something about the open conversation or its state changed. */
        void changed();

        /** A different conversation is open now. */
        void opened();
    }

    public interface Answer {
        /** Exactly one of the two is null. */
        void got(JSONObject ok, Conversation.Problem problem);
    }

    public static final class Row {
        public long id;
        public String title = "";
        public String snippet = "";
        public long updated;
    }

    public interface Rows {
        void got(List<Row> rows);
    }

    private final Link link;
    private final Later main;
    private final Map<Long, Answer> waiting = new HashMap<>();
    private long calls;
    private Watcher watcher;

    public Conversation open = new Conversation(0);
    /** True while the other end is pretending. The screens say so wherever it could mislead. */
    public boolean standIn;
    public String version = "";
    public boolean connected;
    private final Set<Long> busy = new HashSet<>();
    private final Set<Long> asking = new HashSet<>();

    public Chelus(Link link, Later main) {
        this.link = link;
        this.main = main;
    }

    public void watch(Watcher w) { watcher = w; }

    /** Does nothing if another screen has taken over since. */
    public void unwatch(Watcher w) { if (watcher == w) watcher = null; }

    public void start() {
        link.start(this);
        call(json("do", "hello", "protocol", 1), (ok, p) -> {
            if (ok == null) { open.cutOff(p); tell(); return; }
            connected = true;
            standIn = ok.optBoolean("stand_in");
            version = ok.optString("version");
            openChat(ok.optLong("chat"));
        });
    }

    // ---- What the screens ask for

    public void openChat(long id) {
        call(json("do", "open", "chat", id), (ok, p) -> {
            if (ok == null) { open.problem(p); tell(); return; }
            open = new Conversation(ok.optLong("chat"));
            open.load(ok);
            if (watcher != null) watcher.opened();
        });
    }

    public void newChat() {
        call(json("do", "new"), (ok, p) -> {
            if (ok == null) { open.problem(p); tell(); return; }
            openChat(ok.optLong("chat"));
        });
    }

    public void chats(String query, Rows rows) {
        call(json("do", "chats", "query", query), (ok, p) -> {
            List<Row> out = new ArrayList<>();
            JSONArray a = ok == null ? null : ok.optJSONArray("chats");
            for (int i = 0; a != null && i < a.length(); i++) {
                JSONObject o = a.optJSONObject(i);
                if (o == null) continue;
                Row r = new Row();
                r.id = o.optLong("chat");
                r.title = o.optString("title");
                r.snippet = o.optString("snippet");
                r.updated = o.optLong("updated");
                out.add(r);
            }
            rows.got(out);
        });
    }

    public void send(String text, List<String> files) {
        final Conversation to = open;
        to.addMine(text, files);
        dispatch(to, text, files);
    }

    /** Sends the last thing the person said again, without repeating it on screen. */
    public void retry() {
        final Conversation to = open;
        for (int i = to.items.size() - 1; i >= 0; i--) {
            Conversation.Item it = to.items.get(i);
            if (it.kind != Conversation.Kind.USER) continue;
            int last = to.items.size() - 1;
            if (to.items.get(last).kind == Conversation.Kind.PROBLEM) to.items.remove(last);
            dispatch(to, it.text, it.files);
            return;
        }
    }

    private void dispatch(Conversation to, String text, List<String> files) {
        JSONObject o = json("do", "send", "chat", to.id, "text", text);
        put(o, "files", new JSONArray(files));
        call(o, (ok, p) -> {
            if (ok == null) to.problem(p);
            else to.turn = ok.optString("turn");
            tell();
        });
        tell();
    }

    public void stopTurn() { call(json("do", "stop", "chat", open.id), (ok, p) -> {}); }

    public void answer(Conversation.Ask ask, String choice) {
        call(json("do", "answer", "ask", ask.id, "choice", choice), (ok, p) -> {
            if (ok != null) return;
            open.problem(p);
            if (open.ask == ask) open.ask = null;
            tell();
        });
    }

    public boolean busy(long chat) { return busy.contains(chat); }

    public boolean asking(long chat) { return asking.contains(chat); }

    // ---- What arrives

    @Override
    public void line(String json) { main.after(0, () -> take(json)); }

    @Override
    public void closed(String why) {
        main.after(0, () -> {
            connected = false;
            busy.clear();
            asking.clear();
            waiting.clear();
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
        if (o.has("re")) {
            Answer a = waiting.remove(o.optLong("re"));
            if (a == null) return;
            JSONObject ok = o.optJSONObject("ok");
            if (ok != null) a.got(ok, null);
            else a.got(null, Conversation.Problem.from(o.optJSONObject("error")));
            return;
        }
        long chat = o.optLong("chat");
        switch (o.optString("ev")) {
            case "turn":
                if (o.optString("status").equals("started")) busy.add(chat);
                else { busy.remove(chat); asking.remove(chat); }
                break;
            case "ask": asking.add(chat); break;
            case "ask_closed": asking.remove(chat); break;
            default:
        }
        if (open.apply(o)) tell();
    }

    private void tell() { if (watcher != null) watcher.changed(); }

    private void call(JSONObject o, Answer a) {
        long id = ++calls;
        put(o, "id", id);
        waiting.put(id, a);
        link.write(o.toString());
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
