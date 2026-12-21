package com.chelus;

import android.app.Application;
import android.os.Handler;
import android.os.Looper;

import com.chelus.link.Chelus;
import com.chelus.link.Later;
import com.chelus.link.StandIn;

/** Holds the one connection to Chelus, so it outlives any screen. */
public final class App extends Application {

    private Chelus chelus;

    @Override
    public void onCreate() {
        super.onCreate();
        Handler main = new Handler(Looper.getMainLooper());
        Later later = (millis, what) -> main.postDelayed(what, millis);
        chelus = new Chelus(new StandIn(later, () -> System.currentTimeMillis() / 1000), later);
        chelus.start();
    }

    public Chelus chelus() { return chelus; }
}
