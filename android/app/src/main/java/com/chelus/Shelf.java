package com.chelus;

import android.content.Context;
import android.content.res.ColorStateList;
import android.text.Editable;
import android.text.InputType;
import android.text.TextUtils;
import android.text.TextWatcher;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import com.chelus.ui.Look;
import com.chelus.ui.Prose;

import java.util.ArrayList;
import java.util.List;

/**
 * A page over the chat with a way back: what the sidebar opens. Pages stack, so a folder or a note
 * goes on top of the list it came from.
 */
final class Shelf extends FrameLayout {

    /** Draws itself with the calls below, right away or when an answer comes. */
    interface Page {
        void fill(Shelf on);
    }

    private static final int WRAP = ViewGroup.LayoutParams.WRAP_CONTENT, FULL = ViewGroup.LayoutParams.MATCH_PARENT;

    private static final class Open {
        final String title;
        final Page page;
        int scrolled;

        Open(String title, Page page) {
            this.title = title;
            this.page = page;
        }
    }

    final Look look;
    private final Runnable closed;
    private final TextView title;
    private final ScrollView scroll;
    /** Where the next line goes. */
    private LinearLayout list;
    private final List<Open> stack = new ArrayList<>();
    /** Goes up whenever another page takes the screen, so a late answer knows to stay quiet. */
    private int drawn;

    Shelf(Context c, Look look, Runnable closed) {
        super(c);
        this.look = look;
        this.closed = closed;
        setVisibility(GONE);
        setClickable(true);
        setBackgroundColor(look.bg);

        LinearLayout column = new LinearLayout(c);
        column.setOrientation(LinearLayout.VERTICAL);
        LinearLayout bar = new LinearLayout(c);
        bar.setGravity(Gravity.CENTER_VERTICAL);
        bar.setPadding(look.px(4), look.px(2), look.px(12), look.px(2));
        ImageView back = look.icon(R.drawable.ic_back, "Back", look.ink);
        back.setOnClickListener(v -> back());
        bar.addView(back, new LinearLayout.LayoutParams(look.px(44), look.px(44)));
        title = look.title("", 22, look.title);
        title.setSingleLine();
        title.setEllipsize(TextUtils.TruncateAt.MIDDLE);
        title.setPadding(look.px(4), 0, 0, 0);
        bar.addView(title, new LinearLayout.LayoutParams(0, WRAP, 1));
        column.addView(bar, new LinearLayout.LayoutParams(FULL, WRAP));

        list = new LinearLayout(c);
        list.setOrientation(LinearLayout.VERTICAL);
        list.setPadding(look.px(8), 0, look.px(8), look.px(24));
        scroll = new ScrollView(c);
        scroll.addView(list, new LayoutParams(FULL, WRAP));
        column.addView(scroll, new LinearLayout.LayoutParams(FULL, 0, 1));
        addView(column);
    }

    boolean isOpen() { return !stack.isEmpty(); }

    /** Starts over with this page, as when the sidebar picks a place. */
    void open(String name, Page page) {
        stack.clear();
        hideKeyboard();
        stack.add(new Open(name, page));
        draw();
        setVisibility(VISIBLE);
        setAlpha(0);
        animate().alpha(1).setDuration(140).withEndAction(null).start();
    }

    void push(String name, Page page) {
        if (stack.isEmpty()) return;
        stack.get(stack.size() - 1).scrolled = scroll.getScrollY();
        stack.add(new Open(name, page));
        draw();
    }

    /** Draws the page on top again, as another one. */
    void swap(String name, Page page) {
        if (stack.isEmpty()) return;
        stack.set(stack.size() - 1, new Open(name, page));
        draw();
    }

    void back() {
        if (stack.size() > 1) {
            stack.remove(stack.size() - 1);
            draw();
        } else close();
    }

    void close() {
        if (stack.isEmpty()) return;
        stack.clear();
        hideKeyboard();
        drawn++;
        setVisibility(GONE);
        list.removeAllViews();
        closed.run();
    }

    private void draw() {
        Open top = stack.get(stack.size() - 1);
        title.setText(top.title);
        drawn++;
        list.removeAllViews();
        scroll.scrollTo(0, 0);
        top.page.fill(this);
        if (top.scrolled > 0) scroll.post(() -> scroll.scrollTo(0, top.scrolled));
    }

    // ---- What a page draws with

    /** Take one before asking for something, and drop the answer if {@link #stale} says so. */
    int ticket() { return drawn; }

    boolean stale(int ticket) { return ticket != drawn; }

    void clear() { list.removeAllViews(); }

    /** An empty place further up the page, to fill or change later. */
    LinearLayout slot() {
        LinearLayout l = new LinearLayout(getContext());
        l.setOrientation(LinearLayout.VERTICAL);
        list.addView(l, new LinearLayout.LayoutParams(FULL, WRAP));
        return l;
    }

    /** Whatever is drawn meanwhile goes in that place, instead of what it held. */
    void into(LinearLayout slot, Runnable draw) {
        LinearLayout was = list;
        slot.removeAllViews();
        list = slot;
        draw.run();
        list = was;
    }

    /** One line in that place: how something went. */
    void say(LinearLayout slot, String words, boolean bad) {
        slot.removeAllViews();
        if (words.isEmpty()) return;
        TextView t = look.prose(words, 14, bad ? look.bad : look.mute);
        t.setPadding(look.px(10), look.px(8), look.px(10), look.px(4));
        slot.addView(t);
        slot.announceForAccessibility(words);
    }

    /** A line to type in. A secret one shows dots, and the keyboard is told not to learn from it. */
    EditText field(String hint, boolean secret) {
        EditText e = new EditText(getContext());
        e.setBackground(look.box(look.card, look.rule, 14));
        e.setHint(hint);
        e.setHintTextColor(look.mute);
        e.setTextColor(look.ink);
        e.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15);
        e.setSingleLine();
        e.setInputType(InputType.TYPE_CLASS_TEXT | (secret ? InputType.TYPE_TEXT_VARIATION_PASSWORD
                : InputType.TYPE_TEXT_VARIATION_URI | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS));
        e.setTypeface(Look.SANS); // After the input type, which picks a typewriter face for secrets.
        e.setImeOptions(EditorInfo.IME_ACTION_DONE | EditorInfo.IME_FLAG_NO_EXTRACT_UI
                | EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING);
        if (secret) e.setImportantForAutofill(IMPORTANT_FOR_AUTOFILL_NO);
        e.setPadding(look.px(14), 0, look.px(14), 0);
        LinearLayout.LayoutParams l = new LinearLayout.LayoutParams(FULL, look.px(48));
        l.setMargins(look.px(4), look.px(6), look.px(4), look.px(4));
        list.addView(e, l);
        return e;
    }

    void typed(EditText in, Runnable then) {
        in.addTextChangedListener(new TextWatcher() {
            @Override public void beforeTextChanged(CharSequence s, int a, int b, int n) {}
            @Override public void onTextChanged(CharSequence s, int a, int b, int n) {}
            @Override public void afterTextChanged(Editable s) { then.run(); }
        });
    }

    void hideKeyboard() {
        getContext().getSystemService(InputMethodManager.class).hideSoftInputFromWindow(getWindowToken(), 0);
    }

    /** A code to read or type over somewhere else. */
    void big(String words) {
        TextView t = look.mono(words, 26, look.ink);
        t.setTextIsSelectable(true);
        t.setGravity(Gravity.CENTER);
        t.setPadding(look.px(10), look.px(18), look.px(10), look.px(18));
        t.setBackground(look.box(look.card, look.rule, 16));
        LinearLayout.LayoutParams l = new LinearLayout.LayoutParams(FULL, WRAP);
        l.setMargins(look.px(4), look.px(6), look.px(4), look.px(6));
        list.addView(t, l);
    }

    void mainButton(String name, Runnable tap) {
        TextView t = look.mainButton(name);
        t.setOnClickListener(v -> tap.run());
        LinearLayout.LayoutParams l = new LinearLayout.LayoutParams(FULL, look.px(48));
        l.setMargins(look.px(4), look.px(6), look.px(4), 0);
        list.addView(t, l);
    }

    /** A line to tap, or just to read when tap is null. */
    void row(int icon, String name, String under, Runnable tap) {
        LinearLayout row = new LinearLayout(getContext());
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setMinimumHeight(look.px(52));
        row.setPadding(look.px(10), look.px(8), look.px(10), look.px(8));
        if (icon != 0) {
            ImageView i = new ImageView(getContext());
            i.setImageResource(icon);
            i.setImageTintList(ColorStateList.valueOf(look.mute));
            LinearLayout.LayoutParams l = new LinearLayout.LayoutParams(look.px(20), look.px(20));
            l.setMarginEnd(look.px(12));
            row.addView(i, l);
        }
        LinearLayout words = new LinearLayout(getContext());
        words.setOrientation(LinearLayout.VERTICAL);
        TextView t = look.text(name, 15, look.ink);
        t.setSingleLine();
        t.setEllipsize(TextUtils.TruncateAt.MIDDLE);
        words.addView(t);
        if (!under.isEmpty()) {
            TextView u = look.prose(under, 12, look.mute);
            u.setMaxLines(3);
            u.setEllipsize(TextUtils.TruncateAt.END);
            u.setPadding(0, look.px(3), 0, 0);
            words.addView(u);
        }
        row.addView(words, new LinearLayout.LayoutParams(0, WRAP, 1));
        if (tap != null) {
            row.setBackground(look.press(look.box(0, 0, 14), look.bg));
            row.setOnClickListener(v -> tap.run());
            Look.role(row, "android.widget.Button");
        }
        list.addView(row, new LinearLayout.LayoutParams(FULL, WRAP));
    }

    void heading(String name, String under) {
        TextView t = look.text(name, 13, look.ink);
        t.setTypeface(Look.MEDIUM);
        t.setPadding(look.px(10), look.px(16), look.px(10), look.px(2));
        list.addView(t);
        if (under.isEmpty()) return;
        TextView u = look.text(under, 12, look.mute);
        u.setPadding(look.px(10), 0, look.px(10), look.px(4));
        list.addView(u);
    }

    /** Whole text that can be selected, in its own card. */
    void card(String words) {
        TextView t = look.prose(words, 15, look.ink);
        t.setTextIsSelectable(true);
        t.setPadding(look.px(14), look.px(10), look.px(14), look.px(10));
        t.setBackground(look.box(look.card, look.rule, 16));
        LinearLayout.LayoutParams l = new LinearLayout.LayoutParams(FULL, WRAP);
        l.setMargins(look.px(2), look.px(6), look.px(2), 0);
        list.addView(t, l);
    }

    /** A quiet line: where this is, or why there is nothing. */
    void note(String words) {
        TextView t = look.prose(words, 13, look.mute);
        t.setPadding(look.px(10), look.px(6), look.px(10), look.px(6));
        list.addView(t, new LinearLayout.LayoutParams(FULL, WRAP));
    }

    void plain(String words, boolean mono) {
        TextView t = mono ? look.mono(words, 12, look.ink) : look.prose(words, 15, look.ink);
        t.setTextIsSelectable(true);
        t.setPadding(look.px(10), look.px(8), look.px(10), look.px(8));
        list.addView(t, new LinearLayout.LayoutParams(FULL, WRAP));
    }

    void markdown(String words) {
        Prose p = new Prose(getContext(), look);
        p.show(words);
        p.setPadding(look.px(10), look.px(8), look.px(10), look.px(8));
        list.addView(p, new LinearLayout.LayoutParams(FULL, WRAP));
    }

    void button(String name, Runnable tap) {
        TextView t = look.plainButton(name);
        t.setOnClickListener(v -> tap.run());
        LinearLayout.LayoutParams l = new LinearLayout.LayoutParams(WRAP, look.px(44));
        l.setMargins(look.px(8), look.px(8), look.px(8), 0);
        list.addView(t, l);
    }
}
