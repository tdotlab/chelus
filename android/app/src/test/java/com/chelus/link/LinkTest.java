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
        chelus = new Chelus(new StandIn(clock, () -> 1_800_000_000L + clock.now / 1000), clock,
                at -> "3:00 PM", "/home");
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
        assertEquals(Conversation.Kind.CHELUS, last().kind);
        clock.run(200);
        assertTrue(last().text.length() > partial.length());
        clock.run(5000);
        assertEquals("Looked around in 3 steps", chelus.open.items.get(1).headline());
        Conversation.Ask ask = chelus.open.ask;
        assertNotNull(ask);
        assertTrue(chelus.asking(chelus.open.id));
        assertEquals(4, ask.choices.size());
        assertEquals("rm tenrex-*.apk lemux-*.apk", ask.command);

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
        send("What's eating my storage?");
        clock.run(12000);
        chelus.answer(chelus.open.ask, "deny");
        clock.run(10000);
        assertEquals("You denied one command", chelus.open.items.get(3).headline());
        assertNull(chelus.open.turn);
    }

    @Test
    public void aChoiceThatWasNotOfferedRunsNothing() {
        send("Change a file for me");
        clock.run(12000);
        assertEquals(2, chelus.open.ask.choices.size());
        chelus.answer(chelus.open.ask, "always");
        clock.run(10000);
        assertEquals("bad_request", last().problem.type);
        for (Conversation.Item it : chelus.open.items) assertFalse(it.headline().contains("allowed"));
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
        send("What's eating my storage?");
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
                {"Sign me out", "signed_out"}, {"Fill up the phone", "phone_full"}};
        for (String[] s : scenes) {
            send(s[0]);
            clock.run(10000);
            assertEquals(s[1], last().problem.type);
            assertNull(chelus.open.turn);
        }
    }

    @Test
    public void retrySendsTheSameWordsWithoutRepeatingThem() {
        send("Hit a rate limit");
        clock.run(5000);
        assertTrue(last().problem.retryAt > 1_800_000_000d);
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
        send("What's eating my storage?");
        clock.run(900);
        assertTrue(chelus.open.items.get(1).running());
        chelus.closed("Android stopped Chelus.");
        clock.run(10);
        assertFalse(chelus.connected);
        assertFalse(chelus.open.items.get(1).running());
        assertNull(chelus.open.turn);
        assertEquals("gone", last().problem.type);
    }

    @Test
    public void junkAndUnknownEventsAreIgnored() throws Exception {
        chelus.line("warning: something printed to the pipe");
        chelus.line(new JSONObject().put("event", "from.the.future").put("session", chelus.open.id).toString());
        chelus.line("{\"id\":999,\"result\":{}}");
        clock.run(10);
        assertTrue(chelus.open.items.isEmpty());
    }

    @Test
    public void filesTravelInTheTextAndComeBackAsFiles() {
        List<String> files = new ArrayList<>();
        files.add("/home/attachments/a.txt");
        files.add("/home/attachments/b.png");
        chelus.send("Look at these", files);
        assertEquals("Look at these", last().text);
        assertEquals(files, last().files);
        clock.run(10000);
        assertTrue(last().text, last().text.startsWith("I got your message and 2 files."));
        long id = chelus.open.id;
        chelus.openChat(id);
        clock.run(100);
        assertEquals("Look at these", chelus.open.items.get(0).text);
        assertEquals(files, chelus.open.items.get(0).files);
    }

    @Test
    public void filesAloneAreAMessageToo() {
        chelus.send("", Collections.singletonList("/home/attachments/a.txt"));
        assertEquals("", last().text);
        assertEquals(1, last().files.size());
    }

    @Test
    public void waitingToTryAgainShowsUntilSomethingElseHappens() {
        send("Lose the connection");
        clock.run(3000);
        assertTrue(last().waiting);
        assertNotNull(chelus.open.turn);
        clock.run(5000);
        assertFalse(last().waiting);
        assertEquals(3, chelus.open.items.size());
        assertNull(chelus.open.turn);
    }

    @Test
    public void aJobReportsIntoTheOpenConversation() {
        send("Finish a job");
        clock.run(10000);
        assertEquals("Morning reading, 3:00 PM", last().label);
    }

    @Test
    public void aTurnThatEndsBeforeItsAnswerArrivesIsNotLeftRunning() {
        Conversation c = new Conversation(7);
        c.apply(Chelus.json("event", "turn.start", "turn", "7.1", "session", 7));
        c.apply(Chelus.json("event", "turn.done", "turn", "7.1", "session", 7, "reply", "Hi"));
        c.started("7.1");
        assertNull(c.turn);
        assertEquals("Hi", c.items.get(0).text);
    }

    @Test
    public void theFinishedReplyWinsOverWhatWasStreamed() {
        Conversation c = new Conversation(7);
        c.apply(Chelus.json("event", "turn.start", "turn", "7.1", "session", 7));
        c.apply(Chelus.json("event", "reply.delta", "turn", "7.1", "part", 1, "text", "Hel"));
        c.apply(Chelus.json("event", "reply.reset", "turn", "7.1", "part", 1));
        c.apply(Chelus.json("event", "reply.delta", "turn", "7.1", "part", 1, "text", "Hello th"));
        c.apply(Chelus.json("event", "turn.done", "turn", "7.1", "session", 7, "reply", "Hello there"));
        assertEquals(1, c.items.size());
        assertEquals("Hello there", c.items.get(0).text);
    }

    @Test
    public void commandsReachTheTerminalWithTheirOutput() {
        StringBuilder seen = new StringBuilder();
        chelus.commands(new Chelus.Commands() {
            @Override
            public void began(String step, String command, String folder, String by, String note) {
                seen.append(folder).append(" $ ").append(command).append(note.isEmpty() ? "" : " # " + note).append('|');
            }

            @Override public void said(String step, String text) { seen.append(text.trim()).append('|'); }

            @Override public void finished(String step, String how) { seen.append(how).append('|'); }
        });
        chelus.folder("/home/bin");
        send("Try something that fails");
        clock.run(3000);
        assertTrue(seen.toString(), seen.toString().startsWith("/home/bin $ ping -c1 backup|ping: unknown host backup|exit 2|"));
        send("What's eating my storage?");
        clock.run(12000);
        send("What's eating my storage?");
        clock.run(12000);
        chelus.answer(chelus.open.ask, "once");
        clock.run(3000);
        assertTrue(seen.toString().contains("$ rm tenrex-*.apk lemux-*.apk # allowed once, 3:00 PM|"));
    }

    @Test
    public void theTerminalScreenGoesAlongAndIsRemembered() {
        chelus.send("Why?", Collections.emptyList(), "$ make\nerror 2");
        assertEquals("/home", last().screen);
        clock.run(9000);
        assertTrue(last().text.startsWith("I got 2 lines from your terminal."));
        long id = chelus.open.id;
        chelus.openChat(id);
        clock.run(100);
        assertEquals("/home", chelus.open.items.get(0).screen);
    }
}
