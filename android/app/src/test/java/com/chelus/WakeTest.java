package com.chelus;

import static org.junit.Assert.assertEquals;

import org.junit.Test;

/** When the phone is woken for a job. */
public class WakeTest {

    private static final long NOW = 1_800_000_000_000L;

    @Test
    public void aJobToComeIsKeptToTheMinute() { assertEquals(NOW + 5000, Wake.when(NOW + 5000, NOW, NOW - 10)); }

    @Test
    public void nothingDueMeansNoAlarm() { assertEquals(0, Wake.when(0, NOW, 0)); }

    @Test
    public void aJobThatIsOverdueComesRightUpOnceThenWaits() {
        assertEquals(NOW + 1000, Wake.when(NOW - 5000, NOW, 0));
        assertEquals(NOW + Wake.AGAIN_MS, Wake.when(NOW - 5000, NOW, NOW - 2000));
    }
}
