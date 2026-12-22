package com.chelus;

import android.content.Context;

import com.chelus.link.Chelus;
import com.chelus.link.Kept;

import java.util.List;

/**
 * Memory, notes, skills and jobs, as Chelus reports them. To look at only: changing them is done by
 * asking Chelus in chat.
 */
final class Library {

    /** Nothing wakes a sleeping phone for a job yet, so the pages say what to expect. */
    private static final String ASLEEP = "Jobs run while Chelus is open and the phone is awake. Waking it for them "
            + "isn't built yet.";

    private final Context c;
    private final Chelus chelus;

    Library(Context c, Chelus chelus) {
        this.c = c;
        this.chelus = chelus;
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

    Shelf.Page jobs() {
        return list("job.list", "No jobs yet. Ask Chelus in chat to do something on a schedule.", (on, kept) -> {
            for (Kept k : kept) on.row(R.drawable.ic_job, k.title, k.under, () -> on.push(k.title, job(k)));
            on.note(ASLEEP);
        });
    }

    private Shelf.Page job(Kept k) {
        return on -> {
            on.note(k.under);
            if (k.at > 0) on.note("Next run: " + Drawer.when(c, k.at));
            on.card(k.body);
            on.note("To change or remove a job, ask Chelus in chat.");
            on.note(ASLEEP);
        };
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
