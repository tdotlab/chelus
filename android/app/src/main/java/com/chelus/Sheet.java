package com.chelus;

import android.content.Context;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.GradientDrawable;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import com.chelus.ui.Look;

import java.util.List;
import java.util.function.IntConsumer;

/** The app's one kind of menu: choices that slide up from the bottom. Long ones scroll. */
final class Sheet extends FrameLayout {

    private static final int WRAP = ViewGroup.LayoutParams.WRAP_CONTENT, FULL = ViewGroup.LayoutParams.MATCH_PARENT;

    private final Look look;
    private final LinearLayout box;
    private final ScrollView scroll;
    private boolean open;

    Sheet(Context c, Look look) {
        super(c);
        this.look = look;
        setVisibility(GONE);
        View shade = new View(c);
        shade.setBackgroundColor(0x99000000);
        shade.setContentDescription("Close");
        shade.setOnClickListener(v -> close());
        addView(shade, new LayoutParams(FULL, FULL));
        box = new LinearLayout(c);
        box.setOrientation(LinearLayout.VERTICAL);
        GradientDrawable g = look.box(look.card, 0, 0);
        float r = look.px(16);
        g.setCornerRadii(new float[]{r, r, r, r, 0, 0, 0, 0});
        box.setPadding(look.px(8), look.px(8), look.px(8), look.px(10));
        scroll = new ScrollView(c) {
            @Override
            protected void onMeasure(int w, int h) {
                // Some of what is underneath stays in sight, and in reach to close this.
                super.onMeasure(w, MeasureSpec.makeMeasureSpec(MeasureSpec.getSize(h) * 7 / 10, MeasureSpec.AT_MOST));
            }
        };
        scroll.setBackground(g);
        scroll.setClipToOutline(true);
        scroll.setClickable(true);
        scroll.setVerticalScrollBarEnabled(false);
        scroll.addView(box);
        addView(scroll, new LayoutParams(FULL, WRAP, Gravity.BOTTOM));
    }

    boolean isOpen() { return open; }

    /** Names and what they do, in turn. */
    void open(Object... choices) {
        clear();
        for (int i = 0; i + 1 < choices.length; i += 2) choice((String) choices[i], (Runnable) choices[i + 1]);
        show();
    }

    // ---- Built up by whoever opens it

    void clear() { box.removeAllViews(); }

    void heading(String words) {
        TextView t = look.text(words, 12, look.mute);
        t.setPadding(look.px(12), look.px(10), look.px(12), look.px(6));
        if (android.os.Build.VERSION.SDK_INT >= 28) t.setAccessibilityHeading(true);
        box.addView(t, new LinearLayout.LayoutParams(FULL, WRAP));
    }

    void note(String words) {
        TextView t = look.prose(words, 14, look.mute);
        t.setPadding(look.px(12), look.px(6), look.px(12), look.px(8));
        box.addView(t, new LinearLayout.LayoutParams(FULL, WRAP));
    }

    void choice(String name, Runnable act) { row(name, act); }

    /** One of several, of which one holds. */
    void option(String name, boolean holds, Runnable act) {
        TextView t = row(name, act);
        Look.radio(t, holds);
        if (!holds) return;
        t.setTypeface(Look.MEDIUM);
        Drawable tick = getContext().getDrawable(R.drawable.ic_check).mutate();
        tick.setTint(look.ink);
        t.setCompoundDrawablesRelativeWithIntrinsicBounds(null, null, tick, null);
    }

    /** A few short options next to each other. */
    void options(List<String> names, int holds, IntConsumer act) {
        LinearLayout line = new LinearLayout(getContext());
        line.setPadding(look.px(8), 0, look.px(8), look.px(4));
        TextView held = null;
        for (int i = 0; i < names.size(); i++) {
            int at = i;
            boolean on = i == holds;
            TextView t = look.button(names.get(i), on ? look.fill : 0, on ? 0 : look.rule, on ? look.on : look.ink);
            Look.radio(t, on);
            t.setOnClickListener(v -> {
                close();
                act.accept(at);
            });
            LinearLayout.LayoutParams l = new LinearLayout.LayoutParams(WRAP, WRAP);
            l.setMarginEnd(look.px(6));
            line.addView(t, l);
            if (on) held = t;
        }
        HorizontalScrollView s = new HorizontalScrollView(getContext());
        s.setHorizontalScrollBarEnabled(false);
        s.addView(line);
        box.addView(s, new LinearLayout.LayoutParams(FULL, WRAP));
        TextView to = held;
        if (to != null) s.post(() -> s.scrollTo(Math.max(0, to.getRight() + look.px(8) - s.getWidth()), 0));
    }

    private TextView row(String name, Runnable act) {
        TextView t = look.text(name, 15, look.ink);
        t.setGravity(Gravity.CENTER_VERTICAL);
        t.setMinHeight(look.px(46));
        t.setPadding(look.px(12), 0, look.px(12), 0);
        t.setBackground(look.press(look.box(0, 0, 8), look.card));
        t.setOnClickListener(v -> {
            close();
            act.run();
        });
        Look.role(t, "android.widget.Button");
        box.addView(t, new LinearLayout.LayoutParams(FULL, WRAP));
        return t;
    }

    /** Slides up, or just shows what changed if it is up already. */
    void show() {
        if (open) return;
        open = true;
        scroll.scrollTo(0, 0);
        setVisibility(VISIBLE);
        setAlpha(0);
        scroll.setTranslationY(look.px(80));
        scroll.animate().translationY(0).setDuration(150).start();
        animate().alpha(1).setDuration(120).withEndAction(null).start();
    }

    void close() {
        open = false;
        animate().alpha(0).setDuration(110).withEndAction(() -> setVisibility(GONE)).start();
    }
}
