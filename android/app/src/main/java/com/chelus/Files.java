package com.chelus;

import android.content.Context;

import com.chelus.ui.Prose;

import java.io.File;
import java.io.FileInputStream;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Arrays;
import java.util.List;
import java.util.function.Consumer;

/**
 * The home folder that Chelus and the terminal share, to look through. It only reads: nothing here
 * changes or deletes a file.
 */
final class Files {

    /** More than this in one folder is for the terminal. */
    private static final int MOST_ROWS = 400;
    /** As much of a file as is worth putting on a phone screen. */
    private static final int MOST_BYTES = 64 * 1024;

    private final Context c;
    private final File home;
    /** Puts a file on the message being written. */
    private final Consumer<String> attach;

    Files(Context c, File home, Consumer<String> attach) {
        this.c = c;
        this.home = home;
        this.attach = attach;
    }

    Shelf.Page root() { return folder(home, false); }

    private static final class Entry {
        File file;
        boolean folder;
        String under;
    }

    private Shelf.Page folder(File dir, boolean hidden) {
        return on -> {
            on.note(shown(dir));
            int ticket = on.ticket();
            // A folder can hold thousands of files, so it is read away from the screen's thread.
            new Thread(() -> {
                File[] all = dir.listFiles();
                List<Entry> entries = new ArrayList<>();
                int left = 0, unseen = 0;
                if (all != null) {
                    Arrays.sort(all, (a, b) -> a.isDirectory() != b.isDirectory() ? (a.isDirectory() ? -1 : 1)
                            : a.getName().compareToIgnoreCase(b.getName()));
                    for (File f : all) {
                        if (!hidden && f.getName().startsWith(".")) {
                            unseen++;
                            continue;
                        }
                        if (entries.size() == MOST_ROWS) {
                            left++;
                            continue;
                        }
                        Entry e = new Entry();
                        e.file = f;
                        e.folder = f.isDirectory();
                        e.under = e.folder ? "" : size(f.length()) + ", " + Drawer.when(c, f.lastModified() / 1000d);
                        entries.add(e);
                    }
                }
                int more = left, dots = unseen;
                on.post(() -> {
                    if (on.stale(ticket)) return;
                    if (all == null) on.note(dir.exists() ? "This folder can't be read." : "This folder isn't there any more.");
                    else if (entries.isEmpty()) {
                        on.note(dir.equals(home) ? "Nothing here yet. Files you attach land in attachments, and whatever "
                                + "you make in the terminal shows up here." : "Nothing in this folder.");
                    }
                    for (Entry e : entries) {
                        on.row(e.folder ? R.drawable.ic_folder : R.drawable.ic_file, e.file.getName(), e.under,
                                () -> on.push(e.file.getName(), e.folder ? folder(e.file, hidden) : file(e.file)));
                    }
                    if (more > 0) on.note("And " + more + " more. The terminal can list them all.");
                    if (hidden || dots > 0) {
                        on.button(hidden ? "Hide hidden files" : "Show hidden files", () -> on.swap(
                                dir.equals(home) ? "Files" : dir.getName(), folder(dir, !hidden)));
                    }
                });
            }).start();
        };
    }

    private Shelf.Page file(File f) {
        return on -> {
            on.note(shown(f));
            if (!f.isFile()) {
                on.note(f.exists() ? "This isn't an ordinary file." : "This file isn't there any more.");
                return;
            }
            on.button("Attach to a message", () -> attach.accept(f.getPath()));
            on.button("Copy path", () -> Prose.copy(c, f.getPath()));
            int ticket = on.ticket();
            new Thread(() -> {
                byte[] bytes = null;
                long whole = f.length();
                try (InputStream in = new FileInputStream(f)) {
                    byte[] b = new byte[MOST_BYTES];
                    int have = 0;
                    for (int n; have < b.length && (n = in.read(b, have, b.length - have)) > 0; ) have += n;
                    bytes = Arrays.copyOf(b, have);
                } catch (IOException ignored) {
                    // Said below.
                }
                String words = bytes == null || binary(bytes) ? null : new String(bytes, StandardCharsets.UTF_8);
                boolean unread = bytes == null, cut = bytes != null && whole > bytes.length;
                on.post(() -> {
                    if (on.stale(ticket)) return;
                    if (unread) on.note("This file can't be read.");
                    else if (words == null) on.note("Not a text file, " + size(whole) + ".");
                    else if (words.isEmpty()) on.note("This file is empty.");
                    else if (f.getName().endsWith(".md")) on.markdown(words);
                    else on.plain(words, true);
                    if (cut && words != null) on.note("Only the first " + size(MOST_BYTES) + " of " + size(whole) + " is shown.");
                });
            }).start();
        };
    }

    /** A zero byte near the start is what gives a binary file away. */
    static boolean binary(byte[] b) {
        for (int i = 0; i < b.length && i < 8192; i++) if (b[i] == 0) return true;
        return false;
    }

    /** The path the way the terminal writes it, with ~ for home. */
    private String shown(File f) {
        String path = f.getPath(), root = home.getPath();
        if (path.equals(root)) return "~";
        return path.startsWith(root + "/") ? "~" + path.substring(root.length()) : path;
    }

    static String size(long bytes) {
        if (bytes < 1024) return bytes + " B";
        if (bytes < 1024 * 1024) return (bytes + 512) / 1024 + " KB";
        return Inside.mb(bytes);
    }
}
