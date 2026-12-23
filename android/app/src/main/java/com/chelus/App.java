package com.chelus;

import android.app.Application;
import android.os.Handler;
import android.os.Looper;
import android.text.format.DateFormat;
import android.util.Log;

import com.chelus.link.Chelus;
import com.chelus.link.Later;
import com.chelus.link.Link;
import com.chelus.link.ProcessLink;
import com.chelus.link.StandIn;
import com.chelus.term.Base;
import com.chelus.term.Shell;

import java.io.File;
import java.util.Date;

/** Holds the one connection to Chelus, so it outlives any screen. */
public final class App extends Application {

    private Chelus chelus;
    private Shell shell;
    private Base base;
    private boolean away = true;

    @Override
    public void onCreate() {
        super.onCreate();
        base = new Base(this);
        base.prepare();
        Handler main = new Handler(Looper.getMainLooper());
        Later later = (millis, what) -> main.postDelayed(what, millis);
        chelus = new Chelus(link(later), later, at -> DateFormat.getTimeFormat(this).format(new Date((long) (at * 1000))),
                base.home.getPath());
        shell = new Shell(base, chelus);
        chelus.onWork(this::keep);
        base.watch(this::begin);
        begin();
    }

    /**
     * Android unpacks the program beside the app's libraries, the one place every version lets an
     * app run programs from. Without it, or with a file called "stand-in" in the app's folder (the
     * emulator tests put one there), the stand-in plays its part.
     */
    private Link link(Later later) {
        File program = new File(getApplicationInfo().nativeLibraryDir, "libchelus.so");
        if (!program.canExecute() || new File(base.files.getParentFile(), "stand-in").exists())
            return new StandIn(later, () -> System.currentTimeMillis() / 1000);
        return new ProcessLink(() -> {
            base.home.mkdirs();
            ProcessBuilder p = new ProcessBuilder(program.getPath(), "app").directory(base.home);
            p.environment().clear();
            // The same as the terminal's shell gets, so both halves see the same programs and files.
            for (String e : base.env()) p.environment().put(e.substring(0, e.indexOf('=')), e.substring(e.indexOf('=') + 1));
            return p;
        }, line -> Log.i("Chelus", line));
    }

    /** Chelus needs the tools, so it waits until they are unpacked. */
    private void begin() {
        if (chelus.started()) return;
        if (chelus.standIn || base.state() == Base.State.READY || base.state() == Base.State.NONE) chelus.start();
    }

    /** Whether any screen is up. */
    void away(boolean now) {
        away = now;
        if (!now) chelus.wake();
        keep();
    }

    void keep() { Keeper.check(this, chelus, away); }

    public Base base() { return base; }

    public Shell shell() { return shell; }

    public Chelus chelus() { return chelus; }
}
