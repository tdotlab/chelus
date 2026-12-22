package com.chelus.ui;

import java.util.Set;

/**
 * Decides what the avatar is doing from what Chelus is doing. No Android in here, so it is tested on
 * a plain JVM.
 *
 * <p>A new state is one line in {@link Mood}: its name, which is also its video's file name, and
 * what to show while that video is missing. Then say when it happens, in {@link #wanted} or with
 * {@link #play}.
 */
public final class AvatarState {

    public enum Mood {
        IDLE("idle", null),
        WORKING("working", IDLE),
        CONNECTING("connecting", IDLE),
        MAKING_SOMETHING("making_something", WORKING),
        /** Chelus has no subagents, so nothing leads here yet. */
        WAITING_FOR_SUBAGENTS("waiting_for_subagents", WORKING),
        /** Plays once and goes back. Chelus has no levels, so nothing calls for it yet. */
        MILESTONE_LEVEL_UP("milestone_level_up", IDLE);

        public final String file;
        private final Mood otherwise;

        Mood(String name, Mood otherwise) {
            this.file = name;
            this.otherwise = otherwise;
        }
    }

    /** A state stays at least this long, so a tool that takes a moment doesn't make it flicker. */
    static final long LEAST_MS = 700;

    private boolean reaching, subagents, making, working;
    private Mood once;
    private Mood shown = Mood.IDLE;
    private long since = -LEAST_MS;

    /**
     * What Chelus is doing now.
     *
     * @param reaching   no answer from Chelus yet, or it can't reach the model and will try again
     * @param subagents  waiting for helpers to finish
     * @param making     writing something: a file, a note, a skill
     * @param working    a turn or a job is under way
     */
    public void facts(boolean reaching, boolean subagents, boolean making, boolean working) {
        this.reaching = reaching;
        this.subagents = subagents;
        this.making = making;
        this.working = working;
    }

    /** Shows a state one time, over whatever else is going on except a lost connection. */
    public void play(Mood m) { once = m; }

    /** The one-time state has been shown. */
    public void played(Mood m) { if (once == m) once = null; }

    public boolean once(Mood m) { return once == m; }

    /** What the facts call for. */
    Mood wanted() {
        if (reaching) return Mood.CONNECTING;
        if (once != null) return once;
        if (subagents) return Mood.WAITING_FOR_SUBAGENTS;
        if (making) return Mood.MAKING_SOMETHING;
        return working ? Mood.WORKING : Mood.IDLE;
    }

    /** What to show at this time, in milliseconds on any clock that only goes forward. */
    public Mood at(long now) {
        Mood want = wanted();
        if (want != shown && (want == Mood.CONNECTING || now - since >= LEAST_MS)) {
            shown = want;
            since = now;
        }
        return shown;
    }

    /** How long until {@link #at} would answer differently by itself, or 0 if it wouldn't. */
    public long holds(long now) { return wanted() == shown ? 0 : Math.max(1, since + LEAST_MS - now); }

    /** The video to use for a state, given which exist, or null when none does. */
    public static Mood clip(Mood m, Set<String> have) {
        while (m != null && !have.contains(m.file)) m = m.otherwise;
        return m;
    }
}
