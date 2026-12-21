package com.chelus.link;

/**
 * The pipe between the screens and Chelus: JSON objects, one per line, both ways. Everything the
 * app knows about Chelus comes through here, so whoever is on the other end (the stand-in today,
 * the real program later) can be swapped without touching a screen. The messages themselves are
 * described in android/LINK.md.
 */
public interface Link {

    interface Ear {
        /** One JSON object, without the newline. May arrive on any thread. */
        void line(String json);

        /** The other end is gone and nothing more will arrive. May arrive on any thread. */
        void closed(String why);
    }

    void start(Ear ear);

    /** Sends one JSON object. Never blocks for long; losing the other end shows up as closed(). */
    void write(String json);

    void stop();
}
