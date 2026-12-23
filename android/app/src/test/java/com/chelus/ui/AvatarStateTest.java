package com.chelus.ui;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import com.chelus.ui.AvatarState.Mood;

import org.junit.Test;

import java.io.File;
import java.util.Arrays;
import java.util.Collections;
import java.util.HashSet;
import java.util.Set;

public class AvatarStateTest {

    /** A misspelled file would silently play its fallback, so the names are checked here. */
    @Test
    public void everyVideoInTheAppIsNamedForAState() {
        Set<String> names = new HashSet<>(), have = new HashSet<>();
        for (Mood m : Mood.values()) names.add(m.file);
        String[] files = new File("src/main/assets/avatar").list();
        assertNotNull(files);
        for (String f : files) {
            assertTrue(f, f.endsWith(".mp4"));
            have.add(f.substring(0, f.length() - 4));
        }
        assertTrue(have.toString(), names.containsAll(have));
        for (Mood m : Mood.values()) {
            assertEquals(m == Mood.WAITING_FOR_SUBAGENTS ? Mood.WORKING : m, AvatarState.clip(m, have));
        }
    }

    private final AvatarState state = new AvatarState();

    private void working() { state.facts(false, false, false, true); }

    private void idle() { state.facts(false, false, false, false); }

    @Test
    public void startsIdleAndFollowsTheFactsAtOnce() {
        assertEquals(Mood.IDLE, state.at(0));
        working();
        assertEquals(Mood.WORKING, state.at(1));
    }

    @Test
    public void theFirstChangeDoesNotWaitEvenAtTimeZero() {
        working();
        assertEquals(Mood.WORKING, state.at(0));
    }

    @Test
    public void aStateStaysLongEnoughToBeSeen() {
        working();
        assertEquals(Mood.WORKING, state.at(1000));
        idle();
        assertEquals(Mood.WORKING, state.at(1100));
        assertEquals(1000 + AvatarState.LEAST_MS - 1100, state.holds(1100));
        assertEquals(Mood.IDLE, state.at(1000 + AvatarState.LEAST_MS));
        assertEquals(0, state.holds(1000 + AvatarState.LEAST_MS));
    }

    @Test
    public void aLostConnectionDoesNotWaitItsTurn() {
        working();
        state.at(1000);
        state.facts(true, false, false, true);
        assertEquals(Mood.CONNECTING, state.at(1001));
    }

    @Test
    public void theMoreTellingFactWins() {
        state.facts(false, false, true, true);
        assertEquals(Mood.MAKING_SOMETHING, state.wanted());
        state.facts(false, true, true, true);
        assertEquals(Mood.WAITING_FOR_SUBAGENTS, state.wanted());
        state.facts(true, true, true, true);
        assertEquals(Mood.CONNECTING, state.wanted());
    }

    @Test
    public void aOneTimeStatePlaysOnceAndGoesBack() {
        working();
        state.at(0);
        state.play(Mood.MILESTONE_LEVEL_UP);
        assertEquals(Mood.MILESTONE_LEVEL_UP, state.at(1000));
        state.played(Mood.MILESTONE_LEVEL_UP);
        assertEquals(Mood.WORKING, state.at(2000));
    }

    @Test
    public void everyStateIsAskedForByItsFileName() {
        assertEquals(Arrays.asList("idle", "working", "connecting", "making_something", "waiting_for_subagents",
                "milestone_level_up"), Arrays.stream(Mood.values()).map(m -> m.file)
                .collect(java.util.stream.Collectors.toList()));
    }

    @Test
    public void aMissingVideoFallsBackToAPlainerOne() {
        assertNull(AvatarState.clip(Mood.WORKING, Collections.emptySet()));
        HashSet<String> some = new HashSet<>(Collections.singletonList("idle"));
        assertEquals(Mood.IDLE, AvatarState.clip(Mood.MAKING_SOMETHING, some));
        some.add("working");
        assertEquals(Mood.WORKING, AvatarState.clip(Mood.MAKING_SOMETHING, some));
        assertEquals(Mood.IDLE, AvatarState.clip(Mood.CONNECTING, some));
    }
}
