package com.chelus;

import android.annotation.SuppressLint;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.graphics.Typeface;
import android.view.Gravity;
import android.view.HapticFeedbackConstants;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.InputMethodManager;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.chelus.term.Base;
import com.chelus.term.Shell;
import com.chelus.ui.Look;
import com.chelus.ui.Prose;
import com.termux.terminal.TerminalSession;
import com.termux.view.TerminalView;
import com.termux.view.TerminalViewClient;

/** The terminal: the shell itself, a line that says where it is, and the keys a phone lacks. */
final class TerminalPane extends LinearLayout implements Shell.Host, TerminalViewClient {

    interface Acts {
        /** Takes this to chat, to ask about it. */
        void ask(String text);
    }

    private static final int WRAP = ViewGroup.LayoutParams.WRAP_CONTENT, FULL = ViewGroup.LayoutParams.MATCH_PARENT;
    static final int BLACK = 0xFF0F0F0F, INK = 0xFFECECEC;
    private static final String PREFS = "terminal";

    private final Look look;
    private final Shell shell;
    private final Base base;
    private final Acts acts;
    private final TerminalView view;
    private final TextView where, wait;
    private final Runnable watch = this::start;
    private Key ctrl, alt;
    private float size;
    private boolean shown;

    TerminalPane(Context c, Look look, Shell shell, Base base, Acts acts) {
        super(c);
        this.look = look;
        this.shell = shell;
        this.base = base;
        this.acts = acts;
        setOrientation(VERTICAL);
        setBackgroundColor(BLACK);

        view = new TerminalView(c, null);
        view.setTerminalViewClient(this);
        size = c.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getFloat("size", 9);
        view.setTextSize(pixels());
        view.setTypeface(Typeface.MONOSPACE);
        view.setFocusable(true);
        view.setFocusableInTouchMode(true);
        view.setKeepScreenOn(false);
        FrameLayout middle = new FrameLayout(c);
        middle.addView(view, new FrameLayout.LayoutParams(FULL, FULL));
        wait = look.mono("", 12, INK);
        wait.setPadding(look.px(8), 0, look.px(8), look.px(8));
        wait.setVisibility(GONE);
        middle.addView(wait, new FrameLayout.LayoutParams(FULL, WRAP, Gravity.BOTTOM));
        LayoutParams v = new LayoutParams(FULL, 0, 1);
        v.setMargins(look.px(8), 0, look.px(8), look.px(4));
        addView(middle, v);

        LinearLayout line = new LinearLayout(c);
        line.setGravity(Gravity.CENTER_VERTICAL);
        line.setBackgroundColor(look.fill);
        where = look.text("sh", 10.5f, look.on);
        where.setTypeface(Look.MONO);
        where.setSingleLine();
        where.setEllipsize(android.text.TextUtils.TruncateAt.START);
        where.setPadding(look.px(8), 0, look.px(8), 0);
        line.addView(where, new LayoutParams(0, WRAP, 1));
        TextView ask = look.text("ask about this", 10.5f, look.on);
        ask.setTypeface(Look.MONO, Typeface.BOLD);
        ask.setGravity(Gravity.CENTER);
        ask.setPadding(look.px(12), 0, look.px(8), 0);
        ask.setOnClickListener(x -> {
            String s = shell.screen();
            if (!s.isEmpty()) acts.ask(s);
        });
        Look.role(ask, "android.widget.Button");
        line.addView(ask, new LayoutParams(WRAP, FULL));
        addView(line, new LayoutParams(FULL, look.px(24)));

        addView(keys(), new LayoutParams(FULL, WRAP));
    }

    // ---- Keys

    private final class Key extends TextView {
        final boolean sticky;
        boolean down;

        @SuppressLint("ClickableViewAccessibility") // It presses like any button. This only adds the repeat.
        Key(String face, String says, boolean sticky, Runnable act, boolean repeats) {
            super(TerminalPane.this.getContext());
            this.sticky = sticky;
            setText(face);
            setContentDescription(says);
            setTypeface(Look.MONO);
            setTextSize(11.5f);
            setTextColor(INK);
            setGravity(Gravity.CENTER);
            setBackground(look.press(look.box(0, 0, 6), BLACK));
            Look.role(this, "android.widget.Button");
            setOnClickListener(v -> {
                performHapticFeedback(HapticFeedbackConstants.KEYBOARD_TAP);
                if (sticky) set(!down);
                else act.run();
            });
            if (repeats) {
                Runnable again = new Runnable() {
                    @Override
                    public void run() {
                        if (!isPressed()) return;
                        act.run();
                        postDelayed(this, 60);
                    }
                };
                setOnLongClickListener(v -> {
                    post(again);
                    return true;
                });
            }
        }

        void set(boolean on) {
            down = on;
            setTextColor(on ? look.on : INK);
            setBackground(look.press(look.box(on ? look.fill : 0, 0, 6), BLACK));
            setSelected(on);
        }

        /** Whether it is held, and lets go of it: one press goes with one key. */
        boolean take() {
            boolean was = down;
            if (was) post(() -> set(false));
            return was;
        }
    }

    private View keys() {
        LinearLayout row = new LinearLayout(getContext());
        row.setPadding(look.px(4), 0, look.px(4), look.px(4));
        add(row, 1.2f, new Key("esc", "Escape", false, () -> press(KeyEvent.KEYCODE_ESCAPE), false));
        add(row, 1.2f, new Key("tab", "Tab", false, () -> press(KeyEvent.KEYCODE_TAB), true));
        add(row, 1.3f, ctrl = new Key("ctrl", "Control", true, null, false));
        add(row, 1.2f, alt = new Key("alt", "Alt", true, null, false));
        add(row, 1, new Key("-", "Hyphen", false, () -> put('-'), true));
        add(row, 1, new Key("/", "Slash", false, () -> put('/'), true));
        add(row, 1, new Key("|", "Pipe", false, () -> put('|'), true));
        add(row, 1, new Key("\u2190", "Left", false, () -> press(KeyEvent.KEYCODE_DPAD_LEFT), true));
        add(row, 1, new Key("\u2193", "Down", false, () -> press(KeyEvent.KEYCODE_DPAD_DOWN), true));
        add(row, 1, new Key("\u2191", "Up", false, () -> press(KeyEvent.KEYCODE_DPAD_UP), true));
        add(row, 1, new Key("\u2192", "Right", false, () -> press(KeyEvent.KEYCODE_DPAD_RIGHT), true));
        return row;
    }

    private void add(LinearLayout row, float weight, Key k) { row.addView(k, new LayoutParams(0, look.px(40), weight)); }

    private void press(int code) {
        view.onKeyDown(code, new KeyEvent(KeyEvent.ACTION_DOWN, code));
        view.onKeyUp(code, new KeyEvent(KeyEvent.ACTION_UP, code));
    }

    private void put(int c) { view.inputCodePoint(TerminalView.KEY_EVENT_SOURCE_VIRTUAL_KEYBOARD, c, false, false); }

    // ---- Coming and going

    void show(boolean now) {
        if (now == shown) return;
        shown = now;
        if (now) {
            shell.host(this);
            base.watch(watch);
            start();
        } else {
            base.unwatch(watch);
            if (view.isSelectingText()) view.stopTextSelectionMode();
            view.clearFocus();
        }
    }

    /** Opens the shell, or says what it's waiting for. */
    private void start() {
        Base.State s = base.state();
        boolean stuck = !shell.stuck().isEmpty(), up = !stuck && (s == Base.State.READY || s == Base.State.NONE);
        view.setVisibility(up ? VISIBLE : INVISIBLE);
        wait.setVisibility(up ? GONE : VISIBLE);
        if (!up) {
            if (stuck) {
                wait.setText(shell.stuck() + "\n\nTap to try again.");
                wait.setOnClickListener(v -> {
                    shell.retry();
                    start();
                });
                return;
            }
            wait.setText(s == Base.State.FAILED ? base.problem() + "\n\nTap to try again."
                    : "Unpacking the tools, " + (base.done() >> 20) + " of " + (base.total() >> 20) + " MB");
            wait.setOnClickListener(s == Base.State.FAILED ? v -> base.prepare() : null);
            return;
        }
        view.attachSession(shell.session());
        view.onScreenUpdated();
        view.requestFocus();
        shell.look();
    }

    void gone() {
        base.unwatch(watch);
        shell.unhost(this);
    }

    /** Back closes a selection before it does anything else. */
    boolean back() {
        if (!view.isSelectingText()) return false;
        view.stopTextSelectionMode();
        return true;
    }

    @Override public void drawn() { if (shown) view.onScreenUpdated(); }

    @Override
    public void folder(String path, String branch) { where.setText(shell.name() + "  " + path + (branch.isEmpty() ? "" : "  " + branch)); }

    @Override public void copy(String text) { Prose.copy(getContext(), text); }

    @Override
    public void paste() {
        ClipData c = getContext().getSystemService(ClipboardManager.class).getPrimaryClip();
        if (c == null || c.getItemCount() == 0 || view.mEmulator == null) return;
        CharSequence t = c.getItemAt(0).coerceToText(getContext());
        if (t != null && t.length() > 0) view.mEmulator.paste(t.toString());
    }

    /** "exit" gives a fresh shell, since a terminal with nothing in it is no use. */
    @Override
    public void ended() { if (shown) post(() -> { if (shown) start(); }); }

    // ---- What the terminal's view asks

    private int pixels() { return Math.max(4, Math.round(size * getResources().getDisplayMetrics().scaledDensity)); }

    @Override
    public float onScale(float scale) {
        if (scale > .9f && scale < 1.1f) return scale;
        size = Math.max(5, Math.min(32, size + (scale > 1 ? 1 : -1)));
        getContext().getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putFloat("size", size).apply();
        view.setTextSize(pixels());
        return 1;
    }

    @Override
    public void onSingleTapUp(MotionEvent e) {
        view.requestFocus();
        getContext().getSystemService(InputMethodManager.class).showSoftInput(view, 0);
    }

    @Override public void onAskAbout(String text) { if (!text.trim().isEmpty()) acts.ask(text.trim()); }
    @Override public boolean readControlKey() { return ctrl.take(); }
    @Override public boolean readAltKey() { return alt.take(); }
    @Override public boolean readShiftKey() { return false; }
    @Override public boolean readFnKey() { return false; }
    @Override public boolean shouldBackButtonBeMappedToEscape() { return false; }
    @Override public boolean shouldEnforceCharBasedInput() { return true; }
    @Override public boolean shouldUseCtrlSpaceWorkaround() { return false; }
    @Override public boolean isTerminalViewSelected() { return true; }
    @Override public void copyModeChanged(boolean copyMode) {}
    @Override public boolean onKeyDown(int code, KeyEvent e, TerminalSession s) { return false; }
    @Override public boolean onKeyUp(int code, KeyEvent e) { return false; }
    @Override public boolean onLongPress(MotionEvent e) { return false; }
    @Override public boolean onCodePoint(int c, boolean ctrlDown, TerminalSession s) { return false; }
    @Override public void onEmulatorSet() {}
    @Override public void logError(String tag, String m) { shell.logError(tag, m); }
    @Override public void logWarn(String tag, String m) { shell.logWarn(tag, m); }
    @Override public void logInfo(String tag, String m) {}
    @Override public void logDebug(String tag, String m) {}
    @Override public void logVerbose(String tag, String m) {}
    @Override public void logStackTraceWithMessage(String tag, String m, Exception e) { shell.logStackTraceWithMessage(tag, m, e); }
    @Override public void logStackTrace(String tag, Exception e) { shell.logStackTrace(tag, e); }
}
