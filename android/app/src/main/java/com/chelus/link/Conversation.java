package com.chelus.link;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.List;

/**
 * One conversation as the screen shows it, built from what Chelus reports. Feed it history with
 * {@link #load} and then every event with {@link #apply}. No Android in here, so it is tested on a
 * plain JVM.
 */
public final class Conversation {

    public enum Kind { USER, SAY, TRAIL, PROBLEM, NOTE }

    public static final class Item {
        public final Kind kind;
        public final String id;
        /** Goes up on every change, so a row on screen knows when to redraw itself. */
        public int version;
        public String text = "";
        /** A small line above the text, such as the job a message came from. */
        public String label = "";
        public final List<String> files = new ArrayList<>();
        public final List<Step> steps = new ArrayList<>();
        public Problem problem;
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
            boolean risky = false;
            Step now = null;
            for (Step s : steps) {
                if (s.running()) now = s;
                if (s.status.equals("failed")) failed++;
                if (s.status.equals("denied")) denied++;
                risky |= s.risky;
            }
            if (now != null) return "Working: " + now.label.replace('\n', ' ');
            int n = steps.size() - denied;
            if (n == 0) return denied == 1 ? "You denied one command" : "You denied " + denied + " commands";
            String line = risky
                    ? "Ran " + (n == 1 ? "one command" : n + " commands") + " you allowed"
                    : "Looked around in " + (n == 1 ? "one step" : n + " steps");
            if (failed == 1) line += n == 1 ? ", and it failed" : ", one failed";
            else if (failed > 1) line += ", " + failed + " failed";
            return line;
        }
    }

    public static final class Step {
        public String id;
        public String label = "";
        public String summary = "";
        public String status = "running";
        public boolean risky;

        public boolean running() { return status.equals("running"); }
    }

    /** Something went wrong, with a type the app can act on. */
    public static final class Problem {
        public final String kind;
        public final String message;
        /** Unix seconds when it is worth trying again, or 0. */
        public final long retryAt;

        public Problem(String kind, String message, long retryAt) {
            this.kind = kind;
            this.message = message;
            this.retryAt = retryAt;
        }

        public static Problem from(JSONObject o) {
            if (o == null) return new Problem("internal", "Something went wrong.", 0);
            return new Problem(o.optString("kind", "internal"), o.optString("message"), o.optLong("retry_at"));
        }
    }

    /** Chelus wants an OK. Mirrors ApprovalRequest in src/approval.rs. */
    public static final class Ask {
        public final long chat;
        public final String id;
        public final String title;
        public final String detail;
        public final String purpose;
        public final String skill;
        public final List<String> choices = new ArrayList<>();
        /** Unix seconds after which the answer no longer counts, or 0. */
        public final long expires;

        Ask(JSONObject o) {
            chat = o.optLong("chat");
            id = o.optString("ask");
            title = o.optString("title");
            detail = o.optString("detail");
            purpose = o.optString("purpose");
            skill = o.isNull("skill") ? "" : o.optString("skill");
            expires = o.optLong("expires");
            JSONArray c = o.optJSONArray("choices");
            for (int i = 0; c != null && i < c.length(); i++) choices.add(c.optString(i));
        }
    }

    public final long id;
    public String title = "";
    public final List<Item> items = new ArrayList<>();
    /** The turn that is running, or null. */
    public String turn;
    public Ask ask;
    private int made;

    public Conversation(long id) { this.id = id; }

    /** Takes the answer to "open". */
    public void load(JSONObject o) {
        items.clear();
        title = o.optString("title");
        turn = o.isNull("turn") || o.optString("turn").isEmpty() ? null : o.optString("turn");
        ask = o.isNull("ask") || o.optJSONObject("ask") == null ? null : new Ask(o.optJSONObject("ask"));
        JSONArray rows = o.optJSONArray("items");
        for (int i = 0; rows != null && i < rows.length(); i++) {
            JSONObject r = rows.optJSONObject(i);
            if (r == null) continue;
            switch (r.optString("type")) {
                case "user": {
                    Item it = add(Kind.USER, r.optString("item"));
                    it.text = r.optString("text");
                    JSONArray f = r.optJSONArray("files");
                    for (int j = 0; f != null && j < f.length(); j++) it.files.add(f.optString(j));
                    break;
                }
                case "say": {
                    Item it = add(Kind.SAY, r.optString("item"));
                    it.text = r.optString("text");
                    it.label = r.optString("label");
                    break;
                }
                case "step": step(r); break;
                case "problem": problem(Problem.from(r)); break;
                case "note": add(Kind.NOTE, "").text = r.optString("text"); break;
                default: // A newer Chelus may know more kinds. Skip what this app does not.
            }
        }
    }

    /** Shows the person's own message right away, before Chelus answers. */
    public Item addMine(String text, List<String> files) {
        Item it = add(Kind.USER, "");
        it.text = text;
        it.files.addAll(files);
        return it;
    }

    public void problem(Problem p) { add(Kind.PROBLEM, "").problem = p; }

    /** Applies one event. True when something on screen changed. */
    public boolean apply(JSONObject e) {
        if (e.optLong("chat") != id) return false;
        switch (e.optString("ev")) {
            case "turn":
                if (e.optString("status").equals("started")) {
                    turn = e.optString("turn");
                    return true;
                }
                if (turn != null && !turn.equals(e.optString("turn"))) return false;
                turn = null;
                ask = null;
                closeSteps();
                if (e.optString("status").equals("failed")) problem(Problem.from(e.optJSONObject("error")));
                if (e.optString("status").equals("stopped")) add(Kind.NOTE, "").text = "Stopped.";
                return true;
            case "text": {
                Item it = say(e.optString("item"));
                it.text += e.optString("text");
                it.version++;
                return true;
            }
            case "say": {
                Item it = say(e.optString("item"));
                it.text = e.optString("text");
                if (e.has("label")) it.label = e.optString("label");
                it.version++;
                return true;
            }
            case "step": step(e); return true;
            case "ask": ask = new Ask(e); return true;
            case "ask_closed":
                if (ask == null || !ask.id.equals(e.optString("ask"))) return false;
                ask = null;
                return true;
            case "title": title = e.optString("title"); return true;
            case "note": add(Kind.NOTE, "").text = e.optString("text"); return true;
            default: return false;
        }
    }

    /** The other end went away: nothing in here is still running. */
    public void cutOff(Problem p) {
        boolean was = turn != null;
        turn = null;
        ask = null;
        closeSteps();
        if (was || items.isEmpty() || items.get(items.size() - 1).kind != Kind.PROBLEM) problem(p);
    }

    private void closeSteps() {
        for (Item it : items) for (Step s : it.steps) if (s.running()) {
            s.status = "stopped";
            it.version++;
        }
    }

    private Item say(String item) {
        for (int i = items.size() - 1; i >= 0; i--) {
            Item it = items.get(i);
            if (it.kind == Kind.SAY && it.id.equals(item)) return it;
        }
        return add(Kind.SAY, item);
    }

    private void step(JSONObject e) {
        String sid = e.optString("step");
        Item trail = null;
        Step step = null;
        for (int i = items.size() - 1; i >= 0 && step == null; i--)
            for (Step s : items.get(i).steps) if (s.id.equals(sid)) {
                trail = items.get(i);
                step = s;
                break;
            }
        if (step == null) {
            step = new Step();
            step.id = sid;
            step.risky = e.optBoolean("risky");
            // Steps in a row share one line. What needed an OK stays apart from looking around.
            Item last = items.isEmpty() ? null : items.get(items.size() - 1);
            trail = last != null && last.kind == Kind.TRAIL && last.steps.get(0).risky == step.risky
                    ? last : add(Kind.TRAIL, sid);
            trail.steps.add(step);
        }
        if (e.has("label")) step.label = e.optString("label");
        if (e.has("summary")) step.summary = e.optString("summary");
        if (e.has("status")) step.status = e.optString("status");
        trail.version++;
    }

    private Item add(Kind kind, String id) {
        Item it = new Item(kind, id.isEmpty() ? "app" + (++made) : id);
        items.add(it);
        return it;
    }
}
