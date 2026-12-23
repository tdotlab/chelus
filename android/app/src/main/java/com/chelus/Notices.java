package com.chelus;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;

import com.chelus.link.Chelus;
import com.chelus.link.Conversation;

import java.util.HashSet;
import java.util.Set;

/**
 * What Chelus tells the person while they are doing something else: it needs an OK, it has answered,
 * or a job has something to say. A risky step can be turned down from here, but allowing one takes
 * the app, where the whole command is on screen.
 */
final class Notices implements Chelus.Bell {

    static final String WORK = "work";
    private static final String ASKS = "asks", ANSWERS = "answers", JOBS = "jobs";
    /** Tags, so that numbers from one kind never touch another's. */
    private static final String ASK = "ask", ANSWER = "answer", JOB = "job";
    private static final int WORDS = 400;

    private final Context c;
    private final NotificationManager all;
    /** Answers on show, by conversation. */
    private final Set<Long> answers = new HashSet<>();

    Notices(Context c) {
        this.c = c;
        all = c.getSystemService(NotificationManager.class);
    }

    /** The kinds a person can turn on and off. Android asks for its permission when the first is made. */
    static void kinds(Context c) {
        NotificationManager all = c.getSystemService(NotificationManager.class);
        all.createNotificationChannel(new NotificationChannel(WORK, "While Chelus works", NotificationManager.IMPORTANCE_LOW));
        all.createNotificationChannel(new NotificationChannel(ASKS, "Chelus needs an OK", NotificationManager.IMPORTANCE_HIGH));
        all.createNotificationChannel(new NotificationChannel(ANSWERS, "Answers", NotificationManager.IMPORTANCE_DEFAULT));
        all.createNotificationChannel(new NotificationChannel(JOBS, "Jobs", NotificationManager.IMPORTANCE_DEFAULT));
    }

    boolean allowed() { return all.areNotificationsEnabled(); }

    @Override
    public void asked(Conversation.Ask a) {
        String what = a.command.isEmpty() ? a.detail : a.command;
        if (a.hidden) what = "This command holds characters you can't see. Look at it in the app.";
        PendingIntent no = PendingIntent.getBroadcast(c, a.id.hashCode(), new Intent(c, No.class).setAction(a.id),
                PendingIntent.FLAG_IMMUTABLE);
        Notification.Builder b = start(ASKS, a.title, what, "Chelus needs an OK", open("session", a.session))
                .addAction(new Notification.Action.Builder(null, "Deny", no).build())
                .setCategory(Notification.CATEGORY_REMINDER)
                .setAutoCancel(false)
                .setOnlyAlertOnce(true);
        long left = (long) (a.expires * 1000) - System.currentTimeMillis();
        if (left > 0) b.setTimeoutAfter(left);
        all.notify(ASK + a.id, 0, b.build());
    }

    @Override
    public void settled(String ask) { all.cancel(ASK + ask, 0); }

    @Override
    public void ended(long session, String words, boolean failed) {
        answers.add(session);
        all.notify(ANSWER + session, 0, start(ANSWERS, failed ? "Chelus couldn't finish" : "Chelus answered", words,
                "Chelus answered", open("session", session)).build());
    }

    @Override
    public void job(String job, String name, String words, boolean failed) {
        all.notify(JOB + job, 0, start(JOBS, failed ? name + " didn't work" : name, words, "A job is done",
                open("job", job)).build());
    }

    /** Questions stay until they're settled, and jobs until they're read: neither may be on screen. */
    @Override
    public void back() {
        for (long session : answers) all.cancel(ANSWER + session, 0);
        answers.clear();
    }

    private Notification.Builder start(String kind, String title, String words, String locked, PendingIntent open) {
        kinds(c);
        String text = words.length() > WORDS ? words.substring(0, WORDS) + "\u2026" : words;
        Notification outside = new Notification.Builder(c, kind).setSmallIcon(R.drawable.ic_chat).setContentTitle(locked).build();
        return new Notification.Builder(c, kind)
                .setSmallIcon(R.drawable.ic_chat)
                .setContentTitle(title)
                .setContentText(text)
                .setStyle(new Notification.BigTextStyle().bigText(text))
                .setContentIntent(open)
                .setAutoCancel(true)
                // What Chelus reads and runs is nobody else's business on a locked phone.
                .setVisibility(Notification.VISIBILITY_PRIVATE)
                .setPublicVersion(outside);
    }

    private PendingIntent open(String what, Object id) {
        Intent i = new Intent(c, MainActivity.class).setAction(what + " " + id).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK);
        if (id instanceof Long) i.putExtra(what, (long) id);
        else i.putExtra(what, (String) id);
        return PendingIntent.getActivity(c, 0, i, PendingIntent.FLAG_IMMUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
    }

    /** The Deny button. */
    public static final class No extends BroadcastReceiver {
        @Override
        public void onReceive(Context c, Intent i) {
            c.getSystemService(NotificationManager.class).cancel(ASK + i.getAction(), 0);
            ((App) c.getApplicationContext()).chelus().answer(i.getAction(), "deny");
        }
    }
}
