package com.chelus.link;

import static com.chelus.link.Chelus.json;
import static com.chelus.link.Chelus.put;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.List;

/**
 * Pretends to be Chelus, so the screens can be built and tried before the real one can talk to
 * them. It speaks the same messages over the same link, runs nothing, reads nothing and has no
 * network. It says so in its first answer ("stand_in"), and the app shows that to the person.
 *
 * Certain words in a message pick a scene: see {@link #SCENES}. Delete this file once the real
 * program is wired in.
 */
public final class StandIn implements Link {

    /** What the empty screen offers to send. Each one shows a different part of the app. */
    public static final String[] SCENES = {
            "What's eating my storage?",
            "Write me something long",
            "Change a file for me",
            "Try something that fails",
            "Lose the connection",
            "Hit a rate limit",
            "Sign me out",
            "Fill up the phone",
    };

    private static final class Chat {
        final long id;
        String title;
        long updated;
        final List<JSONObject> rows = new ArrayList<>();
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

    private void ok(JSONObject call, JSONObject body) { out(json("re", call.optLong("id"), "ok", body)); }

    private void no(JSONObject call, String kind, String message) {
        out(json("re", call.optLong("id"), "error", json("kind", kind, "message", message)));
    }

    private void take(JSONObject c) {
        switch (c.optString("do")) {
            case "hello":
                ok(c, json("protocol", 1, "version", "stand-in", "stand_in", true, "chat", fresh().id));
                break;
            case "chats": list(c); break;
            case "new": ok(c, json("chat", fresh().id)); break;
            case "open": {
                Chat chat = find(c.optLong("chat"));
                if (chat == null) { no(c, "internal", "That conversation is gone."); break; }
                JSONObject o = json("chat", chat.id, "title", chat.title, "items", new JSONArray(chat.rows));
                put(o, "turn", chat.turn == null ? JSONObject.NULL : chat.turn);
                put(o, "ask", chat.ask == null ? JSONObject.NULL : chat.ask);
                ok(c, o);
                break;
            }
            case "send": {
                Chat chat = find(c.optLong("chat"));
                if (chat == null) { no(c, "internal", "That conversation is gone."); break; }
                if (chat.turn != null) { no(c, "busy", "Still working on the last message."); break; }
                chat.turn = "t" + (++next);
                chat.updated = now.seconds();
                chat.rows.add(json("type", "user", "item", "u" + (++next), "text", c.optString("text"),
                        "files", c.optJSONArray("files") == null ? new JSONArray() : c.optJSONArray("files")));
                ok(c, json("turn", chat.turn));
                out(json("ev", "turn", "chat", chat.id, "turn", chat.turn, "status", "started"));
                if (chat.title.isEmpty()) {
                    chat.title = shorten(c.optString("text"), 40);
                    out(json("ev", "title", "chat", chat.id, "title", chat.title));
                }
                play(chat, c.optString("text"), c.optJSONArray("files"));
                break;
            }
            case "stop": {
                Chat chat = find(c.optLong("chat"));
                ok(c, new JSONObject());
                if (chat != null && chat.turn != null) {
                    closeAsk(chat, "stopped");
                    chat.rows.add(json("type", "note", "text", "Stopped."));
                    end(chat, "stopped", null);
                }
                break;
            }
            case "answer": answer(c); break;
            default: no(c, "internal", "The stand-in doesn't know \"" + c.optString("do") + "\".");
        }
    }

    private void answer(JSONObject c) {
        for (Chat chat : chats) {
            if (chat.ask == null || !chat.ask.optString("ask").equals(c.optString("ask"))) continue;
            String choice = c.optString("choice");
            boolean offered = false;
            JSONArray choices = chat.ask.optJSONArray("choices");
            for (int i = 0; i < choices.length(); i++) offered |= choices.optString(i).equals(choice);
            Script after = chat.after;
            ok(c, new JSONObject());
            closeAsk(chat, offered ? choice : "deny");
            after.go(offered && !choice.equals("deny"));
            return;
        }
        no(c, "internal", "That question is already closed.");
    }

    private void closeAsk(Chat chat, String how) {
        if (chat.ask == null) return;
        String id = chat.ask.optString("ask");
        chat.ask = null;
        chat.after = null;
        out(json("ev", "ask_closed", "chat", chat.id, "ask", id, "how", how));
    }

    // ---- Scenes

    /** A turn under way. Every line waits its moment and is dropped if the turn has ended. */
    private final class Scene {
        final Chat chat;
        final String turn;
        long at = 500;

        Scene(Chat chat) {
            this.chat = chat;
            this.turn = chat.turn;
        }

        Scene pause(long ms) { at += ms; return this; }

        Scene run(Runnable what) {
            later.after(at, () -> { if (turn.equals(chat.turn)) what.run(); });
            return this;
        }

        Scene step(String label, String summary, long takes, boolean risky, String status) {
            final String id = "s" + (++next);
            run(() -> {
                chat.rows.add(json("type", "step", "step", id, "label", label, "status", "running", "risky", risky));
                out(json("ev", "step", "chat", chat.id, "turn", turn, "step", id, "label", label,
                        "status", "running", "risky", risky));
            });
            at += takes;
            run(() -> {
                for (JSONObject r : chat.rows) if (id.equals(r.optString("step"))) {
                    put(r, "status", status);
                    put(r, "summary", summary);
                }
                out(json("ev", "step", "chat", chat.id, "turn", turn, "step", id, "status", status, "summary", summary));
            });
            at += 150;
            return this;
        }

        /** Streams text a few words at a time, the way a model does. */
        Scene say(String text) {
            final String id = "m" + (++next);
            final JSONObject row = json("type", "say", "item", id, "text", "");
            run(() -> chat.rows.add(row));
            int from = 0, n = 0;
            while (from < text.length()) {
                int to = Math.min(text.length(), from + 5 + (n++ * 7) % 11);
                final String piece = text.substring(from, to), soFar = text.substring(0, to);
                run(() -> {
                    put(row, "text", soFar);
                    out(json("ev", "text", "chat", chat.id, "turn", turn, "item", id, "text", piece));
                });
                at += 34;
                from = to;
            }
            run(() -> out(json("ev", "say", "chat", chat.id, "turn", turn, "item", id, "text", text)));
            return this;
        }

        void ask(String title, String detail, String purpose, String[] choices, Script after) {
            run(() -> {
                JSONObject a = json("ev", "ask", "chat", chat.id, "turn", turn, "ask", "a" + (++next),
                        "title", title, "detail", detail, "purpose", purpose, "skill", JSONObject.NULL,
                        "expires", now.seconds() + 600);
                JSONArray c = new JSONArray();
                for (String s : choices) c.put(s);
                put(a, "choices", c);
                chat.ask = a;
                chat.after = after;
                out(a);
            });
        }

        void done() { run(() -> end(chat, "done", null)); }

        void fail(String kind, String message, long retryAt) {
            run(() -> {
                JSONObject e = json("kind", kind, "message", message, "retry_at", retryAt);
                chat.rows.add(json("type", "problem", "kind", kind, "message", message, "retry_at", retryAt));
                end(chat, "failed", e);
            });
        }
    }

    private void end(Chat chat, String status, JSONObject error) {
        String turn = chat.turn;
        chat.turn = null;
        chat.updated = now.seconds();
        for (JSONObject r : chat.rows)
            if (r.optString("type").equals("step") && r.optString("status").equals("running")) put(r, "status", "stopped");
        JSONObject e = json("ev", "turn", "chat", chat.id, "turn", turn, "status", status);
        if (error != null) put(e, "error", error);
        out(e);
    }

    private static final String[] ALL = {"once", "session", "always", "deny"};

    private void play(Chat chat, String text, JSONArray files) {
        final String t = text.toLowerCase(java.util.Locale.ROOT);
        final Scene s = new Scene(chat);
        if (t.contains("storage") || t.contains("eating")) {
            s.step("df -h /data", "6.1 GB free of 256 GB", 700, false, "ok")
                    .step("du -sh ~/storage/*", "Downloads 4.1 GB, Pictures 1.2 GB", 1300, false, "ok")
                    .step("ls -lS ~/storage/downloads", "41 files, five of them old APKs", 600, false, "ok")
                    .say("Your Downloads folder, mostly. It holds 4.1 GB, and 1.6 GB of that is five old installers. "
                            + "Those apps are already on the phone, so the files do nothing now. The rest is video.")
                    .pause(300)
                    .ask("Run this command?", "cd ~/storage/downloads\nrm tenrex-*.apk lemux-*.apk",
                            "These are five old installers, and deleting them frees 1.6 GB.", ALL, yes -> {
                                Scene n = new Scene(chat);
                                n.at = 100;
                                if (yes) n.step("rm tenrex-*.apk lemux-*.apk", "Five files removed", 1200, true, "ok")
                                        .say("Done. That gave you 1.6 GB back, and Downloads is down to 2.5 GB.").done();
                                else denied(n, "rm tenrex-*.apk lemux-*.apk", "Fine, I left all five where they are.");
                            });
        } else if (t.contains("long")) {
            s.say(LONG).done();
        } else if (t.contains("file for me") || t.contains("change a file")) {
            s.step("Read bin/backup-notes", "12 lines", 500, false, "ok")
                    .say("The backup sends your notes even when nothing changed. I can make it check first.")
                    .pause(200)
                    .ask("Edit a file on the phone",
                            "File: bin/backup-notes\n  #!/bin/sh\n  set -e\n+ [ notes -nt .last-backup ] || exit 0\n"
                                    + "  tar czf notes.tgz notes\n- scp notes.tgz backup:notes/\n"
                                    + "+ scp notes.tgz backup:notes/$(date +%F).tgz\n+ touch .last-backup\n  rm notes.tgz",
                            "This skips the backup when your notes haven't changed, and dates each copy.",
                            new String[]{"once", "deny"}, yes -> {
                                Scene n = new Scene(chat);
                                n.at = 100;
                                if (yes) n.step("Edit bin/backup-notes", "3 lines added, 1 removed", 500, true, "ok")
                                        .say("Changed. The next backup is Sunday at 9:00 PM.").done();
                                else denied(n, "Edit bin/backup-notes", "Okay, the script stays as it was.");
                            });
        } else if (t.contains("fails")) {
            s.step("ping -c1 backup", "unknown host backup", 900, false, "failed")
                    .step("cat ~/.ssh/config", "No such file or directory", 400, false, "failed")
                    .step("ls ~/bin", "backup-notes, today", 400, false, "ok")
                    .say("I couldn't reach `backup`. There is no entry for it in your SSH config, so the phone doesn't "
                            + "know where to look. Give me its address and I'll add it.").done();
        } else if (t.contains("connection") || t.contains("offline")) {
            s.step("df -h /data", "6.1 GB free of 256 GB", 600, false, "ok")
                    .say("Looking that up n").fail("offline", "The phone lost its connection.", 0);
        } else if (t.contains("rate limit")) {
            s.pause(400).fail("rate_limited", "The model is taking no more requests for now.", now.seconds() + 21);
        } else if (t.contains("sign me out") || t.contains("signed out")) {
            s.pause(400).fail("signed_out", "Your ChatGPT sign-in ran out.", 0);
        } else if (t.contains("fill up")) {
            s.step("pkg install python", "No space left on device", 1500, true, "failed")
                    .fail("no_space", "The phone is full, so nothing more can be saved.", 0);
        } else {
            String heard = files != null && files.length() > 0
                    ? "I got your message and " + (files.length() == 1 ? "a file" : files.length() + " files") + ". "
                    : "I got your message. ";
            s.say(heard + "I'm only a stand-in for Chelus, so I can't think about it or do anything. "
                    + "Start a new conversation to see what I can act out.").done();
        }
    }

    private void denied(Scene n, String label, String then) {
        n.step(label, "You said no", 0, true, "denied").say(then).done();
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

    private void list(JSONObject call) {
        String q = call.optString("query").trim().toLowerCase(java.util.Locale.ROOT);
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
                    snippet = shorten(text.substring(Math.max(0, at - 12)).replace('\n', ' '), 60);
                    break;
                }
                if (snippet.isEmpty()) continue;
            }
            out.put(json("chat", c.id, "title", c.title, "updated", c.updated, "snippet", snippet));
        }
        ok(call, json("chats", out));
    }

    private static String shorten(String s, int max) {
        s = s.trim();
        return s.length() <= max ? s : s.substring(0, max - 3).trim() + "...";
    }

    private void seed() {
        long day = 86400, n = now.seconds();
        Chat a = new Chat(nextChat++, "Fix the notes backup", n - day);
        user(a, "Did the notes backup go through?");
        say(a, "", "No. It failed Sunday night because the phone had no connection. I can run it now.");
        user(a, "Not on mobile data");
        say(a, "", "Okay. It tries again Sunday at 9:00 PM.");
        say(a, "Morning reading, 8:41 AM", "Three papers worth opening today. The first one is short.");
        say(a, "Watch the Chelus repo, 3:00 PM", "Nothing new.");
        chats.add(a);
        Chat b = new Chat(nextChat++, "Which Linux base is smaller", n - 3 * day);
        user(b, "Is Alpine smaller than Termux?");
        say(b, "", "On its own, yes. Once you count what it needs to run inside an app, they come out close.");
        chats.add(b);
        Chat c = new Chat(nextChat++, "Reading list from arXiv", n - 7 * day);
        user(c, "Find me something on small language models");
        c.rows.add(json("type", "step", "step", "seed1", "label", "Search arXiv", "summary", "24 results", "status", "ok"));
        say(c, "", "Two that fit on a phone:\n\n1. One on **quantizing** models under 1 GB\n2. One on running them "
                + "without a GPU\n\nWant the abstracts?");
        chats.add(c);
    }

    private void user(Chat c, String text) {
        c.rows.add(json("type", "user", "item", "u" + (++next), "text", text));
    }

    private void say(Chat c, String label, String text) {
        c.rows.add(json("type", "say", "item", "m" + (++next), "label", label, "text", text));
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
