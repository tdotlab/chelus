package com.chelus.link;

import static com.chelus.link.Conversation.text;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.List;

/**
 * One line of what Chelus keeps for its owner: a memory, a note, a skill or a job. Built from the
 * answers to the list requests in docs/APP_PROTOCOL.md.
 */
public final class Kept {

    /** A heading over the lines that follow, not a thing of its own. */
    public boolean heading;
    /** What to ask for it by, when there is more to read. Empty when the line is all there is. */
    public String name = "";
    public String title = "";
    public String under = "";
    /** A job's instructions. */
    public String body = "";
    /** Jobs: scheduled, paused, completed or error. */
    public String state = "";
    /** Notes: when it changed. Jobs: when it runs next, or 0. */
    public double at;

    private static Kept of(String title, String under) {
        Kept k = new Kept();
        k.title = title;
        k.under = under;
        return k;
    }

    static List<Kept> from(String method, JSONObject r) {
        List<Kept> out = new ArrayList<>();
        switch (method) {
            case "memory.list":
                memory(out, r.optJSONObject("memory"), "What Chelus has learned");
                memory(out, r.optJSONObject("user"), "About you");
                break;
            case "note.list": {
                for (JSONObject o : each(r, "notes")) {
                    Kept k = of(text(o, "name"), text(o, "snippet"));
                    k.name = k.title;
                    k.at = o.optDouble("updated", 0);
                    out.add(k);
                }
                int total = r.optInt("total", out.size());
                if (total > out.size()) {
                    Kept more = of("The newest " + out.size() + " of " + total, "");
                    more.heading = true;
                    out.add(0, more);
                }
                break;
            }
            case "skill.list":
                for (JSONObject o : each(r, "skills")) {
                    Kept k = of(text(o, "name"), text(o, "description"));
                    k.name = k.title;
                    out.add(k);
                }
                break;
            case "job.list":
                for (JSONObject o : each(r, "jobs")) {
                    JSONObject last = o.optJSONObject("last");
                    String state = text(o, "state"), how = text(o, "schedule");
                    if (state.equals("paused")) how += ", paused";
                    else if (state.equals("completed")) how += ", done";
                    else if (state.equals("error")) how += ", stopped by an error";
                    if (last != null) how += ". Last time: " + went(text(last, "status"));
                    Kept k = of(text(o, "name"), how);
                    k.name = text(o, "id");
                    k.body = text(o, "prompt");
                    k.state = state;
                    k.at = o.isNull("next_at") ? 0 : o.optDouble("next_at", 0);
                    out.add(k);
                }
                break;
            default:
        }
        return out;
    }

    /** How a run of a job went, for a person. */
    public static String went(String status) {
        switch (status) {
            case "ok": return "it worked";
            case "silent": return "nothing to report";
            case "failed": return "it failed";
            case "missed": return "missed";
            case "running": return "running now";
            default: return "it was cut short";
        }
    }

    private static void memory(List<Kept> out, JSONObject o, String title) {
        if (o == null) return;
        Kept head = of(title, o.optInt("used") + " of " + o.optInt("limit") + " characters");
        head.heading = true;
        out.add(head);
        for (JSONObject e : each(o, "entries")) out.add(of(text(e, "text"), ""));
    }

    private static List<JSONObject> each(JSONObject r, String key) {
        List<JSONObject> out = new ArrayList<>();
        JSONArray a = r.optJSONArray(key);
        for (int i = 0; a != null && i < a.length(); i++) {
            JSONObject o = a.optJSONObject(i);
            if (o != null) out.add(o);
        }
        return out;
    }
}
