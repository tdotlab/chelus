package com.chelus.ui;

import android.animation.ValueAnimator;
import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.Path;
import android.os.SystemClock;
import android.view.View;

/**
 * The logo as the status light. Its doorway is shut when Chelus is asleep, open when it is awake,
 * strung like a lyre while it works, and has the tortoise's head out when it needs an answer.
 * Drawn in the logo's own 64 units.
 */
public final class Mark extends View {

    public static final int ASLEEP = 0, AWAKE = 1, WORKING = 2, ASKING = 3;

    private static final float[] STRINGS = {23, 29, 35, 41};
    private static final int[] HUM = {160, 210, 130, 160};

    private final Paint shell = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint hole = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Paint string = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Path door = new Path();
    private int state = AWAKE;

    public Mark(Context c, int color, int behind) {
        super(c);
        shell.setColor(color);
        hole.setColor(behind);
        string.setColor(color);
        string.setStyle(Paint.Style.STROKE);
        string.setStrokeWidth(1.7f);
        string.setStrokeCap(Paint.Cap.BUTT);
        setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        shape();
    }

    public void state(int s) {
        if (s == state) return;
        state = s;
        shape();
        invalidate();
    }

    private void shape() {
        door.reset();
        switch (state) {
            case ASLEEP: door.addRect(27, 51.5f, 37, 55, Path.Direction.CW); break;
            case AWAKE: arch(27, 37, 35, 2.7f); break;
            case WORKING: arch(16, 48, 15, 16); break;
            default: arch(17, 47, 20, 9);
        }
    }

    private void arch(float left, float right, float top, float r) {
        door.addRoundRect(left, top, right, 55, new float[]{r, r, r, r, 0, 0, 0, 0}, Path.Direction.CW);
    }

    @Override
    protected void onDraw(Canvas g) {
        float s = Math.min(getWidth(), getHeight()) / 64f;
        g.scale(s, s);
        long t = SystemClock.uptimeMillis();
        boolean moves = (state == WORKING || state == ASKING) && ValueAnimator.areAnimatorsEnabled();
        g.drawRoundRect(5, 5, 59, 55, 10.5f, 10.5f, shell);
        g.drawPath(door, hole);
        if (state == WORKING) {
            for (int i = 0; i < 4; i++) {
                float x = STRINGS[i] + (moves ? swing(t, HUM[i]) * .9f : 0);
                g.drawLine(x, i == 0 || i == 3 ? 21 : 17, x, 55, string);
            }
        } else if (state == ASKING) {
            head(g, moves ? t : 0, shell, hole);
        }
        if (moves) postInvalidateDelayed(state == WORKING ? 16 : 33);
    }

    private static void head(Canvas g, long t, Paint skin, Paint eye) {
        float bob = t == 0 ? 0 : (1 - (float) Math.cos(t % 3600 / 3600f * 2 * Math.PI)) / 2 * 1.6f;
        g.drawRoundRect(21.5f, 27 + bob, 42.5f, 62 + bob, 10.5f, 10.5f, skin);
        float h = 6.8f * blink(t), y = 47.4f + bob;
        g.drawRoundRect(26.7f, y - h / 2, 30.3f, y + h / 2, 1.8f, 1.8f, eye);
        g.drawRoundRect(33.7f, y - h / 2, 37.3f, y + h / 2, 1.8f, 1.8f, eye);
    }

    /** From -1 to 1 and back, in twice the given time. */
    private static float swing(long t, int half) {
        float p = t % (2 * half) / (float) half;
        return p < 1 ? 2 * p - 1 : 3 - 2 * p;
    }

    /** How open the eyes are. They shut for a moment every 4.8 seconds. */
    static float blink(long t) {
        float p = t % 4800 / 4800f;
        if (t == 0 || p < .92f) return 1;
        return .12f + .88f * Math.abs(p - .96f) / .04f;
    }

    /** The tortoise looking over the edge of the panel that asks for an OK. */
    public static final class Peek extends View {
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
    }
}
