package com.chelus;

import android.app.AlarmManager;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.os.PowerManager;
import android.util.Log;

/**
 * Wakes the phone when Chelus has a job due. A sleeping phone stops Chelus's own clock, and Android
 * may have ended it altogether, so Android's alarm clock holds the time and starts it again.
 */
public final class Wake extends BroadcastReceiver {

    private static final String AT = "at", DUE = "com.chelus.DUE";
    /** Long enough to start Chelus. From then on {@link Keep} holds the phone awake. */
    private static final long START_MS = 60_000;
    /** A job that stays due, as when no model is set up, must not wake the phone over and over. */
    static final long AGAIN_MS = 15 * 60_000;

    private static SharedPreferences kept(Context c) { return c.getSharedPreferences("wake", Context.MODE_PRIVATE); }

    /** Sets the alarm for that time, in seconds, or takes it off for 0. */
    static void at(Context c, double seconds) {
        long at = when((long) (seconds * 1000), System.currentTimeMillis(), kept(c).getLong("rang", 0));
        kept(c).edit().putLong(AT, at).apply();
        set(c, at);
    }

    /** The next alarm: when it's due, or in a while if the last one didn't help. */
    static long when(long due, long now, long rang) {
        if (due <= 0) return 0;
        if (due > now) return due;
        return now - rang < AGAIN_MS ? now + AGAIN_MS : now + 1000;
    }

    private static void set(Context c, long at) {
        AlarmManager alarms = c.getSystemService(AlarmManager.class);
        PendingIntent ring = PendingIntent.getBroadcast(c, 0, new Intent(c, Wake.class).setAction(DUE),
                PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
        alarms.cancel(ring);
        if (at <= 0) return;
        try {
            alarms.setExactAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, ring);
        } catch (SecurityException e) {
            // Some phone doesn't let it be exact. A few minutes late is better than not at all.
            Log.w("Chelus", "no exact alarms here", e);
            alarms.setAndAllowWhileIdle(AlarmManager.RTC_WAKEUP, at, ring);
        }
    }

    @Override
    public void onReceive(Context c, Intent i) {
        if (!DUE.equals(i.getAction())) {
            // The phone started again, or the app was updated: Android has forgotten the alarm.
            set(c, kept(c).getLong(AT, 0));
            return;
        }
        kept(c).edit().putLong("rang", System.currentTimeMillis()).apply();
        PowerManager.WakeLock awake = c.getSystemService(PowerManager.class)
                .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "chelus:start");
        awake.acquire(START_MS); // Lets go by itself.
        ((App) c.getApplicationContext()).chelus().check();
    }
}
