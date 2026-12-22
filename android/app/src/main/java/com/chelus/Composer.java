package com.chelus;

import android.content.Context;
import android.content.res.ColorStateList;
import android.text.Editable;
import android.text.InputType;
import android.text.TextWatcher;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.KeyEvent;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.HorizontalScrollView;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.chelus.ui.Look;

import java.io.File;
import java.util.ArrayList;
import java.util.List;

/** Where the person types. The button at its end listens, sends or stops, whichever makes sense. */
final class Composer extends LinearLayout {

    interface Acts {
        /** Screen is what the terminal shows, or null. False keeps what was typed where it is. */
        boolean send(String text, List<String> files, String screen);

        void stop();

        void attach();

        void dictate();

        void model();
    }

    private static final int WRAP = ViewGroup.LayoutParams.WRAP_CONTENT, FULL = ViewGroup.LayoutParams.MATCH_PARENT;

    private final Look look;
    private final Acts acts;
    private final boolean canListen;
    private final EditText text;
    private final ImageView end;
    private final LinearLayout chips;
    private final TextView model;
    private final View strip;
    private final List<String> files = new ArrayList<>();
    private boolean working;
    private String screen;

    Composer(Context c, Look look, boolean canListen, Acts acts) {
        super(c);
        this.look = look;
        this.acts = acts;
        this.canListen = canListen;
        setOrientation(VERTICAL);
        setPadding(look.px(10), 0, look.px(10), look.px(12));

        LinearLayout box = new LinearLayout(c);
        box.setOrientation(VERTICAL);
        box.setBackground(look.box(look.card, look.rule, 26));

        chips = new LinearLayout(c);
        chips.setPadding(look.px(16), look.px(10), look.px(16), 0);
        HorizontalScrollView s = new HorizontalScrollView(c);
        s.setHorizontalScrollBarEnabled(false);
        s.addView(chips);
        s.setVisibility(GONE);
        strip = s;
        box.addView(s, new LayoutParams(FULL, WRAP));

        text = new EditText(c);
        text.setId(R.id.composer_text);
        text.setBackground(null);
        text.setHint("Message Chelus");
        text.setHintTextColor(look.mute);
        text.setTextColor(look.ink);
        text.setTypeface(Look.SANS);
        text.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15);
        text.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES
                | InputType.TYPE_TEXT_FLAG_AUTO_CORRECT | InputType.TYPE_TEXT_FLAG_MULTI_LINE);
        text.setImeOptions(EditorInfo.IME_FLAG_NO_EXTRACT_UI | EditorInfo.IME_FLAG_NO_FULLSCREEN);
        text.setMaxLines(6);
        text.setMinHeight(look.px(44));
        text.setPadding(look.px(16), look.px(13), look.px(16), look.px(5));
        text.setGravity(Gravity.CENTER_VERTICAL);
        text.addTextChangedListener(new TextWatcher() {
            @Override public void beforeTextChanged(CharSequence s, int a, int b, int n) {}
            @Override public void onTextChanged(CharSequence s, int a, int b, int n) {}
            @Override public void afterTextChanged(Editable s) { dress(); }
        });
        text.setOnKeyListener((v, code, e) -> {
            if (code != KeyEvent.KEYCODE_ENTER || !e.isCtrlPressed()) return false;
            if (e.getAction() == KeyEvent.ACTION_DOWN && !working) send();
            return true;
        });
        box.addView(text, new LayoutParams(FULL, WRAP));

        LinearLayout row = new LinearLayout(c);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setPadding(look.px(4), 0, look.px(3), look.px(3));
        ImageView plus = look.icon(R.drawable.ic_add, "Attach a file or photo", look.ink);
        plus.setOnClickListener(v -> acts.attach());
        row.addView(plus, new LayoutParams(look.px(44), look.px(44)));

        model = look.button("", look.soft, 0, look.ink);
        model.setId(R.id.composer_model);
        model.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
        model.setSingleLine();
        model.setMinHeight(look.px(44)); // setSingleLine() put "one line" in its place
        model.setEllipsize(android.text.TextUtils.TruncateAt.MIDDLE);
        model.setPadding(look.px(11), 0, look.px(7), 0);
        android.graphics.drawable.Drawable down = c.getDrawable(R.drawable.ic_down).mutate();
        down.setTint(look.mute);
        down.setBounds(0, 0, look.px(15), look.px(15));
        model.setCompoundDrawablesRelative(null, null, down, null);
        model.setCompoundDrawablePadding(look.px(3));
        model.setVisibility(GONE);
        model.setOnClickListener(v -> acts.model());
        // The pill is as wide as its words, up to all the room there is.
        FrameLayout room = new FrameLayout(c);
        room.addView(model, new FrameLayout.LayoutParams(WRAP, WRAP, Gravity.CENTER_VERTICAL | Gravity.START));
        row.addView(room, new LayoutParams(0, WRAP, 1));

        end = new ImageView(c);
        end.setScaleType(ImageView.ScaleType.CENTER);
        end.setClickable(true);
        end.setFocusable(true);
        Look.role(end, "android.widget.Button");
        end.setOnClickListener(v -> {
            if (working) acts.stop();
            else if (hasSomething()) send();
            else acts.dictate();
        });
        FrameLayout hold = new FrameLayout(c);
        hold.addView(end, new FrameLayout.LayoutParams(look.px(44), look.px(44)));
        row.addView(hold);
        box.addView(row, new LayoutParams(FULL, WRAP));
        addView(box, new LayoutParams(FULL, WRAP));
        dress();
    }

    /** The model and its reasoning. Empty while that isn't known. */
    void model(String label, boolean ready) {
        model.setVisibility(label.isEmpty() ? GONE : VISIBLE);
        if (label.contentEquals(model.getText())) return;
        model.setText(label);
        model.setContentDescription(ready ? "Model and reasoning: " + label : label);
    }

    void working(boolean w) {
        if (w == working) return;
        working = w;
        dress();
    }

    void insert(String more) {
        Editable e = text.getText();
        if (e.length() > 0 && !Character.isWhitespace(e.charAt(e.length() - 1))) e.append(' ');
        e.append(more);
        text.setSelection(e.length());
    }

    void addFile(String path) {
        files.add(path);
        dress();
        chips();
    }

    /** Takes along what is on the terminal's screen, to ask about it. */
    void addScreen(String text) {
        screen = text;
        chips();
        dress();
        this.text.requestFocus();
        getContext().getSystemService(InputMethodManager.class).showSoftInput(this.text, 0);
    }

    String screen() { return screen; }

    void hideKeyboard() {
        text.clearFocus();
        getContext().getSystemService(InputMethodManager.class).hideSoftInputFromWindow(getWindowToken(), 0);
    }

    ArrayList<String> files() { return new ArrayList<>(files); }

    private boolean hasSomething() { return screen != null || !files.isEmpty() || text.getText().toString().trim().length() > 0; }

    private void send() {
        if (!hasSomething()) return;
        String t = text.getText().toString().trim();
        List<String> f = new ArrayList<>(files);
        if (!acts.send(t, f, screen)) return;
        text.setText("");
        files.clear();
        screen = null;
        chips();
        dress();
    }

    private void dress() {
        boolean send = !working && hasSomething();
        if (working || send) {
            end.setImageResource(working ? R.drawable.ic_stop : R.drawable.ic_send);
            end.setImageTintList(ColorStateList.valueOf(look.on));
            end.setBackground(new android.graphics.drawable.InsetDrawable(
                    look.press(look.box(look.fill, 0, 18), look.fill), look.px(4)));
            end.setContentDescription(working ? "Stop" : "Send");
            end.setPadding(0, 0, 0, 0);
        } else {
            end.setImageResource(R.drawable.ic_mic);
            end.setImageTintList(ColorStateList.valueOf(look.ink));
            end.setBackground(null);
            end.setContentDescription("Dictate");
        }
        end.setVisibility(working || send || canListen ? VISIBLE : INVISIBLE);
    }

    private void chips() {
        chips.removeAllViews();
        strip.setVisibility(files.isEmpty() && screen == null ? GONE : VISIBLE);
        if (screen != null) {
            int n = screen.split("\n").length;
            chip("Terminal, " + (n == 1 ? "one line" : n + " lines"), () -> screen = null);
        }
        for (String path : files) chip(new File(path).getName(), () -> files.remove(path));
    }

    private void chip(String name, Runnable remove) {
        TextView t = look.text(name, 13, look.ink);
        t.setSingleLine();
        t.setEllipsize(android.text.TextUtils.TruncateAt.MIDDLE);
        t.setMaxWidth(look.px(200));
        t.setGravity(Gravity.CENTER_VERTICAL);
        t.setMinHeight(look.px(36));
        t.setPadding(look.px(10), 0, look.px(8), 0);
        t.setBackground(look.press(look.box(look.soft, 0, 9), look.soft));
        android.graphics.drawable.Drawable x = getContext().getDrawable(R.drawable.ic_close).mutate();
        x.setTint(look.mute);
        x.setBounds(0, 0, look.px(15), look.px(15));
        t.setCompoundDrawablesRelative(null, null, x, null);
        t.setCompoundDrawablePadding(look.px(6));
        t.setContentDescription("Remove " + name);
        t.setOnClickListener(v -> {
            remove.run();
            chips();
            dress();
        });
        LayoutParams l = new LayoutParams(WRAP, WRAP);
        l.setMarginEnd(look.px(6));
        chips.addView(t, l);
    }
}
