package com.chelus.link;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import org.json.JSONObject;
import org.junit.Before;
import org.junit.Test;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.PriorityQueue;

/** The app's side of the link against the stand-in, on a clock the test turns by hand. */
public class LinkTest {

    private static final class Clock implements Later {
        private static final class Due {
            final long at, order;
            final Runnable what;

            Due(long at, long order, Runnable what) {
                this.at = at;
                this.order = order;
                this.what = what;
            }
        }

        long now;
        private long order;
        private final PriorityQueue<Due> due = new PriorityQueue<>(
                (a, b) -> a.at != b.at ? Long.compare(a.at, b.at) : Long.compare(a.order, b.order));

        @Override
        public void after(long millis, Runnable what) { due.add(new Due(now + millis, order++, what)); }

        void run(long millis) {
            long until = now + millis;
            while (!due.isEmpty() && due.peek().at <= until) {
                Due d = due.poll();
                now = d.at;
                d.what.run();
            }
            now = until;
        }
    }

    private Clock clock;
    private Chelus chelus;

    @Before
    public void start() {
        clock = new Clock();
        chelus = new Chelus(new StandIn(clock, () -> 1_800_000_000L + clock.now / 1000), clock);
        chelus.start();
        clock.run(100);
    }

    private void send(String text) { chelus.send(text, Collections.emptyList()); }

    private Conversation.Item last() { return chelus.open.items.get(chelus.open.items.size() - 1); }

    @Test
    public void helloSaysItIsAStandInAndOpensAnEmptyConversation() {
        assertTrue(chelus.connected);
        assertTrue(chelus.standIn);
        assertTrue(chelus.open.items.isEmpty());
        assertNull(chelus.open.turn);
    }

    @Test
    public void aTurnStreamsThenAsksThenRunsWhatWasAllowed() {
        send("What's eating my storage?");
        clock.run(1000);
        assertNotNull(chelus.open.turn);
        assertTrue(last().headline(), last().headline().startsWith("Working: "));
        clock.run(2800);
        String partial = last().text;
        assertEquals(Conversation.Kind.SAY, last().kind);
        clock.run(200);
        assertTrue(last().text.length() > partial.length());
        clock.run(5000);
        assertEquals("Looked around in 3 steps", chelus.open.items.get(1).headline());
        Conversation.Ask ask = chelus.open.ask;
        assertNotNull(ask);
        assertTrue(chelus.asking(chelus.open.id));
        assertEquals(4, ask.choices.size());

        chelus.answer(ask, "once");
        clock.run(10000);
        assertNull(chelus.open.ask);
        assertNull(chelus.open.turn);
        assertFalse(chelus.busy(chelus.open.id));
        assertEquals("Ran one command you allowed", chelus.open.items.get(3).headline());
        assertTrue(last().text.startsWith("Done."));
    }

    @Test
    public void sayingNoRunsNothing() {
        send("storage");
        clock.run(12000);
        chelus.answer(chelus.open.ask, "deny");
        clock.run(10000);
        assertEquals("You denied one command", chelus.open.items.get(3).headline());
        assertNull(chelus.open.turn);
    }

    @Test
    public void aChoiceThatWasNotOfferedCountsAsNo() {
        send("Change a file for me");
        clock.run(12000);
        assertEquals(2, chelus.open.ask.choices.size());
        chelus.answer(chelus.open.ask, "always");
        clock.run(10000);
        assertTrue(last().text.startsWith("Okay, the script stays"));
    }

    @Test
    public void stopEndsTheTurnAndNothingMoreArrives() {
        send("Write me something long");
        clock.run(1500);
        chelus.stopTurn();
        clock.run(100);
        assertNull(chelus.open.turn);
        assertEquals("Stopped.", last().text);
        int items = chelus.open.items.size();
        clock.run(60000);
        assertEquals(items, chelus.open.items.size());
        assertEquals("Stopped.", last().text);
    }

    @Test
    public void stopWhileAskingClosesTheQuestion() {
        send("storage");
        clock.run(12000);
        Conversation.Ask old = chelus.open.ask;
        chelus.stopTurn();
        clock.run(100);
        assertNull(chelus.open.ask);
        chelus.answer(old, "once");
        clock.run(100);
        assertEquals(Conversation.Kind.PROBLEM, last().kind);
        assertNull(chelus.open.turn);
    }

    @Test
    public void failuresCarryTheirKind() {
        String[][] scenes = {{"Lose the connection", "offline"}, {"Hit a rate limit", "rate_limited"},
                {"Sign me out", "signed_out"}, {"Fill up the phone", "no_space"}};
        for (String[] s : scenes) {
            send(s[0]);
            clock.run(10000);
            assertEquals(s[1], last().problem.kind);
            assertNull(chelus.open.turn);
        }
    }

    @Test
    public void retrySendsTheSameWordsWithoutRepeatingThem() {
        send("Hit a rate limit");
        clock.run(5000);
        assertTrue(last().problem.retryAt > 1_800_000_000L);
        chelus.retry();
        assertEquals(1, chelus.open.items.size());
        clock.run(5000);
        assertEquals(2, chelus.open.items.size());
        assertEquals(Conversation.Kind.PROBLEM, last().kind);
    }

    @Test
    public void reopeningAConversationMidTurnPicksItUpWhereItIs() {
        send("What's eating my storage?");
        long id = chelus.open.id;
        clock.run(12000);
        List<Chelus.Row> rows = new ArrayList<>();
        chelus.chats("", rows::addAll);
        clock.run(100);
        assertEquals(4, rows.size());
        assertEquals(id, rows.get(0).id);
        chelus.openChat(rows.get(1).id);
        clock.run(100);
        assertEquals("Fix the notes backup", chelus.open.title);
        assertNull(chelus.open.ask);
        assertTrue(chelus.asking(id));
        chelus.openChat(id);
        clock.run(100);
        assertNotNull(chelus.open.ask);
        assertNotNull(chelus.open.turn);
        assertEquals(3, chelus.open.items.size());
        assertEquals("Looked around in 3 steps", chelus.open.items.get(1).headline());
    }

    @Test
    public void searchLooksInsideConversations() {
        List<Chelus.Row> rows = new ArrayList<>();
        chelus.chats("quantizing", rows::addAll);
        clock.run(100);
        assertEquals(1, rows.size());
        assertTrue(rows.get(0).snippet.contains("quantizing"));
    }

    @Test
    public void losingTheOtherEndClosesEverything() {
        send("storage");
        clock.run(900);
        assertTrue(chelus.open.items.get(1).running());
        chelus.closed("Android stopped Chelus.");
        clock.run(10);
        assertFalse(chelus.connected);
        assertFalse(chelus.open.items.get(1).running());
        assertNull(chelus.open.turn);
        assertEquals("gone", last().problem.kind);
    }

    @Test
    public void junkAndUnknownEventsAreIgnored() throws Exception {
        chelus.line("warning: something printed to the pipe");
        chelus.line(new JSONObject().put("ev", "from_the_future").put("chat", chelus.open.id).toString());
        chelus.line("{\"re\":999,\"ok\":{}}");
        clock.run(10);
        assertTrue(chelus.open.items.isEmpty());
    }
}
