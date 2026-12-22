package com.chelus.ui;

import android.animation.ValueAnimator;
import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.os.SystemClock;
import android.view.View;

/** The tortoise looking over the edge of the panel that asks for an OK. */
public final class Peek extends View {

    private final Paint skin = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint eye = new Paint(Paint.ANTI_ALIAS_FLAG);

    public Peek(Context c, int color, int eyes) {
        super(c);
        skin.setColor(color);
        eye.setColor(eyes);
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
    }

    @Override
    protected void onDraw(Canvas g) {
        float s = getWidth() / 58f;
        g.scale(s, s);
        long t = ValueAnimator.areAnimatorsEnabled() ? SystemClock.uptimeMillis() : 0;
        float bob = t == 0 ? 0 : (1 - (float) Math.cos(t % 3600 / 3600f * 2 * Math.PI)) / 2 * 1.6f;
        g.drawRoundRect(8, 4 + bob, 50, 90, 21, 21, skin);
        float h = 11 * blink(t), y = 22.5f + bob;
        g.drawRoundRect(19, y - h / 2, 25, y + h / 2, 3, 3, eye);
        g.drawRoundRect(33, y - h / 2, 39, y + h / 2, 3, 3, eye);
        if (t != 0) postInvalidateDelayed(33);
    }

    /** How open the eyes are. They shut for a moment every 4.8 seconds. */
    private static float blink(long t) {
        float p = t % 4800 / 4800f;
        if (t == 0 || p < .92f) return 1;
        return .12f + .88f * Math.abs(p - .96f) / .04f;
    }
}
