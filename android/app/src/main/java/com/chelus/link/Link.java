package com.chelus.link;

/**
 * The pipe between the screens and Chelus: JSON objects, one per line, both ways, as written down in
 * docs/APP_PROTOCOL.md. Everything the app knows about Chelus comes through here. In the app the
 * other end is the real program ({@link ProcessLink}); tests can put something else there.
 */
public interface Link {

    interface Ear {
        /** One JSON object, without the newline. May arrive on any thread. */
        void line(String json);

        /** The other end is gone and nothing more will arrive. May arrive on any thread. */
        void closed(String why);
    }

    /** Starts, or starts over after the other end was lost. */
    void start(Ear ear);

    /** Sends one JSON object. Never blocks for long; losing the other end shows up as closed(). */
    void write(String json);

    void stop();
}
