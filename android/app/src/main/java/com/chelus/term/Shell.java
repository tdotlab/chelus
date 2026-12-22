package com.chelus.term;

import android.os.SystemClock;
import android.os.Handler;
import android.os.Looper;
import android.system.ErrnoException;
import android.system.Os;

import com.chelus.link.Chelus;
import com.termux.terminal.TerminalBuffer;
import com.termux.terminal.TerminalColors;
import com.termux.terminal.TerminalEmulator;
import com.termux.terminal.TerminalSession;
import com.termux.terminal.TerminalSessionClient;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.FileInputStream;
import java.nio.charset.StandardCharsets;
import java.util.ArrayDeque;
import java.util.HashMap;
import java.util.List;
import java.util.Map;
import java.util.Properties;

/**
 * The person's own shell, and Chelus's commands printed into the same terminal. Belongs to the app
 * and not to a screen, so what runs in it survives leaving the app and turning the phone.
 */
public final class Shell implements TerminalSessionClient, Chelus.Commands {

    /** The screen that shows it, while there is one. */
    public interface Host {
        void drawn();

        void folder(String shown, String branch);

        void copy(String text);

        void paste();

        void ended();
    }

    /** A step can print a lot. The rest stays with Chelus; this is a terminal, not a log viewer. */
    private static final int MOST = 300;
    private static final String TAG = "\033[48;2;86;13;23m\033[38;2;245;245;245m chelus \033[0m ";

    private static final class Running {
        String part = "";
        int lines;
        int left;
    }

    private final Base base;
    private final File home;
    private final Chelus chelus;
    private Host host;
    private TerminalSession session;
    private boolean ready;
    private String folder = "";
    private String name = "sh", stuck = "";
    private long started;
    /** Printed as soon as the terminal has a place for it. */
    private final ArrayDeque<String> waiting = new ArrayDeque<>();
    private final Map<String, Running> running = new HashMap<>();

    public Shell(Base base, Chelus chelus) {
        this.base = base;
        home = base.home;
        this.chelus = chelus;
        Properties p = new Properties();
        String[] sixteen = {"#2C2C2C", "#F07A3C", "#4CC38A", "#E5B454", "#7FB2E0", "#BDBDBD", "#6FC3C3", "#D0D0D0",
                "#8A8A8A", "#FF9A66", "#6FDBA6", "#F2CB7C", "#A3CBF0", "#DADADA", "#94DADA", "#F5F5F5"};
        for (int i = 0; i < 16; i++) p.setProperty("color" + i, sixteen[i]);
        p.setProperty("foreground", "#ECECEC");
        p.setProperty("background", "#0F0F0F");
        p.setProperty("cursor", "#ECECEC");
        TerminalColors.COLOR_SCHEME.updateWith(p);
        chelus.commands(this);
    }

    public void host(Host h) { host = h; }

    public void unhost(Host h) { if (host == h) host = null; }

    /** The running session, started on first use. */
    public TerminalSession session() {
        if (session != null) return session;
        started = SystemClock.elapsedRealtime();
        stuck = "";
        home.mkdirs();
        ready = false;
        List<String> env = base.env();
        if (base.state() == Base.State.READY) {
            name = "bash";
            env.add("PS1=\\[\\e[32m\\]\\w\\[\\e[0m\\] \\$ ");
            session = new TerminalSession(base.prefix + "/bin/bash", home.getPath(), new String[]{"-bash"},
                    env.toArray(new String[0]), 4000, this);
            return session;
        }
        // No base in this build: Android's own shell, with the same prompt.
        name = "sh";
        String rc = base.files + "/shellrc";
        try (FileOutputStream out = new FileOutputStream(rc)) {
            out.write(RC.getBytes(StandardCharsets.UTF_8));
        } catch (IOException ignored) {
            // The shell still works, with a plainer prompt.
        }
        env.add("ENV=" + rc);
        session = new TerminalSession("/system/bin/sh", home.getPath(), new String[]{"sh"},
                env.toArray(new String[0]), 4000, this);
        return session;
    }

    private static final String RC = "_d() { case \"$PWD\" in \"$HOME\") print -rn -- \"~\";; "
            + "\"$HOME\"/*) print -rn -- \"~${PWD#\"$HOME\"}\";; *) print -rn -- \"$PWD\";; esac; }\n"
            + "PS1=$'\\001\\r\\001\\e[32m\\001$(_d)\\001\\e[0m\\001 $ '\n"
            + "alias ls='ls --color=auto'\n";

    /** Why the shell can't run, or nothing. */
    public String stuck() { return stuck; }

    public void retry() { stuck = ""; }

    /** Which shell it is. */
    public String name() { return name; }

    /** Types into the shell, as if at the keyboard. */
    public void type(String text) { if (session != null) session.write(text); }

    /** What is on the screen now, without the empty rows at its end. */
    public String screen() {
        TerminalEmulator e = session == null ? null : session.getEmulator();
        if (e == null) return "";
        return e.getScreen().getSelectedText(0, 0, e.mColumns, e.mRows - 1).replaceAll("[ \\t]+\\n", "\n").trim();
    }

    /** The shell's folder as a full path. */
    public String folder() { return folder.isEmpty() ? home.getPath() : folder; }

    /** Only the last two folders of a deep path, the way bash's prompt here does it. */
    static String trim(String path) {
        String start = path.startsWith("~/") ? "~/" : "/", rest = path.startsWith("~/") ? path.substring(2) : path.substring(1);
        int last = rest.lastIndexOf('/'), cut = last < 0 ? -1 : rest.lastIndexOf('/', last - 1);
        return cut < 0 ? path : (start.equals("/") ? "" : start) + ".../" + rest.substring(cut + 1);
    }

    /** A path the way a person reads it, with the home folder as "~". */
    public String shown(String path) {
        // Android has two names for the app's folder. A process may report either.
        String h = home.getPath(), p = path.replaceFirst("^/data/user/0/", "/data/data/");
        h = h.replaceFirst("^/data/user/0/", "/data/data/");
        return p.equals(h) ? "~" : p.startsWith(h + "/") ? trim("~" + p.substring(h.length())) : trim(path);
    }

    private final Handler later = new Handler(Looper.getMainLooper());
    private boolean looking;

    /** Finds out where the shell is now. Soon, and once, however much text just went by. */
    private void lookSoon() {
        if (looking) return;
        looking = true;
        later.postDelayed(() -> {
            looking = false;
            look();
        }, 200);
    }

    public void look() {
        if (session == null || !session.isRunning() || session.getPid() <= 0) return;
        String now;
        try {
            now = Os.readlink("/proc/" + session.getPid() + "/cwd");
        } catch (ErrnoException e) {
            return;
        }
        if (!now.equals(folder)) {
            folder = now;
            chelus.folder(now);
        }
        if (host != null) host.folder(shown(now), branch(new File(now)));
    }

    /** The git branch of a folder, read straight from its files, or "". */
    private static String branch(File in) {
        for (File f = in; f != null; f = f.getParentFile()) {
            File head = new File(f, ".git/HEAD");
            if (!head.isFile()) continue;
            try (InputStream s = new FileInputStream(head)) {
                byte[] b = new byte[200];
                int n = s.read(b);
                String t = new String(b, 0, Math.max(0, n), StandardCharsets.UTF_8).trim();
                return t.startsWith("ref: refs/heads/") ? t.substring(16) : t.length() > 7 ? t.substring(0, 7) : t;
            } catch (IOException e) {
                return "";
            }
        }
        return "";
    }

    // ---- Chelus's commands

    @Override
    public void began(String step, String command, String in, String by, String note) {
        running.put(step, new Running());
        String who = by.equals("job") ? TAG.replace("chelus", "job") : TAG;
        add(who + "\033[32m" + shown(in) + "\033[0m $ " + command.replace("\n", "\033[90m; \033[0m"));
        if (!note.isEmpty()) add("\033[90m# " + note + "\033[0m");
        flush();
    }

    @Override
    public void said(String step, String text) {
        Running r = running.get(step);
        if (r == null) return;
        r.part += text;
        int nl;
        while ((nl = r.part.indexOf('\n')) >= 0) {
            line(r, r.part.substring(0, nl));
            r.part = r.part.substring(nl + 1);
        }
        // A line that never ends must not grow for ever.
        if (r.part.length() > 8192) r.part = r.part.substring(r.part.length() - 4096);
        flush();
    }

    @Override
    public void finished(String step, String how) {
        Running r = running.remove(step);
        if (r == null) return;
        if (!r.part.isEmpty()) line(r, r.part);
        if (r.left > 0) add("\033[90m# " + r.left + " more lines\033[0m");
        if (!how.isEmpty()) add("\033[90m# " + how + "\033[0m");
        flush();
    }

    private void line(Running r, String s) {
        if (++r.lines <= MOST) add(s);
        else r.left++;
    }

    private void add(String line) {
        waiting.add(line);
        // With no terminal open nobody is reading along. Keep the newest.
        while (waiting.size() > 1000) waiting.poll();
    }

    private void flush() {
        TerminalEmulator e = session == null ? null : session.getEmulator();
        // A full-screen program has the terminal. Its screen is not ours to print on.
        if (e == null || !ready || waiting.isEmpty() || e.isAlternateBufferActive()) return;
        TerminalBuffer screen = e.getScreen();
        while (!waiting.isEmpty()) {
            int at = e.getCursorRow();
            while (at > 0 && screen.getLineWrap(at - 1)) at--;
            String out = Above.print(Above.rows(waiting.peek(), e.mColumns), e.mRows, at, e.getCursorRow(), e.getCursorCol());
            if (out == null) return;
            waiting.poll();
            byte[] b = out.getBytes(StandardCharsets.UTF_8);
            e.append(b, b.length);
        }
        if (host != null) host.drawn();
    }

    // ---- What the terminal reports

    @Override
    public void onTextChanged(TerminalSession s) {
        ready = true;
        flush();
        lookSoon();
        if (host != null) host.drawn();
    }

    @Override
    public void onSessionFinished(TerminalSession s) {
        if (s != session) return;
        // A shell that dies as it starts would only die again. Say why instead of trying forever.
        if (SystemClock.elapsedRealtime() - started < 2000 && s.getExitStatus() != 0) {
            TerminalEmulator e = s.getEmulator();
            String said = e == null ? "" : e.getScreen().getTranscriptText().trim();
            stuck = "The shell closed as soon as it started (" + s.getExitStatus() + ").\n" + said;
            android.util.Log.w("Chelus shell", stuck);
        }
        session = null;
        folder = "";
        if (host != null) host.ended();
    }

    @Override public void onTitleChanged(TerminalSession s) {}
    @Override public void onCopyTextToClipboard(TerminalSession s, String text) { if (host != null) host.copy(text); }
    @Override public void onPasteTextFromClipboard(TerminalSession s) { if (host != null) host.paste(); }
    @Override public void onBell(TerminalSession s) {}
    @Override public void onColorsChanged(TerminalSession s) {}
    @Override public void onTerminalCursorStateChange(boolean state) {}
    @Override public void setTerminalShellPid(TerminalSession s, int pid) {}
    @Override public Integer getTerminalCursorStyle() { return TerminalEmulator.TERMINAL_CURSOR_STYLE_BLOCK; }
    @Override public void logError(String tag, String m) { android.util.Log.e(tag, m); }
    @Override public void logWarn(String tag, String m) { android.util.Log.w(tag, m); }
    @Override public void logInfo(String tag, String m) {}
    @Override public void logDebug(String tag, String m) {}
    @Override public void logVerbose(String tag, String m) {}
    @Override public void logStackTraceWithMessage(String tag, String m, Exception e) { android.util.Log.e(tag, m, e); }
    @Override public void logStackTrace(String tag, Exception e) { android.util.Log.e(tag, "", e); }
    @Override public boolean hasLogLevelDebug() { return false; }
    @Override public boolean hasLogLevelVerbose() { return false; }
}
