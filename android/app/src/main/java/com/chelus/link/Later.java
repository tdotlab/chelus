package com.chelus.link;

/** Runs things in order on the app's main thread, now or later. Tests bring their own clock. */
public interface Later {
    void after(long millis, Runnable what);
}
