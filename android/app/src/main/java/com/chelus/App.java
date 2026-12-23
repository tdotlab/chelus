package com.chelus;

import android.app.Application;
import android.content.BroadcastReceiver;
import android.content.Context;
import android.content.Intent;
import android.content.IntentFilter;
import android.net.ConnectivityManager;
import android.net.Network;
import android.os.BatteryManager;
import android.os.Handler;
import android.os.Looper;
import android.system.ErrnoException;
import android.system.Os;
import android.system.OsConstants;
import android.text.format.DateFormat;
import android.util.Log;

import com.chelus.link.Chelus;
import com.chelus.link.Later;
import com.chelus.link.ProcessLink;
import com.chelus.term.Base;
import com.chelus.term.Shell;

import java.io.File;
import java.io.IOException;
import java.util.Date;

/**
 * Holds the one connection to Chelus, so it outlives any screen. Chelus is the program in the APK,
 * run as a child of this process once the Linux tools are unpacked.
 */
public final class App extends Application {

    private static final String TAG = "Chelus";
    /** Work often pauses for a moment between one thing and the next. */
    private static final long LINGER = 2000;

    private final Handler main = new Handler(Looper.getMainLooper());
    private Chelus chelus;
    private Shell shell;
    private Base base;
    /** What the tools were like when Chelus last started, or null before it has. */
    private Base.State startedWith;
    private boolean keeping;
    private Notices notices;

    @Override
    public void onCreate() {
        super.onCreate();
        base = new Base(this);
        base.prepare();
        Later later = (millis, what) -> main.postDelayed(what, millis);
        ProcessLink link = new ProcessLink(this::program, line -> Log.i(TAG, line));
        chelus = new Chelus(link, later, at -> DateFormat.getTimeFormat(this).format(new Date((long) (at * 1000))),
                base.home.getPath());
        shell = new Shell(base, chelus);
        chelus.onActivity(this::keep);
        notices = new Notices(this);
        chelus.bell(notices);
        chelus.alarm(at -> Wake.at(this, at));
        base.watch(this::begin);
        begin();
        watchBattery();
        watchNetwork();
    }

    public Base base() { return base; }

    public Shell shell() { return shell; }

    public Chelus chelus() { return chelus; }

    Notices notices() { return notices; }

    /** Starts Chelus when the tools are there, and again if they only arrive on a second try. */
    private void begin() {
        Base.State now = base.state();
        if (now == Base.State.UNPACKING) return;
        if (now == Base.State.READY) putOnPath();
        if (startedWith == null) {
            startedWith = now;
            chelus.start();
        } else if (now == Base.State.READY && startedWith != now) {
            startedWith = now;
            chelus.restart(true);
        }
    }

    /** Android only runs programs from the app that are named like libraries. */
    private File binary() { return new File(getApplicationInfo().nativeLibraryDir, "libchelus.so"); }

    private ProcessBuilder program() throws IOException {
        File bin = binary();
        if (!bin.canExecute()) throw new IOException("this build has no Chelus program for this phone");
        if (!base.home.isDirectory() && !base.home.mkdirs()) throw new IOException("no home folder");
        ProcessBuilder p = new ProcessBuilder(bin.getPath(), "app").directory(base.home);
        // The same surroundings as the terminal's shell, so both see the same programs and files.
        p.environment().clear();
        for (String e : base.env()) p.environment().put(e.substring(0, e.indexOf('=')), e.substring(e.indexOf('=') + 1));
        return p;
    }

    /** So that typing `chelus` in the terminal works. The app's folder moves with every update. */
    private void putOnPath() {
        File at = new File(base.prefix, "bin/chelus");
        String to = binary().getPath();
        try {
            try {
                if (!OsConstants.S_ISLNK(Os.lstat(at.getPath()).st_mode)) return; // Not ours to replace.
                if (Os.readlink(at.getPath()).equals(to)) return;
                Os.remove(at.getPath());
            } catch (ErrnoException e) {
                if (e.errno != OsConstants.ENOENT) throw e;
            }
            Os.symlink(to, at.getPath());
        } catch (ErrnoException e) {
            Log.w(TAG, "can't put chelus on the terminal's path", e);
        }
    }

    // ---- Staying awake

    private final Runnable release = () -> {
        if (!chelus.holding()) keep(false);
    };

    private void keep() {
        main.removeCallbacks(release);
        if (chelus.holding()) keep(true);
        else if (keeping) main.postDelayed(release, LINGER);
    }

    private void keep(boolean now) {
        if (now == keeping) return;
        Intent i = new Intent(this, Keep.class);
        if (!now) i.setAction(Keep.STOP);
        try {
            if (now) startForegroundService(i);
            else startService(i);
            keeping = now;
        } catch (RuntimeException e) {
            // Android may refuse from the background. The work goes on for as long as it lets us.
            Log.w(TAG, "can't change the foreground service", e);
        }
    }

    // ---- Network

    /** A new network makes connections over the last one useless, and ends any wait for one. */
    private void watchNetwork() {
        try {
            getSystemService(ConnectivityManager.class).registerDefaultNetworkCallback(new ConnectivityManager.NetworkCallback() {
                @Override public void onAvailable(Network n) { main.post(chelus::wake); }
            });
        } catch (RuntimeException e) {
            // Some phones limit these. Coming back to the app does the same job.
            Log.w(TAG, "can't watch the network", e);
        }
    }

    // ---- Battery

    private void watchBattery() {
        registerReceiver(new BroadcastReceiver() {
            private int percent = -1;
            private boolean charging;

            @Override
            public void onReceive(Context c, Intent i) {
                int level = i.getIntExtra(BatteryManager.EXTRA_LEVEL, -1), scale = i.getIntExtra(BatteryManager.EXTRA_SCALE, 0);
                if (level < 0 || scale <= 0) return;
                int now = level * 100 / scale;
                boolean plugged = i.getIntExtra(BatteryManager.EXTRA_PLUGGED, 0) != 0;
                if (now == percent && plugged == charging) return;
                percent = now;
                charging = plugged;
                chelus.battery(now, plugged, i.getIntExtra(BatteryManager.EXTRA_TEMPERATURE, 0) / 10d);
            }
        }, new IntentFilter(Intent.ACTION_BATTERY_CHANGED));
    }
}
