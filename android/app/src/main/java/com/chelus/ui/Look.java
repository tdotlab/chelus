package com.chelus.ui;

import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.Color;
import android.graphics.Typeface;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.InsetDrawable;
import android.graphics.drawable.RippleDrawable;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.widget.ImageView;
import android.widget.TextView;

/** The app's colors, type and small parts. One look for chat, terminal and everything else. */
public final class Look {

    private static final String PREFS = "look";
    private static Typeface caslon;

    public static final Typeface SANS = Typeface.create("sans-serif", Typeface.NORMAL);
    public static final Typeface MEDIUM = Typeface.create("sans-serif-medium", Typeface.NORMAL);
    public static final Typeface MONO = Typeface.MONOSPACE;

    public final boolean dark;
    public final int bg, card, soft, rule, ink, mute, title, bad;
    /** A wash of maroon for what is picked, and the maroon line around the avatar. */
    public final int tint, ring;
    /** Maroon, the text on it, and the text on a button that sits on it. */
    public final int fill = 0xFF560D17, on = 0xFFF5F5F5;

    private final Context c;
    private final float dp;

    public Look(Context c) {
        this.c = c;
        dp = c.getResources().getDisplayMetrics().density;
        dark = isDark(c);
        bg = dark ? 0xFF0F0F0F : 0xFFF4F4F4;
        card = dark ? 0xFF181818 : 0xFFFFFFFF;
        soft = dark ? 0xFF242424 : 0xFFE6E6E6;
        rule = dark ? 0xFF2C2C2C : 0xFFD0D0D0;
        ink = dark ? 0xFFECECEC : 0xFF1C1C1C;
        mute = dark ? 0xFF9A9A9A : 0xFF5E5E5E;
        title = dark ? 0xFFECECEC : fill;
        bad = dark ? 0xFFE5B454 : fill;
        tint = dark ? 0xFF2C1418 : 0xFFF0DEE0;
        ring = dark ? 0xFF8E1F2F : fill;
    }

    public static boolean isDark(Context c) {
        return c.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getBoolean("dark", true);
    }

    public static void setDark(Context c, boolean dark) {
        c.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putBoolean("dark", dark).commit();
    }

    public int px(float d) { return Math.round(d * dp); }

    /** Libre Caslon Display, for titles only. */
    public Typeface caslon() {
        if (caslon == null) caslon = Typeface.createFromAsset(c.getAssets(), "caslon.ttf");
        return caslon;
    }

    public TextView text(CharSequence s, float sp, int color) {
        TextView t = new TextView(c);
        t.setText(s);
        t.setTextSize(TypedValue.COMPLEX_UNIT_SP, sp);
        t.setTextColor(color);
        t.setTypeface(SANS);
        t.setIncludeFontPadding(false);
        return t;
    }

    /** Text that runs over several lines gets the design's looser leading. */
    public TextView prose(CharSequence s, float sp, int color) {
        TextView t = text(s, sp, color);
        t.setLineSpacing(0, 1.2f);
        return t;
    }

    public TextView title(CharSequence s, float sp, int color) {
        TextView t = text(s, sp, color);
        t.setTypeface(caslon());
        if (android.os.Build.VERSION.SDK_INT >= 28) t.setAccessibilityHeading(true);
        return t;
    }

    public TextView mono(CharSequence s, float sp, int color) {
        TextView t = prose(s, sp, color);
        t.setTypeface(MONO);
        return t;
    }

    public GradientDrawable box(int fill, int stroke, float radius) {
        GradientDrawable g = new GradientDrawable();
        g.setColor(fill);
        g.setCornerRadius(px(radius));
        if (stroke != 0) g.setStroke(Math.max(1, px(1)), stroke);
        return g;
    }

    /** Adds a press ripple that stays inside the shape. */
    public Drawable press(Drawable shape, int fillUnder) {
        boolean onDark = Color.luminance(fillUnder) < .4f;
        GradientDrawable mask = shape instanceof GradientDrawable
                ? (GradientDrawable) shape.getConstantState().newDrawable().mutate() : box(Color.WHITE, 0, 0);
        mask.setColor(Color.WHITE);
        return new RippleDrawable(ColorStateList.valueOf(onDark ? 0x33FFFFFF : 0x22000000), shape, mask);
    }

    /** 36 tall to look at, 44 to touch: the drawn shape is inset by 4 above and below. */
    public TextView button(CharSequence s, int fill, int stroke, int color) {
        TextView t = text(s, 14, color);
        t.setTypeface(MEDIUM);
        t.setGravity(Gravity.CENTER);
        t.setMinHeight(px(44));
        Drawable d = press(box(fill, stroke, 9), fill == 0 ? bg : fill);
        t.setBackground(new InsetDrawable(d, 0, px(4), 0, px(4)));
        t.setPadding(px(14), px(10), px(14), px(10)); // with large text a button can take two lines
        t.setClickable(true);
        t.setFocusable(true);
        role(t, "android.widget.Button");
        return t;
    }

    public TextView plainButton(CharSequence s) { return button(s, 0, rule, ink); }

    public TextView mainButton(CharSequence s) { return button(s, fill, 0, on); }

    /** A 20 icon in the middle of a 44 touch area. */
    public ImageView icon(int res, CharSequence says, int color) {
        ImageView v = new ImageView(c);
        v.setImageResource(res);
        v.setImageTintList(ColorStateList.valueOf(color));
        v.setScaleType(ImageView.ScaleType.CENTER);
        v.setContentDescription(says);
        v.setMinimumWidth(px(44));
        v.setMinimumHeight(px(44));
        v.setBackground(new RippleDrawable(ColorStateList.valueOf(dark ? 0x33FFFFFF : 0x22000000), null,
                new InsetDrawable(box(Color.WHITE, 0, 18), px(4))));
        v.setClickable(true);
        v.setFocusable(true);
        role(v, "android.widget.Button");
        return v;
    }

    /** Tells screen readers that this is one of several options, and whether it is the one. */
    public static void radio(View v, boolean on) {
        v.setAccessibilityDelegate(new View.AccessibilityDelegate() {
            @Override
            public void onInitializeAccessibilityNodeInfo(View host, android.view.accessibility.AccessibilityNodeInfo n) {
                super.onInitializeAccessibilityNodeInfo(host, n);
                n.setClassName("android.widget.RadioButton");
                n.setCheckable(true);
                n.setChecked(on);
            }
        });
    }

    /** Tells screen readers what a plain view acts as. */
    public static void role(View v, String className) {
        v.setAccessibilityDelegate(new View.AccessibilityDelegate() {
            @Override
            public void onInitializeAccessibilityNodeInfo(View host, android.view.accessibility.AccessibilityNodeInfo n) {
                super.onInitializeAccessibilityNodeInfo(host, n);
                n.setClassName(className);
            }
        });
    }
}
