package com.chelus;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Intent;
import android.os.IBinder;
import android.os.PowerManager;

/**
 * Up while a turn, a job or a sign-in is under way, so that switching to another app doesn't end it
 * and the phone doesn't doze off halfway. {@link App} decides when.
 */
public final class Keep extends Service {

    static final String STOP = "stop";
    private static final String CHANNEL = "work";
    /** No single piece of work should hold the phone awake longer than this. */
    private static final long MOST = 60 * 60 * 1000;

    private PowerManager.WakeLock awake;

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        NotificationManager all = getSystemService(NotificationManager.class);
        all.createNotificationChannel(new NotificationChannel(CHANNEL, "While Chelus works", NotificationManager.IMPORTANCE_LOW));
        Notification n = new Notification.Builder(this, CHANNEL)
                .setSmallIcon(R.drawable.ic_chat)
                .setContentTitle("Chelus is working")
                .setContentIntent(PendingIntent.getActivity(this, 0, new Intent(this, MainActivity.class),
                        PendingIntent.FLAG_IMMUTABLE))
                .setOngoing(true)
                .build();
        // Every start must be answered with this, even the one that only says to stop.
        startForeground(1, n);
        if (intent == null || STOP.equals(intent.getAction())) {
            stopForeground(true);
            stopSelf();
        } else {
            if (awake == null) {
                awake = getSystemService(PowerManager.class).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "chelus:work");
                awake.setReferenceCounted(false);
            }
            awake.acquire(MOST);
        }
        return START_NOT_STICKY;
    }

    @Override
    public void onDestroy() {
        if (awake != null && awake.isHeld()) awake.release();
        super.onDestroy();
    }

    @Override
    public IBinder onBind(Intent intent) { return null; }
}
