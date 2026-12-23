package com.chelus.link;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.HashSet;
import java.util.List;
import java.util.Set;

/**
 * One conversation as the screen shows it, built from what Chelus reports. Feed it history with
 * {@link #load} and then every event with {@link #apply}. No Android in here, so it is tested on a
 * plain JVM.
 */
public final class Conversation {

    public enum Kind { YOU, CHELUS, TRAIL, PROBLEM, NOTE }

    /** Files go along as paths at the end of the message, where Chelus's file tools can use them. */
    static final String FILES = "\n\nAttached files:\n";

    public static final class Item {
        public final Kind kind;
        public final String id;
        /** Goes up on every change, so a row on screen knows when to redraw itself. */
        public int version;
        public String text = "";
        /** A small line above the text, such as the job it came from. */
        public String label = "";
        public final List<String> files = new ArrayList<>();
        /** The folder of the terminal screen that went along with the message, or "". */
        public String screen = "";
        public final List<Step> steps = new ArrayList<>();
        public Problem problem;
        /** Problem only: Chelus is trying again by itself. */
        public boolean waiting;
        /** Trail only: whether the person has opened it. */
        public boolean open;

        Item(Kind kind, String id) {
            this.kind = kind;
            this.id = id;
        }

        public boolean running() {
            for (Step s : steps) if (s.running()) return true;
            return false;
        }

        /** The one line a trail folds into. */
        public String headline() {
            int failed = 0, denied = 0;
            boolean allowed = false, change = false;
            Step now = null;
            for (Step s : steps) {
                if (s.running()) now = s;
                if (s.status.equals("failed")) failed++;
                if (s.status.equals("denied")) denied++;
                allowed |= s.asked;
                change |= s.asked && !s.tool.isEmpty() && !s.tool.equals("run_shell");
            }
            if (now != null) return "Working: " + now.title.replace('\n', ' ');
            int asking = 0, skipped = 0;
            for (Step s : steps) {
                if (s.status.equals("waiting")) asking++;
                if (s.status.equals("not_run")) skipped++;
            }
            if (asking > 0) return "Waiting for your OK";
            if (skipped == steps.size()) return skipped == 1 ? "One step didn't run" : skipped + " steps didn't run";
            int n = steps.size() - denied - skipped;
            String thing = change ? "change" : "command";
            if (n == 0) return "You denied " + (denied == 1 ? "one " + thing : denied + " " + thing + "s");
            String line = allowed
                    ? (change ? "Made " : "Ran ") + (n == 1 ? "one " + thing : n + " " + thing + "s") + " you allowed"
                    : "Looked around in " + (n == 1 ? "one step" : n + " steps");
            if (failed == 1) line += n == 1 ? ", and it failed" : ", one failed";
            else if (failed > 1) line += ", " + failed + " failed";
            return line;
        }
    }

    public static final class Step {
        public String id;
        public String title = "";
        public String summary = "";
        public String tool = "";
        /** running, done, failed, stopped or denied; from history also waiting or not_run. */
        public String status = "running";
        /** It needed an OK. */
        public boolean asked;

        public boolean running() { return status.equals("running"); }
    }

    /** Something went wrong, with a type the app can act on. */
    public static final class Problem {
        public final String type;
        public final String message;
        /** Unix seconds when it is worth trying again, or 0. */
        public final double retryAt;
        /** What adding or removing a package would do now, when that is what changed. */
        public JSONObject plan;

        public Problem(String type, String message, double retryAt) {
            this.type = type;
            this.message = message;
            this.retryAt = retryAt;
        }

        static Problem from(JSONObject o) {
            if (o == null) return new Problem("internal", "Something went wrong.", 0);
            Problem p = new Problem(o.optString("type", "internal"), o.optString("message", "Something went wrong."),
                    o.optDouble("retry_at", 0));
            p.plan = o.optJSONObject("plan");
            return p;
        }
    }

    public static final class Choice {
        public final String id, label;

        Choice(String id, String label) {
            this.id = id;
            this.label = label;
        }
    }

    /** Chelus wants an OK. */
    public static final class Ask {
        public final long session;
        public final String id, turn, step, tool, title, command, folder, detail, full, reason;
        public final boolean hidden;
        /** When silence becomes a no, in seconds. */
        public final double expires;
        public final List<Choice> choices = new ArrayList<>();

        Ask(JSONObject o) {
            id = o.optString("id");
            turn = o.optString("turn");
            session = session(o);
            step = o.optString("step");
            tool = o.optString("tool");
            title = o.optString("title");
            command = text(o, "command");
            folder = text(o, "folder");
            detail = text(o, "detail");
            full = text(o, "full");
            reason = text(o, "reason");
            hidden = o.optBoolean("hidden_characters");
            expires = o.optDouble("expires_at", 0);
            JSONArray c = o.optJSONArray("choices");
            for (int i = 0; c != null && i < c.length(); i++) {
                JSONObject one = c.optJSONObject(i);
                if (one != null) choices.add(new Choice(one.optString("id"), one.optString("label")));
            }
        }

        public boolean offers(String choice) {
            for (Choice c : choices) if (c.id.equals(choice)) return true;
            return false;
        }
    }

    public final long id;
    public String title = "";
    public final List<Item> items = new ArrayList<>();
    /** The turn that is running, or null. */
    public String turn;
    public Ask ask;
    /** The last approval, kept because a denied step is reported by its id alone. */
    private Ask asked;
    private final Set<String> ended = new HashSet<>();
    private int made;

    public Conversation(long id) { this.id = id; }

    /** Takes the answer to chat.open. */
    public void load(JSONObject o) {
        items.clear();
        title = o.optString("title");
        JSONArray rows = o.optJSONArray("items");
        for (int i = 0; rows != null && i < rows.length(); i++) {
            JSONObject r = rows.optJSONObject(i);
            if (r == null) continue;
            switch (r.optString("kind")) {
                case "you": {
                    JSONObject t = r.optJSONObject("terminal");
                    you(r.optString("text")).screen = t == null ? "" : t.optString("folder", "~");
                    break;
                }
                case "chelus": add(Kind.CHELUS, "").text = r.optString("text"); break;
                case "notice": note(r.optString("text")); break;
                case "step": {
                    Step s = step(r.optString("step"), r.has("approval"));
                    s.title = r.optString("title");
                    s.tool = r.optString("tool");
                    s.summary = text(r, "summary");
                    s.status = r.has("status") ? r.optString("status") : r.optBoolean("ok", true) ? "done" : "failed";
                    break;
                }
                default: // A newer Chelus may know more kinds. Skip what this app does not.
            }
        }
    }

    /** The person's own message. Shown right away, before Chelus answers. */
    public Item you(String text) {
        Item it = add(Kind.YOU, "");
        int at = text.lastIndexOf(FILES);
        if (at < 0 && text.startsWith(FILES.trim() + "\n")) at = 0;
        it.text = at < 0 ? text : text.substring(0, at);
        if (at >= 0) for (String f : text.substring(at).trim().split("\n"))
            if (f.startsWith("/")) it.files.add(f);
        return it;
    }

    public void problem(Problem p) {
        // Everything that was waiting reports the same loss; once is enough.
        Item last = items.isEmpty() ? null : items.get(items.size() - 1);
        if (p.type.equals("gone") && last != null && last.problem != null && last.problem.type.equals("gone")) return;
        add(Kind.PROBLEM, "").problem = p;
    }

    /** A small grey line. */
    void note(String words) { if (!words.isEmpty()) add(Kind.NOTE, "").text = words; }

    /** The turn that chat.send returned. Events about it may have come first. */
    void started(String id) { if (!ended.contains(id)) turn = id; }

    /** Applies one event about this conversation. True when something on screen changed. */
    public boolean apply(JSONObject e) {
        String event = e.optString("event"), of = e.optString("turn");
        // Whatever comes next, Chelus is no longer waiting to try again.
        if (of.equals(turn)) for (int i = items.size() - 1; i >= 0; i--) if (items.get(i).waiting) items.remove(i);
        switch (event) {
            case "turn.start":
                started(of);
                return true;
            case "turn.done": {
                String reply = text(e, "reply");
                Item last = null;
                for (Item it : items) if (it.kind == Kind.CHELUS && it.id.startsWith(of + "/")) last = it;
                if (!reply.isEmpty()) {
                    if (last == null) last = add(Kind.CHELUS, of + "/1");
                    last.text = reply;
                    last.version++;
                }
                end(of);
                return true;
            }
            case "turn.stopped":
                end(of);
                add(Kind.NOTE, "").text = "Stopped.";
                return true;
            case "turn.failed":
                end(of);
                problem(Problem.from(e.optJSONObject("error")));
                return true;
            case "turn.waiting": {
                JSONObject why = e.optJSONObject("error");
                Item it = add(Kind.PROBLEM, "");
                it.problem = new Problem(why == null ? "offline" : why.optString("type"),
                        why == null ? "The model can't be reached." : why.optString("message"), e.optDouble("retry_at", 0));
                it.waiting = true;
                return true;
            }
            case "reply.delta": {
                Item it = part(e);
                it.text += e.optString("text");
                it.version++;
                return true;
            }
            case "reply.reset": {
                Item it = part(e);
                it.text = "";
                it.version++;
                return true;
            }
            case "step.start": {
                Step s = step(e.optString("step"), e.has("approval"));
                s.title = e.optString("title");
                s.tool = e.optString("tool");
                s.status = "running";
                return true;
            }
            case "step.end": {
                String sid = e.optString("step");
                boolean known = asked != null && asked.step.equals(sid);
                Step s = step(sid, known);
                if (s.title.isEmpty()) s.title = text(e, "title");
                if (s.title.isEmpty() && known) s.title = asked.command.isEmpty() ? asked.title : asked.command;
                if (known) s.tool = asked.tool;
                s.summary = text(e, "summary");
                s.status = e.optString("status", "done");
                return true;
            }
            case "approval.asked":
                ask = asked = new Ask(e.optJSONObject("approval"));
                return true;
            case "approval.closed":
                if (ask == null || !ask.id.equals(e.optString("id"))) return false;
                ask = null;
                return true;
            case "notice": add(Kind.NOTE, "").text = e.optString("text"); return true;
            default: return false;
        }
    }

    /** Puts a job's result in the conversation, under the job's name. */
    void job(String label, String text) {
        Item it = add(Kind.CHELUS, "");
        it.label = label;
        it.text = text;
    }

    /** The other end went away: nothing in here is still running. */
    void cutOff(Problem p) {
        ask = null;
        if (turn != null) end(turn);
        problem(p);
    }

    /** The same, when there is nothing to tell anyone. */
    void quiet() {
        ask = null;
        if (turn != null) end(turn);
        for (int i = items.size() - 1; i >= 0; i--) {
            Problem p = items.get(i).problem;
            if (items.get(i).waiting || p != null && p.type.equals("gone")) items.remove(i);
        }
    }

    private void end(String which) {
        ended.add(which);
        if (turn != null && !turn.isEmpty() && !turn.equals(which)) return;
        turn = null;
        ask = null;
        for (Item it : items) for (Step s : it.steps) if (s.running()) {
            s.status = "stopped";
            it.version++;
        }
    }

    private Item part(JSONObject e) {
        String id = e.optString("turn") + "/" + e.optInt("part");
        for (int i = items.size() - 1; i >= 0; i--) if (items.get(i).id.equals(id)) return items.get(i);
        return add(Kind.CHELUS, id);
    }

    private Step step(String id, boolean asked) {
        for (int i = items.size() - 1; i >= 0; i--)
            for (Step s : items.get(i).steps) if (s.id.equals(id)) {
                items.get(i).version++;
                return s;
            }
        Step s = new Step();
        s.id = id;
        s.asked = asked;
        // Steps in a row share one line. What needed an OK stays apart from looking around.
        Item last = items.isEmpty() ? null : items.get(items.size() - 1);
        Item trail = last != null && last.kind == Kind.TRAIL && last.steps.get(0).asked == asked
                ? last : add(Kind.TRAIL, id);
        trail.steps.add(s);
        trail.version++;
        return s;
    }

    private Item add(Kind kind, String id) {
        Item it = new Item(kind, id.isEmpty() ? "app" + (++made) : id);
        items.add(it);
        return it;
    }

    /** Which conversation an event is about. Turn and step ids start with it. */
    static long session(JSONObject e) {
        if (e.has("session")) return e.optLong("session");
        String id = e.has("turn") ? e.optString("turn") : e.optString("step");
        int dot = id.indexOf('.');
        try {
            return dot < 0 ? 0 : Long.parseLong(id.substring(0, dot));
        } catch (NumberFormatException x) {
            return 0;
        }
    }

    /** A string that may be missing or null, as "". */
    static String text(JSONObject o, String key) { return o.isNull(key) ? "" : o.optString(key); }
}
