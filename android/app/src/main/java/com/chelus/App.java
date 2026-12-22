package com.chelus;

import android.app.Application;
import android.os.Handler;
import android.os.Looper;
import android.text.format.DateFormat;

import com.chelus.link.Chelus;
import com.chelus.link.Later;
import com.chelus.link.StandIn;
import com.chelus.term.Base;
import com.chelus.term.Shell;

import java.util.Date;

/** Holds the one connection to Chelus, so it outlives any screen. */
public final class App extends Application {

    private Chelus chelus;
    private Shell shell;
    private Base base;

    @Override
    public void onCreate() {
        super.onCreate();
        base = new Base(this);
        base.prepare();
        Handler main = new Handler(Looper.getMainLooper());
        Later later = (millis, what) -> main.postDelayed(what, millis);
        chelus = new Chelus(new StandIn(later, () -> System.currentTimeMillis() / 1000), later,
                at -> DateFormat.getTimeFormat(this).format(new Date((long) (at * 1000))),
                base.home.getPath());
        shell = new Shell(base, chelus);
        chelus.start();
    }

    public Base base() { return base; }

    public Shell shell() { return shell; }

    public Chelus chelus() { return chelus; }
}
