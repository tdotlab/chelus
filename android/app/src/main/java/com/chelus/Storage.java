package com.chelus;

import android.content.Context;
import android.text.InputType;
import android.widget.EditText;
import android.widget.LinearLayout;

import com.chelus.link.Chelus;

import org.json.JSONArray;
import org.json.JSONObject;

import java.io.File;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Locale;

/**
 * What the app takes up on the phone, layer by layer, and the programs added on top of the base. A
 * program is only added after its size has been on screen.
 */
final class Storage {

    private final Context c;
    private final Chelus chelus;
    private final Shelf shelf;
    private final Library.Sure sure;
    private final Shelf.Page home = this::home;
    /** Where the package manager's last line goes while it works, or null. */
    private LinearLayout lines;

    Storage(Context c, Chelus chelus, Shelf shelf, Library.Sure sure) {
        this.c = c;
        this.chelus = chelus;
        this.shelf = shelf;
        this.sure = sure;
        chelus.onPackages(() -> {
            if (lines != null) shelf.into(lines, () -> shelf.note(chelus.packageLine));
        });
    }

    Shelf.Page home() { return home; }

    static String size(long bytes) {
        double g = bytes / 1073741824d;
        return g < 1 ? Inside.mb(bytes) : String.format(Locale.US, g < 10 ? "%.1f GB" : "%.0f GB", g);
    }

    private void home(Shelf on) {
        lines = null;
        on.note("Adding it up\u2026");
        int ticket = on.ticket();
        long app = new File(c.getApplicationInfo().sourceDir).length() + size(new File(c.getApplicationInfo().nativeLibraryDir));
        chelus.call("storage.sizes", Chelus.json("app", app), (r, p) -> {
            if (on.stale(ticket)) return;
            on.clear();
            if (r == null) on.note(p.message);
            else sizes(on, r);
        });
    }

    private static long size(File dir) {
        long all = 0;
        File[] in = dir.listFiles();
        for (int i = 0; in != null && i < in.length; i++) all += in[i].isDirectory() ? size(in[i]) : in[i].length();
        return all;
    }

    private void sizes(Shelf on, JSONObject r) {
        long all = r.optLong("home_files"), downloads = 0;
        List<String[]> rows = new ArrayList<>();
        JSONArray layers = r.optJSONArray("layers");
        for (int i = 0; layers != null && i < layers.length(); i++) {
            JSONObject l = layers.optJSONObject(i);
            if (l == null) continue;
            long bytes = l.optLong("bytes");
            all += bytes;
            if (l.optString("id").equals("downloads")) downloads = bytes;
            rows.add(new String[]{name(l.optString("id")), size(bytes)});
        }
        rows.add(new String[]{"Your files in the home folder", size(r.optLong("home_files"))});
        on.heading(size(all) + " in all", size(r.optLong("free")) + " free of the phone's " + size(r.optLong("total")));
        for (String[] row : rows) on.fact(row[0], row[1]);
        LinearLayout under = on.slot();
        if (downloads > 0) on.button("Clear downloads", () -> {
            int ticket = on.ticket();
            chelus.call("storage.clear", Chelus.json("what", "downloads"), (x, p) -> {
                if (on.stale(ticket)) return;
                if (x == null) on.say(under, p.message);
                else on.redraw(home);
            });
        });
        on.heading("Programs you added", "");
        packages(on, on.slot(), on.slot());
        on.heading("Add a program", "");
        EditText name = on.field("Its package name, like python or git", "",
                InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        LinearLayout says = on.slot();
        on.button("See what it takes", () -> {
            String n = name.getText().toString().trim().toLowerCase(Locale.ROOT);
            if (n.isEmpty()) {
                on.say(says, "Type a name first.");
                return;
            }
            on.hideKeyboard();
            on.say(says, "Asking the package list\u2026");
            plan(on, says, "install", n);
        });
    }

    private static String name(String id) {
        switch (id) {
            case "downloads": return "Downloads that can go";
            case "packages": return "Programs you added";
            case "base": return "The Linux tools it came with";
            case "app": return "The app";
            case "yours": return "Chats, memory, notes and skills";
            default: return id;
        }
    }

    private void packages(Shelf on, LinearLayout to, LinearLayout says) {
        int ticket = on.ticket();
        chelus.call("package.list", new JSONObject(), (r, p) -> {
            if (on.stale(ticket)) return;
            on.into(to, () -> {
                List<JSONObject> all = each(r, "packages");
                if (r == null) on.note(p.message);
                else if (all.isEmpty()) on.note("None yet.");
                Collections.sort(all, (a, b) -> Long.compare(b.optLong("installed"), a.optLong("installed")));
                for (JSONObject o : all) {
                    String n = o.optString("name");
                    on.row(0, n, o.optString("version") + ", " + size(o.optLong("installed")), () -> {
                        on.say(says, "Looking at what goes with it\u2026");
                        plan(on, says, "remove", n);
                    });
                }
            });
        });
    }

    private static List<JSONObject> each(JSONObject r, String key) {
        List<JSONObject> out = new ArrayList<>();
        JSONArray a = r == null ? null : r.optJSONArray(key);
        for (int i = 0; a != null && i < a.length(); i++) if (a.optJSONObject(i) != null) out.add(a.optJSONObject(i));
        return out;
    }

    /** Finds out what adding or removing it would do, and shows that before anything happens. */
    private void plan(Shelf on, LinearLayout says, String action, String name) {
        int ticket = on.ticket();
        chelus.call("package.plan", Chelus.json("action", action, "names", new JSONArray().put(name)), (r, p) -> {
            if (on.stale(ticket)) return;
            if (r == null) on.say(says, p.message);
            else on.push(name, planned(name, r, ""));
        });
    }

    private Shelf.Page planned(String name, JSONObject plan, String why) {
        boolean adds = plan.optString("action").equals("install");
        return on -> {
            lines = null;
            if (!why.isEmpty()) on.note(why);
            List<JSONObject> with = each(plan, adds ? "adds" : "removes");
            if (with.isEmpty()) {
                on.note(name + " is there already.");
                return;
            }
            long takes = plan.optLong("installed");
            if (adds) {
                on.fact("Download", size(plan.optLong("download")));
                on.fact("Takes up", size(Math.max(0, takes)));
                on.fact("Free afterwards", size(plan.optLong("free_after")));
            } else on.fact("Frees", size(Math.max(0, -takes)));
            LinearLayout go = on.slot();
            on.into(go, () -> {
                if (adds && !plan.optBoolean("fits", true)) on.note("There isn't enough room for this.");
                else on.mainButton(adds ? "Add " + name : "Remove " + name, () -> {
                    if (adds) apply(on, go, name, plan);
                    else sure.ask("Remove " + name + "?", "Remove it", () -> apply(on, go, name, plan));
                });
            });
            on.heading(adds ? "What gets added" : "What goes", "");
            for (JSONObject o : with) on.fact(o.optString("name"), size(o.optLong("installed")));
        };
    }

    private void apply(Shelf on, LinearLayout go, String name, JSONObject plan) {
        int ticket = on.ticket();
        on.into(go, () -> {
            on.note("Working on it. You can leave the app meanwhile.");
            lines = on.slot();
        });
        chelus.call("package.apply", Chelus.json("plan", plan.optString("plan")), (r, p) -> {
            if (on.stale(ticket)) return;
            lines = null;
            JSONObject other = p == null ? null : p.plan;
            if (r != null) on.swap(name, x -> {
                x.note(plan.optString("action").equals("install") ? name + " is ready to use, in the terminal and in chat."
                        : name + " is gone.");
                x.button("Back to storage", x::back);
            });
            else if (other != null) on.swap(name, planned(name, other, p.message));
            else on.say(go, p.message);
        });
    }
}
