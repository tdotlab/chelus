package com.chelus;

import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.os.PowerManager;
import android.provider.Settings;
import android.text.format.DateUtils;
import android.widget.LinearLayout;
import android.widget.Toast;

import com.chelus.link.Chelus;
import com.chelus.link.Kept;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.List;

/**
 * Memory, notes, skills and jobs, as Chelus reports them. All but jobs are to look at only: changing
 * them, and making a job, is done by asking Chelus in chat.
 */
final class Library {

    private static final int RUNS = 10;

    /** Asks before something that can't be taken back. */
    interface Sure {
        void ask(String question, String yes, Runnable then);
    }

    private final Context c;
    private final Chelus chelus;

    private final Sure sure;
    private final Shelf.Page jobs = this::jobList;
    /** The last page about a single job. */
    private Shelf.Page shown;
    private int news;
    private boolean up;

    Library(Context c, Chelus chelus, Sure sure) {
        this.c = c;
        this.chelus = chelus;
        this.sure = sure;
    }

    Shelf.Page memory() {
        return list("memory.list", "Nothing remembered yet.", (on, kept) -> {
            for (int i = 0; i < kept.size(); i++) {
                Kept k = kept.get(i);
                if (!k.heading) {
                    on.card(k.title);
                    continue;
                }
                on.heading(k.title, k.under);
                if (i + 1 == kept.size() || kept.get(i + 1).heading) on.note("Nothing yet.");
            }
        });
    }

    Shelf.Page notes() {
        return list("note.list", "No notes yet. Ask Chelus to write one down.", (on, kept) -> {
            for (Kept k : kept) {
                if (k.heading) on.note(k.title);
                else on.row(R.drawable.ic_note, k.title, k.under.isEmpty() ? Drawer.when(c, k.at) : k.under,
                        () -> on.push(k.title, text("note.read", k.name)));
            }
        });
    }

    Shelf.Page skills() {
        return list("skill.list", "No skills yet.", (on, kept) -> {
            for (Kept k : kept) on.row(R.drawable.ic_skill, k.title, k.under, () -> on.push(k.title, text("skill.read", k.name)));
        });
    }

    Shelf.Page jobs() { return jobs; }

    /** One job, by its id. Also from a notification, before Chelus is up. */
    Shelf.Page job(String id) { return shown = on -> job(on, id); }

    /** A job started or ended, or Chelus is up: the page about it, or about all of them, looks again. */
    void changed(Shelf on) {
        if (chelus.jobNews == news && chelus.connected == up) return;
        news = chelus.jobNews;
        up = chelus.connected;
        on.redraw(jobs);
        if (shown != null) on.redraw(shown);
    }

    private void jobList(Shelf on) {
        news = chelus.jobNews;
        up = chelus.connected;
        list("job.list", "No jobs yet. Ask Chelus in chat to do something on a schedule.", (to, kept) -> {
            for (Kept k : kept) to.row(R.drawable.ic_job, k.title, k.under, () -> to.push(k.title, job(k.name)));
            waking(to);
        }).fill(on);
    }

    /** What could keep a job from running on time, or its result from being seen. */
    private void waking(Shelf on) {
        on.note("The phone wakes up for them, also when Chelus is closed.");
        if (!((App) c.getApplicationContext()).notices().allowed()) {
            on.note("Notifications are off for Chelus, so you only see what a job found when you look here.");
            on.button("Notification settings", () -> settings(new Intent(Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                    .putExtra(Settings.EXTRA_APP_PACKAGE, c.getPackageName())));
        }
        if (!c.getSystemService(PowerManager.class).isIgnoringBatteryOptimizations(c.getPackageName())) {
            on.note("Some phones put apps to sleep to save battery, and then jobs run late or not at all. "
                    + "Setting Chelus to unrestricted prevents that.");
            on.button("Battery settings", () -> settings(new Intent(Settings.ACTION_APPLICATION_DETAILS_SETTINGS,
                    Uri.fromParts("package", c.getPackageName(), null))));
        }
    }

    private void settings(Intent i) {
        try {
            c.startActivity(i);
        } catch (ActivityNotFoundException e) {
            Toast.makeText(c, "Open Chelus in the phone's own settings", Toast.LENGTH_LONG).show();
        }
    }

    /** One job, as it is now. */
    private void job(Shelf on, String id) {
        news = chelus.jobNews;
        up = chelus.connected;
        int ticket = on.ticket();
        chelus.list("job.list", (kept, problem) -> {
            if (on.stale(ticket)) return;
            Kept k = null;
            for (int i = 0; kept != null && i < kept.size(); i++) if (kept.get(i).name.equals(id)) k = kept.get(i);
            if (k == null) {
                on.note(kept == null ? problem.message : "This job isn't there any more.");
                return;
            }
            on.note(k.under);
            if (k.at > 0) on.note("Next: " + next(k.at));
            if (!k.body.isEmpty()) on.card(k.body);
            LinearLayout under = on.slot();
            if (chelus.runs(id)) on.button("Stop it", () -> ask(on, under, "job.stop", id));
            else on.button("Run it now", () -> {
                on.say(under, "Starting\u2026");
                ask(on, under, "job.run", id);
            });
            if (k.state.equals("scheduled")) on.button("Pause", () -> ask(on, under, "job.pause", id));
            if (k.state.equals("paused")) on.button("Resume", () -> ask(on, under, "job.resume", id));
            String title = k.title;
            on.button("Remove", () -> sure.ask("Remove " + title + "?", "Remove it",
                    () -> ask(on, under, "job.remove", id)));
            on.heading("What it found", "");
            runs(on, on.slot(), id);
        });
    }

    private void ask(Shelf on, LinearLayout under, String method, String id) {
        int ticket = on.ticket();
        chelus.call(method, Chelus.json("job", id), (r, p) -> {
            if (on.stale(ticket)) return;
            if (p != null) on.say(under, p.message);
            else if (method.equals("job.remove")) on.back();
            else if (!method.equals("job.run")) on.redraw(shown);
        });
    }

    private void runs(Shelf on, LinearLayout to, String id) {
        int ticket = on.ticket();
        chelus.call("job.history", Chelus.json("job", id, "limit", RUNS), (r, p) -> {
            if (on.stale(ticket)) return;
            JSONArray runs = r == null ? null : r.optJSONArray("runs");
            on.into(to, () -> {
                if (r == null) on.note(p.message);
                else if (runs == null || runs.length() == 0) on.note("It hasn't run yet.");
                for (int i = 0; runs != null && i < runs.length(); i++) {
                    JSONObject run = runs.optJSONObject(i);
                    if (run == null) continue;
                    JSONObject error = run.optJSONObject("error");
                    String said = run.optString("text").trim();
                    if (error != null) said = error.optString("message") + (said.isEmpty() ? "" : "\n\n" + said);
                    on.note(Drawer.when(c, run.optDouble("started_at", 0)) + ", " + Kept.went(run.optString("status")));
                    if (!said.isEmpty()) on.card(said);
                }
            });
        });
    }

    /** A time to come. The sidebar's short form is for the past. */
    private String next(double at) {
        return DateUtils.formatDateTime(c, (long) (at * 1000), DateUtils.FORMAT_SHOW_TIME | DateUtils.FORMAT_SHOW_DATE
                | DateUtils.FORMAT_SHOW_WEEKDAY | DateUtils.FORMAT_ABBREV_ALL);
    }

    private interface Draw {
        void on(Shelf on, List<Kept> kept);
    }

    private Shelf.Page list(String method, String none, Draw draw) {
        return on -> {
            on.note("Asking Chelus\u2026");
            int ticket = on.ticket();
            chelus.list(method, (kept, problem) -> {
                if (on.stale(ticket)) return;
                on.clear();
                if (kept == null) on.note(problem.message);
                else if (kept.isEmpty()) on.note(none);
                else draw.on(on, kept);
            });
        };
    }

    private Shelf.Page text(String method, String name) {
        return on -> {
            int ticket = on.ticket();
            chelus.read(method, name, (words, problem) -> {
                if (on.stale(ticket)) return;
                if (words == null) on.note(problem.message);
                else on.markdown(withoutHeader(words));
            });
        };
    }

    /** A skill or note may open with settings between two lines of dashes. Those aren't reading matter. */
    static String withoutHeader(String s) {
        if (!s.startsWith("---\n")) return s;
        int end = s.indexOf("\n---", 3);
        if (end < 0) return s;
        int after = s.indexOf('\n', end + 4);
        return after < 0 ? "" : s.substring(after + 1).trim();
    }
}
