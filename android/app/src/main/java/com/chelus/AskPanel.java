package com.chelus;

import android.content.Context;
import android.graphics.drawable.GradientDrawable;
import android.os.SystemClock;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import com.chelus.link.Conversation;
import com.chelus.ui.Look;
import com.chelus.ui.Mark;

/**
 * Takes the composer's place while Chelus waits for an OK, so it can't be missed or typed past.
 * What will really run comes first. Chelus's reason comes second, because that part is the model's
 * own words.
 */
final class AskPanel extends FrameLayout {

    interface Answered { void with(Conversation.Ask ask, String choice); }

    private static final int WRAP = ViewGroup.LayoutParams.WRAP_CONTENT, FULL = ViewGroup.LayoutParams.MATCH_PARENT;
    private static final int LINE = 0x61000000;

    private final Look look;
    private final Answered answered;
    private Conversation.Ask ask;
    private long since;

    AskPanel(Context c, Look look, Answered answered) {
        super(c);
        this.look = look;
        this.answered = answered;
        setClipChildren(false);
        setClipToPadding(false);
        setVisibility(GONE);
    }

    boolean up() { return ask != null; }

    /** Null puts it away. */
    @SuppressWarnings("deprecation") // The replacement needs a pane title that older screen readers skip.
    void show(Conversation.Ask now, boolean standIn) {
        if (now == ask) return;
        ask = now;
        removeAllViews();
        if (now == null) {
            setVisibility(GONE);
            return;
        }
        since = SystemClock.uptimeMillis();
        setVisibility(VISIBLE);
        Mark.Peek head = new Mark.Peek(getContext(), look.fill, look.on);
        LayoutParams h = new LayoutParams(look.px(40), look.px(30), Gravity.TOP | Gravity.END);
        h.topMargin = -look.px(23);
        h.setMarginEnd(look.px(26));
        addView(head, h);
        addView(body(now, standIn), new LayoutParams(FULL, WRAP));
        setTranslationY(look.px(60));
        setAlpha(0);
        animate().translationY(0).alpha(1).setDuration(160).start();
        announceForAccessibility("Chelus needs an OK. " + now.title);
    }

    private View body(Conversation.Ask a, boolean standIn) {
        LinearLayout box = new LinearLayout(getContext());
        box.setOrientation(LinearLayout.VERTICAL);
        GradientDrawable g = look.box(look.fill, 0, 0);
        float r = look.px(16);
        g.setCornerRadii(new float[]{r, r, r, r, 0, 0, 0, 0});
        box.setBackground(g);
        box.setPadding(look.px(16), look.px(14), look.px(16), look.px(4));
        // Swallow taps between the buttons.
        box.setClickable(true);

        TextView title = look.title(a.title, 21, look.on);
        title.setPadding(0, 0, look.px(60), 0);
        box.addView(title);

        // A shell command stands on its own, under the folder it runs in. Anything else comes with
        // Chelus's description of it.
        boolean shell = !a.command.isEmpty();
        if (shell && !a.folder.isEmpty()) {
            TextView in = look.mono(a.folder, 12, look.on);
            in.setAlpha(.8f);
            in.setPadding(0, look.px(6), 0, 0);
            box.addView(in);
        }
        String what = shell ? a.command : a.detail;
        if (!what.isEmpty()) {
            TextView detail = look.mono(what, 12, look.on);
            detail.setTextIsSelectable(true);
            detail.setPadding(look.px(10), look.px(7), look.px(10), look.px(7));
            Tall scroll = new Tall(getContext(), Math.round(getResources().getDisplayMetrics().heightPixels * .34f));
            scroll.setBackground(look.box(0x47000000, 0, 7));
            scroll.addView(detail);
            LinearLayout.LayoutParams l = new LinearLayout.LayoutParams(FULL, WRAP);
            l.topMargin = look.px(8);
            box.addView(scroll, l);
            TextView more = look.text("There's more. Scroll the box to read all of it.", 12, look.on);
            more.setPadding(0, look.px(6), 0, 0);
            more.setVisibility(GONE);
            box.addView(more);
            scroll.addOnLayoutChangeListener((v, l1, t1, r1, b1, l2, t2, r2, b2) -> {
                int want = detail.getHeight() > scroll.getHeight() ? VISIBLE : GONE;
                if (more.getVisibility() != want) more.post(() -> more.setVisibility(want));
            });
            if (!a.full.isEmpty() && !a.full.equals(what)) {
                TextView all = look.text("Show the whole file", 13, look.on);
                all.setGravity(Gravity.CENTER_VERTICAL);
                all.setMinHeight(look.px(40));
                all.setOnClickListener(v -> {
                    detail.setText(a.full);
                    all.setVisibility(GONE);
                });
                Look.role(all, "android.widget.Button");
                box.addView(all);
            }
        }
        if (a.hidden) {
            TextView odd = look.prose("This holds characters you can't see, so it may not do what it looks like.", 13, look.on);
            odd.setTypeface(Look.MEDIUM);
            odd.setPadding(0, look.px(8), 0, 0);
            box.addView(odd);
        }
        if (!a.reason.isEmpty()) {
            TextView why = look.prose("Chelus says: " + a.reason, 13, look.on);
            why.setPadding(0, look.px(8), 0, 0);
            box.addView(why);
        }
        if (standIn) {
            TextView act = look.prose("This is acted out. Nothing on your phone changes either way.", 12, look.on);
            act.setAlpha(.8f);
            act.setPadding(0, look.px(6), 0, 0);
            box.addView(act);
        }

        // Only what Chelus offers. Its own names for the lasting ones are kept for tools this app
        // doesn't know, since "session" and "always" then mean something else.
        boolean known = a.tool.equals("run_shell") || a.tool.equals("write_file") || a.tool.equals("edit_file");
        LinearLayout wide = new LinearLayout(getContext());
        wide.setOrientation(LinearLayout.VERTICAL);
        wide.setVisibility(GONE);
        for (Conversation.Choice c : a.choices) {
            if (c.id.equals("once") || c.id.equals("deny")) continue;
            String says = known && c.id.equals("session") ? "Allow every risky command in this chat"
                    : known && c.id.equals("always") ? "Always allow this exact " + (shell ? "command" : "change") : c.label;
            wide.addView(choice(says, c.id));
        }

        LinearLayout two = new LinearLayout(getContext());
        TextView deny = look.button("Deny", 0, look.on, look.on);
        deny.setOnClickListener(v -> answer("deny"));
        LinearLayout.LayoutParams d = new LinearLayout.LayoutParams(0, look.px(44), 1);
        d.setMarginEnd(look.px(8));
        two.addView(deny, d);
        TextView allow = look.button("Allow once", look.on, 0, look.fill);
        allow.setFilterTouchesWhenObscured(true);
        allow.setOnClickListener(v -> answer("once"));
        if (!a.offers("once")) allow.setVisibility(GONE);
        two.addView(allow, new LinearLayout.LayoutParams(0, look.px(44), 1.35f));
        LinearLayout.LayoutParams t = new LinearLayout.LayoutParams(FULL, WRAP);
        t.topMargin = look.px(6);
        box.addView(two, t);

        if (wide.getChildCount() == 0) {
            box.setPadding(look.px(16), look.px(14), look.px(16), look.px(10));
            return box;
        }
        TextView more = look.text("More choices", 13, look.on);
        more.setGravity(Gravity.CENTER);
        more.setMinHeight(look.px(40));
        more.setClickable(true);
        Look.role(more, "android.widget.Button");
        box.addView(more, new LinearLayout.LayoutParams(FULL, WRAP));
        box.addView(wide, new LinearLayout.LayoutParams(FULL, WRAP));
        more.setOnClickListener(v -> {
            more.setVisibility(GONE);
            wide.setVisibility(VISIBLE);
        });
        return box;
    }

    private View choice(String says, String choice) {
        LinearLayout row = new LinearLayout(getContext());
        row.setOrientation(LinearLayout.VERTICAL);
        View line = new View(getContext());
        line.setBackgroundColor(LINE);
        row.addView(line, new LinearLayout.LayoutParams(FULL, Math.max(1, look.px(1))));
        TextView t = look.text(says, 13.5f, look.on);
        t.setGravity(Gravity.CENTER_VERTICAL);
        t.setMinHeight(look.px(44));
        t.setClickable(true);
        t.setFilterTouchesWhenObscured(true);
        t.setOnClickListener(v -> answer(choice));
        Look.role(t, "android.widget.Button");
        row.addView(t, new LinearLayout.LayoutParams(FULL, WRAP));
        return row;
    }

    private void answer(String choice) {
        // A tap meant for the keyboard or the chat must not land on a button that just slid in.
        if (ask == null || (SystemClock.uptimeMillis() - since < 500 && !choice.equals("deny"))) return;
        answered.with(ask, choice);
    }

    /** Scrolls once it reaches a height, instead of pushing the buttons off the screen. */
    private static final class Tall extends ScrollView {
        private final int most;

        Tall(Context c, int most) {
            super(c);
            this.most = most;
            setScrollbarFadingEnabled(false);
        }

        @Override
        protected void onMeasure(int w, int h) {
            super.onMeasure(w, MeasureSpec.makeMeasureSpec(most, MeasureSpec.AT_MOST));
        }
    }
}
