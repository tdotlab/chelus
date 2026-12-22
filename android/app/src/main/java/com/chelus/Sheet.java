package com.chelus;

import android.content.Context;
import android.graphics.drawable.GradientDrawable;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.chelus.ui.Look;

/** The app's one kind of menu: a few choices that slide up from the bottom. */
final class Sheet extends FrameLayout {

    private static final int WRAP = ViewGroup.LayoutParams.WRAP_CONTENT, FULL = ViewGroup.LayoutParams.MATCH_PARENT;

    private final Look look;
    private final LinearLayout box;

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
        box.setClickable(true);
        GradientDrawable g = look.box(look.card, 0, 0);
        float r = look.px(16);
        g.setCornerRadii(new float[]{r, r, r, r, 0, 0, 0, 0});
        box.setBackground(g);
        box.setPadding(look.px(8), look.px(8), look.px(8), look.px(10));
        addView(box, new LayoutParams(FULL, WRAP, Gravity.BOTTOM));
    }

    boolean isOpen() { return getVisibility() == VISIBLE; }

    /** Names and what they do, in turn. */
    void open(Object... choices) {
        box.removeAllViews();
        for (int i = 0; i + 1 < choices.length; i += 2) {
            Runnable act = (Runnable) choices[i + 1];
            TextView t = look.text((String) choices[i], 15, look.ink);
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
        }
        setVisibility(VISIBLE);
        setAlpha(0);
        box.setTranslationY(look.px(80));
        box.animate().translationY(0).setDuration(150).start();
        animate().alpha(1).setDuration(120).withEndAction(null).start();
    }

    void close() { animate().alpha(0).setDuration(110).withEndAction(() -> setVisibility(GONE)).start(); }
}
