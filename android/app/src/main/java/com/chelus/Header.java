package com.chelus;

import android.content.Context;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.TextView;

import com.chelus.ui.Avatar;
import com.chelus.ui.Look;

/**
 * The top of the screen: the avatar in the middle with Chelus's name and state under it, the menu on
 * one side and the terminal on the other. Where height is short (keyboard up, phone sideways, or the
 * terminal, which wants its rows) it folds into one line.
 */
final class Header extends LinearLayout {

    private static final int WRAP = ViewGroup.LayoutParams.WRAP_CONTENT;
    /** Less room than this, in dp, and the header folds. */
    private static final int TIGHT = 600;

    final ImageView menu, swap;
    final Avatar avatar;

    private final Look look;
    private final LinearLayout me, words;
    private final TextView name, status;
    private boolean fold;
    private Boolean small;

    Header(Context c, Look look, Runnable open) {
        super(c);
        this.look = look;
        menu = look.icon(R.drawable.ic_menu, "Menu", look.ink);
        addView(menu, new LayoutParams(look.px(44), look.px(44)));

        me = new LinearLayout(c);
        me.setBackground(look.press(look.box(0, 0, 16), look.bg));
        me.setContentDescription("Open Chelus");
        me.setOnClickListener(v -> open.run());
        Look.role(me, "android.widget.Button");
        avatar = new Avatar(c, look.ring);
        me.addView(avatar);
        words = new LinearLayout(c);
        words.setOrientation(VERTICAL);
        name = look.title("Chelus", 20, look.title);
        words.addView(name, new LayoutParams(WRAP, WRAP));
        status = look.text("", 12, look.mute);
        // Large text on a narrow phone needs the second line.
        status.setMaxLines(2);
        status.setEllipsize(android.text.TextUtils.TruncateAt.END);
        // Not the default full width: a text view that wide doesn't ask for more room when it changes.
        words.addView(status, new LayoutParams(WRAP, WRAP));
        me.addView(words, new LayoutParams(WRAP, WRAP));
        addView(me, new LayoutParams(0, WRAP, 1));

        swap = look.icon(R.drawable.ic_terminal, "Terminal", look.ink);
        addView(swap, new LayoutParams(look.px(44), look.px(44)));
        arrange(false);
    }

    void status(String now) { status.setText(now); }

    /** Folds into one line whatever the room. */
    void fold(boolean now) {
        if (fold == now) return;
        fold = now;
        requestLayout();
    }

    @Override
    protected void onMeasure(int w, int h) {
        boolean tight = fold || (MeasureSpec.getMode(h) != MeasureSpec.UNSPECIFIED && MeasureSpec.getSize(h) < look.px(TIGHT));
        arrange(tight);
        super.onMeasure(w, h);
    }

    private void arrange(boolean tight) {
        if (small != null && small == tight) return;
        small = tight;
        // Room under the tall one, so the chat doesn't scroll up flush against the status line.
        setPadding(look.px(4), look.px(tight ? 2 : 4), look.px(4), look.px(tight ? 4 : 10));
        status.setGravity(tight ? Gravity.START : Gravity.CENTER_HORIZONTAL);
        me.setOrientation(tight ? HORIZONTAL : VERTICAL);
        me.setGravity(tight ? Gravity.CENTER_VERTICAL | Gravity.START : Gravity.CENTER_HORIZONTAL);
        me.setPadding(look.px(6), look.px(2), look.px(6), look.px(2));
        me.setMinimumHeight(look.px(44));
        int face = look.px(tight ? 40 : 80);
        LayoutParams a = new LayoutParams(face, face);
        a.gravity = tight ? Gravity.CENTER_VERTICAL : Gravity.CENTER_HORIZONTAL;
        avatar.setLayoutParams(a);
        words.setGravity(tight ? Gravity.START : Gravity.CENTER_HORIZONTAL);
        words.setPadding(tight ? look.px(10) : 0, tight ? 0 : look.px(4), 0, 0);
        name.setTextSize(tight ? 18 : 20);
    }
}
