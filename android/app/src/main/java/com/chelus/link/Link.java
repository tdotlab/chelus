package com.chelus.link;

/**
 * The pipe between the screens and Chelus: JSON objects, one per line, both ways, as written down in
 * docs/APP_PROTOCOL.md. Everything the app knows about Chelus comes through here, so whoever is on
 * the other end (the real program, or the stand-in that tests use) can be swapped without touching
 * a screen.
 */
public interface Link {

    interface Ear {
        /** One JSON object, without the newline. May arrive on any thread. */
        void line(String json);

        /** The other end is gone and nothing more will arrive. May arrive on any thread. */
        void closed(String why);
    }

    /** Can be called again after closed(), or to start over. */
    void start(Ear ear);

    /** Sends one JSON object. Never blocks for long; losing the other end shows up as closed(). */
    void write(String json);

    void stop();

    /** True if nothing real is on the other end. The screens say so wherever it could mislead. */
    boolean pretends();
}
