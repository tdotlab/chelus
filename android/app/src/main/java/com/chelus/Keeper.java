package com.chelus;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Context;
import android.content.Intent;
import android.os.IBinder;
import android.os.PowerManager;

import com.chelus.link.Chelus;

/**
 * Lets Chelus finish what it is doing after the person leaves the app or turns the screen off.
 * Android would otherwise freeze it within a minute. It runs only while there is work, and shows
 * the notice Android asks for in return.
 */
public final class Keeper extends Service {

    private static final String CHANNEL = "working";
    private static final int ID = 1;
    /** Nothing Chelus does takes longer, and a lock must not outlive a mistake. */
    private static final long LONGEST_MS = 30 * 60_000;

    private static Keeper up;
    private static boolean coming;

    private PowerManager.WakeLock awake;
    private String says;

    /** Starts, changes or ends it. Call whenever what Chelus does or where the app is has changed. */
    static void check(Context c, Chelus chelus, boolean away) {
        boolean wanted = away && (chelus.working() || chelus.anyAsking());
        if (up != null) {
            if (wanted) up.show();
            else up.end();
        } else if (wanted && !coming) {
            coming = true;
            c.startForegroundService(new Intent(c, Keeper.class));
        }
    }

    @Override
    public void onCreate() {
        super.onCreate();
        NotificationChannel ch = new NotificationChannel(CHANNEL, "Working in the background", NotificationManager.IMPORTANCE_LOW);
        ch.setShowBadge(false);
        getSystemService(NotificationManager.class).createNotificationChannel(ch);
    }

    @Override
    public int onStartCommand(Intent i, int flags, int id) {
        coming = false;
        up = this;
        says = null;
        // Android wants the notice even if the work ended while this was starting.
        show();
        if (awake == null) awake = getSystemService(PowerManager.class).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "chelus:working");
        awake.acquire(LONGEST_MS);
        ((App) getApplication()).keep();
        return START_NOT_STICKY;
    }

    private void show() {
        String now = ((App) getApplication()).chelus().anyAsking() ? "Chelus needs an OK" : "Chelus is working";
        if (now.equals(says)) return;
        boolean first = says == null;
        says = now;
        PendingIntent open = PendingIntent.getActivity(this, 0, new Intent(this, MainActivity.class), PendingIntent.FLAG_IMMUTABLE);
        Notification n = new Notification.Builder(this, CHANNEL).setSmallIcon(R.drawable.ic_chat).setColor(0xFF560D17)
                .setContentTitle(now).setContentIntent(open).setOngoing(true).build();
        if (first) startForeground(ID, n);
        else getSystemService(NotificationManager.class).notify(ID, n);
    }

    private void end() {
        up = null;
        stopForeground(STOP_FOREGROUND_REMOVE);
        stopSelf();
    }

    @Override
    public void onDestroy() {
        if (up == this) up = null;
        if (awake != null && awake.isHeld()) awake.release();
        super.onDestroy();
    }

    @Override public IBinder onBind(Intent i) { return null; }
}
