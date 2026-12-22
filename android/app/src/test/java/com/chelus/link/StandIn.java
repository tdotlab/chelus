package com.chelus.link;

import static com.chelus.link.Chelus.json;
import static com.chelus.link.Chelus.put;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.List;

/**
 * A pretend Chelus for tests: it speaks the same messages over the same link and acts out scenes,
 * so the app's side of the link can be tested on a clock the test turns by hand. Nothing of it
 * ships in the app. {@link RealChelusTest} runs the real program.
 *
 * Certain words in a message pick a scene: see {@link #SCENES}.
 */
public final class StandIn implements Link {

    /** Each one shows a different part of the app. */
    public static final String[] SCENES = {
            "What's eating my storage?",
            "Write me something long",
            "Change a file for me",
            "Try something that fails",
            "Lose the connection",
            "Hit a rate limit",
            "Sign me out",
            "Fill up the phone",
            "Finish a job",
    };

    private static final class Chat {
        final long id;
        String title;
        long updated;
        final List<JSONObject> rows = new ArrayList<>();
        int turns;
        String turn;
        JSONObject ask;
        Script after;

        Chat(long id, String title, long updated) {
            this.id = id;
            this.title = title;
            this.updated = updated;
        }
    }

    /** What happens once an approval is answered. */
    private interface Script { void go(boolean allowed); }

    private final Later later;
    private final Now now;
    private Ear ear;
    private final List<Chat> chats = new ArrayList<>();
    private String folder = "";
    private long nextChat = 1;
    private int next;

    public interface Now { long seconds(); }

    public StandIn(Later later, Now now) {
        this.later = later;
        this.now = now;
        seed();
    }

    @Override
    public void start(Ear ear) { this.ear = ear; }

    @Override
    public void stop() { ear = null; }

    @Override
    public void write(String line) {
        final JSONObject call;
        try {
            call = new JSONObject(line);
        } catch (JSONException e) {
            return;
        }
        later.after(20, () -> take(call));
    }

    private void out(JSONObject o) { if (ear != null) ear.line(o.toString()); }

    private void yes(JSONObject call, JSONObject result) { out(json("id", call.optLong("id"), "result", result)); }

    private void no(JSONObject call, String type, String message) {
        out(json("id", call.optLong("id"), "error", json("type", type, "message", message)));
    }

    private void take(JSONObject call) {
        JSONObject p = call.optJSONObject("params");
        if (p == null) p = new JSONObject();
        Chat chat = find(p.optLong("session"));
        String method = call.optString("method");
        if (chat == null && (method.equals("chat.open") || method.equals("chat.send"))) {
            no(call, "not_found", "That conversation is gone.");
            return;
        }
        switch (method) {
            case "hello":
                folder = p.optString("folder");
                yes(call, json("protocol", 1, "chelus", "stand-in", "session", fresh().id,
                        "running", new JSONArray(), "approvals", new JSONArray()));
                break;
            case "chat.list": list(call, p); break;
            case "chat.new": yes(call, json("session", fresh().id)); break;
            case "chat.open":
                yes(call, json("session", chat.id, "title", chat.title, "summarized", false, "items", new JSONArray(chat.rows)));
                break;
            case "chat.send": {
                if (chat.turn != null) { no(call, "busy", "Still working on the last message."); break; }
                chat.turn = chat.id + "." + (++chat.turns);
                chat.updated = now.seconds();
                String text = p.optString("text");
                JSONObject you = json("kind", "you", "turn", chat.turn, "text", text, "at", now.seconds());
                JSONObject screen = p.optJSONObject("terminal");
                int lines = 0;
                if (screen != null) {
                    lines = screen.optString("text").split("\n").length;
                    put(you, "terminal", json("folder", screen.optString("folder"), "lines", lines));
                }
                chat.rows.add(you);
                yes(call, json("turn", chat.turn));
                out(json("event", "turn.start", "turn", chat.turn, "session", chat.id));
                if (chat.title.isEmpty()) chat.title = text.isEmpty() ? "From the terminal" : shorten(text.split("\n")[0], 40);
                play(chat, text, lines);
                break;
            }
            case "chat.stop":
                yes(call, json("stopping", chat != null && chat.turn != null));
                if (chat != null && chat.turn != null) {
                    closeAsk(chat, "stopped", null);
                    end(chat, "turn.stopped", new JSONObject());
                }
                break;
            case "approval.answer": answer(call, p); break;
            case "memory.list": yes(call, sampleMemory()); break;
            case "note.list": yes(call, json("notes", new JSONArray().put(json("name", "Sample note", "updated", now.seconds() - 3600)), "total", 1)); break;
            case "note.read":
                yes(call, json("name", p.optString("name"), "text", "# Sample note\n\nThis note is made up by the stand-in. "
                        + "With the real Chelus, this page shows the Markdown notes it keeps.", "rev", "0"));
                break;
            case "skill.list": yes(call, sampleSkills()); break;
            case "skill.read":
                yes(call, json("name", p.optString("name"), "text", "# " + p.optString("name") + "\n\nThe stand-in only "
                        + "has the names. With the real Chelus, this page shows the skill's instructions.",
                        "files", new JSONArray()));
                break;
            case "job.list":
                yes(call, json("jobs", new JSONArray().put(json("id", "sample", "name", "Sample job",
                        "schedule", "every day at 07:00", "state", "scheduled",
                        "prompt", "Made up by the stand-in: find three papers worth opening.",
                        "next_at", now.seconds() + 3600))));
                break;
            case "shell.folder":
                folder = p.optString("path");
                yes(call, json("folder", folder));
                break;
            default: no(call, "unsupported", "The stand-in doesn't know " + method + ".");
        }
    }

    private void answer(JSONObject call, JSONObject p) {
        for (Chat chat : chats) {
            if (chat.ask == null || !chat.ask.optString("id").equals(p.optString("id"))) continue;
            String choice = p.optString("choice");
            if (!new Conversation.Ask(chat.ask).offers(choice)) {
                no(call, "bad_request", "That wasn't one of the choices.");
                return;
            }
            Script after = chat.after;
            String outcome = choice.equals("deny") ? "denied" : "allowed";
            yes(call, json("outcome", outcome, "turn", chat.turn));
            closeAsk(chat, outcome, choice);
            after.go(outcome.equals("allowed"));
            return;
        }
        no(call, "already_answered", "That question is already closed.");
    }

    private void closeAsk(Chat chat, String outcome, String choice) {
        if (chat.ask == null) return;
        JSONObject a = chat.ask;
        chat.ask = null;
        chat.after = null;
        out(json("event", "approval.closed", "id", a.optString("id"), "turn", a.optString("turn"),
                "step", a.optString("step"), "outcome", outcome, "choice", choice == null ? JSONObject.NULL : choice));
    }

    // ---- What it pretends to keep. The screens that show these say they are samples.

    private static JSONObject sampleMemory() {
        return json("memory", json("used", 62, "limit", 2200, "entries",
                        new JSONArray().put(json("id", "m1", "text", "Sample: notes are backed up on Sunday evenings."))),
                "user", json("used", 39, "limit", 1375, "entries",
                        new JSONArray().put(json("id", "u1", "text", "Sample: prefers short, direct answers."))));
    }

    /** The names and descriptions of the skills Chelus starts with. */
    private static JSONObject sampleSkills() {
        String[][] starters = {
                {"arxiv", "Use when finding or reading arXiv research papers."},
                {"blocked-page-recovery", "Use when web_fetch hits a 403, 429, bot wall or paywall."},
                {"grounded-citations", "Use when an answer rests on pages you fetched."},
                {"systematic-debugging", "Use when something fails and the cause is unknown."},
        };
        JSONArray all = new JSONArray();
        for (String[] s : starters) all.put(json("name", s[0], "description", s[1], "pinned", false));
        return json("skills", all);
    }

    // ---- Scenes

    /** A turn under way. Every line waits its moment and is dropped if the turn has ended. */
    private final class Scene {
        final Chat chat;
        final String turn;
        long at = 500;
        String lastWords = "";

        Scene(Chat chat) {
            this.chat = chat;
            this.turn = chat.turn;
        }

        Scene pause(long ms) { at += ms; return this; }

        Scene run(Runnable what) {
            later.after(at, () -> { if (turn.equals(chat.turn)) what.run(); });
            return this;
        }

        /** A command, with what it prints. */
        Scene shell(String command, String output, String summary, long takes, int exit) {
            return step(turn + "." + (++next), command, true, output, summary, takes, exit == 0 ? "done" : "failed", exit, false);
        }

        Scene step(String title, String summary, long takes, String status) {
            return step(turn + "." + (++next), title, false, "", summary, takes, status, 0, false);
        }

        Scene step(String id, String title, boolean command, String output, String summary, long takes, String status,
                   int exit, boolean asked) {
            JSONObject row = json("kind", "step", "turn", turn, "step", id, "title", title,
                    "tool", command ? "run_shell" : asked ? "edit_file" : "read_file");
            if (asked) put(row, "approval", json("choice", "once"));
            run(() -> {
                JSONObject e = json("event", "step.start", "turn", turn, "session", chat.id, "step", id,
                        "tool", command ? "run_shell" : asked ? "edit_file" : "read_file", "title", title, "by", "chelus", "at", now.seconds());
                if (command) {
                    put(e, "command", title);
                    put(e, "folder", folder);
                }
                if (asked) put(e, "approval", json("choice", "once", "at", now.seconds()));
                out(e);
            });
            at += takes;
            if (!output.isEmpty()) run(() -> out(json("event", "step.output", "step", id, "text", output)));
            run(() -> {
                put(row, "status", status);
                put(row, "ok", status.equals("done"));
                put(row, "summary", summary);
                chat.rows.add(row);
                out(json("event", "step.end", "step", id, "status", status, "summary", summary, "exit_code", exit));
            });
            at += 150;
            return this;
        }

        /** Streams text a few words at a time, the way a model does. */
        Scene say(String text) {
            final int part = ++next;
            lastWords = text;
            int from = 0, n = 0;
            while (from < text.length()) {
                int to = Math.min(text.length(), from + 5 + (n++ * 7) % 11);
                final String piece = text.substring(from, to);
                run(() -> out(json("event", "reply.delta", "turn", turn, "part", part, "text", piece)));
                at += 34;
                from = to;
            }
            run(() -> {
                chat.rows.add(json("kind", "chelus", "turn", turn, "text", text, "at", now.seconds()));
                out(json("event", "part.end", "turn", turn, "part", part, "final", true));
            });
            return this;
        }

        void ask(String tool, String title, String command, String folder, String detail, String reason,
                 boolean lasting, Script after) {
            final String step = turn + "." + (++next);
            run(() -> {
                JSONArray choices = new JSONArray();
                choices.put(json("id", "once", "label", "Allow once"));
                if (lasting) {
                    choices.put(json("id", "session", "label", "Allow risky tools this conversation"));
                    choices.put(json("id", "always", "label", "Always this action"));
                }
                choices.put(json("id", "deny", "label", "Deny"));
                JSONObject a = json("id", "a_" + (++next), "turn", turn, "session", chat.id, "step", step, "tool", tool,
                        "title", title, "command", command, "folder", folder, "detail", detail, "reason", reason,
                        "choices", choices, "asked_at", now.seconds(), "expires_at", now.seconds() + 1800,
                        "hidden_characters", false);
                chat.ask = a;
                chat.after = yes -> {
                    if (!yes) {
                        String said = command.isEmpty() ? title : command;
                        chat.rows.add(json("kind", "step", "turn", turn, "step", step, "title", said, "tool", tool,
                                "status", "denied", "ok", false, "summary", "You said no",
                                "approval", json("choice", "deny")));
                        out(json("event", "step.end", "step", step, "status", "denied", "summary", "You said no"));
                    }
                    after.go(yes);
                };
                out(json("event", "approval.asked", "approval", a));
            });
        }

        void done() {
            run(() -> end(chat, "turn.done", json("reply", lastWords, "steps", 0, "changes", new JSONArray())));
        }

        void fail(String type, String message, long retryAt) {
            run(() -> {
                JSONObject e = json("type", type, "message", message);
                if (retryAt > 0) put(e, "retry_at", retryAt);
                end(chat, "turn.failed", json("error", e));
            });
        }
    }

    private void end(Chat chat, String event, JSONObject more) {
        put(more, "event", event);
        put(more, "turn", chat.turn);
        put(more, "session", chat.id);
        chat.turn = null;
        chat.updated = now.seconds();
        out(more);
    }

    private void play(Chat chat, String text, int lines) {
        final String t = text.toLowerCase(java.util.Locale.ROOT);
        final Scene s = new Scene(chat);
        if (t.contains("eating")) {
            s.shell("df -h /data", "Filesystem       Size  Used Avail Use% Mounted on\n/dev/block/dm-8  228G  222G  6.1G  98% /data\n",
                            "6.1 GB free of 256 GB", 700, 0)
                    .shell("du -sh ~/storage/*", "4.1G\tstorage/downloads\n1.2G\tstorage/pictures\n",
                            "Downloads 4.1 GB, Pictures 1.2 GB", 1300, 0)
                    .shell("ls -lS ~/storage/downloads | head -4", "total 4298112\n-rw-rw---- 1 u0 media 1932735283 Nov 30 tour.mp4\n"
                            + "-rw-rw---- 1 u0 media  367001600 Nov 12 lemux-0.9.apk\n-rw-rw---- 1 u0 media  356515840 Dec  2 tenrex-0.7.apk\n",
                            "41 files, five of them old APKs", 600, 0)
                    .say("Your Downloads folder, mostly. It holds 4.1 GB, and 1.6 GB of that is five old installers. "
                            + "Those apps are already on the phone, so the files do nothing now. The rest is video.")
                    .pause(300)
                    .ask("run_shell", "Run a shell command on the phone", "rm tenrex-*.apk lemux-*.apk",
                            "~/storage/downloads", "$ rm tenrex-*.apk lemux-*.apk\n(timeout: 120s)",
                            "These are five old installers, and deleting them frees 1.6 GB.", true, yes -> {
                                Scene n = then(chat);
                                if (yes) n.step(n.turn + "." + (++next), "rm tenrex-*.apk lemux-*.apk", true, "", "Five files removed", 1200, "done", 0, true)
                                        .say("Done. That gave you 1.6 GB back, and Downloads is down to 2.5 GB.").done();
                                else n.say("Fine, I left all five where they are.").done();
                            });
        } else if (t.contains("something long")) {
            s.say(LONG).done();
        } else if (t.contains("change a file")) {
            s.step("Read bin/backup-notes", "12 lines", 500, "done")
                    .say("The backup sends your notes even when nothing changed. I can make it check first.")
                    .pause(200)
                    .ask("edit_file", "Edit a file on the phone", "", "",
                            "File: bin/backup-notes\n  #!/bin/sh\n  set -e\n+ [ notes -nt .last-backup ] || exit 0\n"
                                    + "  tar czf notes.tgz notes\n- scp notes.tgz backup:notes/\n"
                                    + "+ scp notes.tgz backup:notes/$(date +%F).tgz\n+ touch .last-backup\n  rm notes.tgz",
                            "This skips the backup when your notes haven't changed, and dates each copy.",
                            false, yes -> {
                                Scene n = then(chat);
                                if (yes) n.step(n.turn + "." + (++next), "Edit bin/backup-notes", false, "", "3 lines added, 1 removed", 500, "done", 0, true)
                                        .say("Changed. The next backup is Sunday at 9:00 PM.").done();
                                else n.say("Okay, the script stays as it was.").done();
                            });
        } else if (t.contains("that fails")) {
            s.shell("ping -c1 backup", "ping: unknown host backup\n", "unknown host backup", 900, 2)
                    .shell("cat ~/.ssh/config", "cat: .ssh/config: No such file or directory\n", "No such file or directory", 400, 1)
                    .shell("ls ~/bin", "backup-notes  today\n", "backup-notes, today", 400, 0)
                    .say("I couldn't reach `backup`. There is no entry for it in your SSH config, so the phone doesn't "
                            + "know where to look. Give me its address and I'll add it.").done();
        } else if (t.contains("lose the connection")) {
            s.shell("df -h /data", "/dev/block/dm-8  228G  222G  6.1G  98% /data\n", "6.1 GB free of 256 GB", 600, 0)
                    .run(() -> out(json("event", "turn.waiting", "turn", s.turn, "attempt", 1, "of", 2,
                            "retry_at", now.seconds() + 2,
                            "error", json("type", "offline", "message", "The phone lost its connection."))))
                    .pause(2000)
                    .run(() -> out(json("event", "turn.waiting", "turn", s.turn, "attempt", 2, "of", 2,
                            "retry_at", now.seconds() + 4,
                            "error", json("type", "offline", "message", "The phone lost its connection."))))
                    .pause(4000)
                    .fail("offline", "Still no connection, so I stopped here.", 0);
        } else if (t.contains("rate limit")) {
            s.pause(400).fail("rate_limited", "The model is taking no more requests for now.", now.seconds() + 21);
        } else if (t.contains("sign me out")) {
            s.pause(400).fail("signed_out", "Your ChatGPT sign-in ran out.", 0);
        } else if (t.contains("fill up")) {
            s.step("Save notes/today.md", "No space left on device", 900, "failed")
                    .fail("phone_full", "The phone is full, so nothing more can be saved.", 0);
        } else if (t.contains("finish a job")) {
            s.pause(300).say("Here's what a job looks like when it reports back.").done();
            long when = s.at + 900;
            later.after(when, () -> out(json("event", "job.start", "run", next + 1, "job", "seed", "name", "Morning reading")));
            later.after(when + 1500, () -> out(json("event", "job.done", "run", ++next, "job", "seed", "name", "Morning reading",
                    "status", "ok", "finished_at", now.seconds(),
                    "text", "Three papers worth opening today. The first one is short.")));
        } else if (lines > 0) {
            s.say("I got " + (lines == 1 ? "one line" : lines + " lines") + " from your terminal. The real Chelus will "
                    + "read them and answer. I'm only a stand-in, so I can't.").done();
        } else {
            int files = 0;
            for (String line : text.split("\n")) if (line.startsWith("/")) files++;
            String heard = files == 0 ? "I got your message. "
                    : "I got your message and " + (files == 1 ? "a file" : files + " files") + ". ";
            s.say(heard + "I'm only a stand-in for Chelus, so I can't think about it or do anything. "
                    + "Start a new conversation to see what I can act out.").done();
        }
    }

    private Scene then(Chat chat) {
        Scene n = new Scene(chat);
        n.at = 100;
        return n;
    }

    // ---- Conversations

    private Chat fresh() {
        // One empty conversation is enough. A second "new" goes back to it.
        for (Chat c : chats) if (c.rows.isEmpty()) { c.updated = now.seconds(); return c; }
        Chat c = new Chat(nextChat++, "", now.seconds());
        chats.add(c);
        return c;
    }

    private Chat find(long id) {
        for (Chat c : chats) if (c.id == id) return c;
        return null;
    }

    private void list(JSONObject call, JSONObject p) {
        String q = p.optString("query").trim().toLowerCase(java.util.Locale.ROOT);
        List<Chat> hits = new ArrayList<>(chats);
        hits.sort((a, b) -> Long.compare(b.updated, a.updated));
        JSONArray out = new JSONArray();
        for (Chat c : hits) {
            if (c.rows.isEmpty()) continue;
            String snippet = "";
            if (!q.isEmpty() && !c.title.toLowerCase(java.util.Locale.ROOT).contains(q)) {
                for (JSONObject r : c.rows) {
                    String text = r.optString("text");
                    int at = text.toLowerCase(java.util.Locale.ROOT).indexOf(q);
                    if (at < 0) continue;
                    snippet = shorten(text.substring(Math.max(0, at - 12)).replace('\n', ' ').replaceAll("[*`#]+", ""), 60);
                    break;
                }
                if (snippet.isEmpty()) continue;
            }
            out.put(json("id", c.id, "title", c.title, "updated", c.updated, "snippet", snippet));
        }
        yes(call, json("sessions", out));
    }

    private static String shorten(String s, int max) {
        s = s.trim();
        return s.length() <= max ? s : s.substring(0, max - 3).trim() + "...";
    }

    private void seed() {
        long day = 86400, n = now.seconds();
        Chat a = new Chat(nextChat++, "Fix the notes backup", n - day);
        you(a, "Did the notes backup go through?");
        said(a, "No. It failed Sunday night because the phone had no connection. I can run it now.");
        you(a, "Not on mobile data");
        said(a, "Okay. It tries again Sunday at 9:00 PM.");
        you(a, "Is the script still in bin?");
        did(a, "ls -l ~/bin", "backup-notes, 12 lines");
        said(a, "Yes, `~/bin/backup-notes`, unchanged since Friday.");
        chats.add(a);
        Chat b = new Chat(nextChat++, "Which Linux base is smaller", n - 3 * day);
        you(b, "Is Alpine smaller than Termux?");
        said(b, "On its own, yes. Once you count what it needs to run inside an app, they come out close.");
        chats.add(b);
        Chat c = new Chat(nextChat++, "Reading list from arXiv", n - 7 * day);
        you(c, "Find me something on small language models");
        did(c, "Search arXiv", "24 results");
        said(c, "Two that fit on a phone:\n\n1. One on **quantizing** models under 1 GB\n2. One on running them "
                + "without a GPU\n\nWant the abstracts?");
        chats.add(c);
    }

    private void you(Chat c, String text) {
        c.turn = c.id + "." + (++c.turns);
        c.rows.add(json("kind", "you", "turn", c.turn, "text", text));
    }

    private void did(Chat c, String title, String summary) {
        c.rows.add(json("kind", "step", "turn", c.turn, "step", c.turn + "." + (++next), "title", title, "ok", true, "summary", summary));
    }

    private void said(Chat c, String text) {
        c.rows.add(json("kind", "chelus", "turn", c.turn, "text", text));
        c.turn = null;
    }

    private static final String LONG = "Here is a long answer, to see how the app handles one while it's still being "
            + "written.\n\n## Backing up a folder\n\nA backup is only worth having if you can get things *back* out of "
            + "it. So the plan has three parts:\n\n1. Pack the folder into one file\n2. Copy it somewhere that isn't "
            + "this phone\n3. Unpack it once, to prove it works\n\nThe first two fit in a short script:\n\n```sh\n"
            + "#!/bin/sh\nset -e\ncd ~\ntar czf notes.tgz notes\nscp notes.tgz backup:notes/$(date +%F).tgz\n"
            + "rm notes.tgz\n```\n\nThe `set -e` line matters most. Without it, a failed copy would still delete the "
            + "only file you made.\n\n### What it costs\n\n| What | Size | Time |\n| --- | --- | --- |\n"
            + "| Notes | 2 MB | 3 s |\n| Photos | 1.2 GB | 14 min |\n\nPhotos are the problem, so I'd leave them out "
            + "and keep:\n\n- your notes\n- anything in `~/bin`\n- the **memory** file, which is small\n\nThe full "
            + "manual for tar is at [gnu.org](https://www.gnu.org/software/tar/manual/), though you won't need it "
            + "for this.";
}
