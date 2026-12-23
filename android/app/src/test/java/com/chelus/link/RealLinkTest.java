package com.chelus.link;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import org.json.JSONArray;
import org.json.JSONObject;
import org.junit.Test;

import java.util.ArrayList;
import java.util.Arrays;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.LinkedBlockingQueue;
import java.util.concurrent.TimeUnit;

/** What only the real program brings: a process that can die, a model to set up, saved history. */
public class RealLinkTest {

    /** Another end that says exactly what a test tells it to. */
    private static final class Script implements Link {
        final List<JSONObject> asked = new ArrayList<>();
        Ear ear;
        int starts;

        @Override public void start(Ear e) { ear = e; starts++; }
        @Override public void write(String json) { asked.add(new JSONObject(json)); }
        @Override public void stop() {}
        @Override public boolean pretends() { return false; }

        JSONObject last(String method) {
            for (int i = asked.size() - 1; i >= 0; i--) if (asked.get(i).getString("method").equals(method)) return asked.get(i);
            throw new AssertionError("never asked for " + method + ": " + asked);
        }

        void yes(String method, String result) {
            ear.line(new JSONObject().put("id", last(method).getLong("id")).put("result", new JSONObject(result)).toString());
        }

        void no(String method, String type, String message) {
            ear.line(new JSONObject().put("id", last(method).getLong("id"))
                    .put("error", new JSONObject().put("type", type).put("message", message)).toString());
        }
    }

    private static final String READY = "{'protocol':1,'chelus':'0.9.0','session':7,'approvals':[],'running':[],"
            + "'model':{'provider':'openai','model':'some/model','reasoning':'off','ready':true}}";

    private final Script link = new Script();
    private final Chelus chelus = new Chelus(link, (millis, what) -> what.run(), at -> "3:00 PM", "/home");

    private void up() {
        chelus.start();
        link.yes("hello", READY);
        link.yes("chat.open", "{'session':7,'title':'','items':[]}");
    }

    private Conversation.Item last() { return chelus.open.items.get(chelus.open.items.size() - 1); }

    @Test
    public void helloSaysWhichModelIsInUseAndWhatIsMissing() {
        chelus.start();
        assertNull(chelus.model);
        link.yes("hello", "{'session':7,'model':{'provider':'deepseek','model':'deepseek-chat','reasoning':'off','ready':false,"
                + "'problem':{'type':'signed_out','message':'No key yet.'}}}");
        assertTrue(chelus.connected);
        assertFalse(chelus.model.ready);
        assertEquals("signed_out", chelus.model.problem.type);
    }

    @Test
    public void savingAKeyChangesTheModelInUse() {
        up();
        List<String> said = new ArrayList<>();
        chelus.setUp("key.save", Chelus.json("provider", "openai", "key", "k"), (r, p) -> said.add(p == null ? "ok" : p.type));
        link.yes("key.save", "{'model':{'provider':'openai','model':'another','reasoning':'off','ready':true}}");
        assertEquals("another", chelus.model.name);
        chelus.setUp("key.check", Chelus.json("provider", "openai", "key", "k"), (r, p) -> said.add(p == null ? "ok" : p.type));
        link.no("key.check", "key_rejected", "openrouter.ai turned the key down.");
        assertEquals(Arrays.asList("ok", "key_rejected"), said);
    }

    @Test
    public void aSignInReportsHowItEnded() {
        up();
        List<String> said = new ArrayList<>();
        chelus.onSignIn((state, p) -> said.add(state + (p == null ? "" : " " + p.type)));
        link.ear.line("{'event':'signin.state','state':'done','model':{'provider':'codex','model':'m','ready':true}}");
        assertEquals("codex", chelus.model.provider);
        link.ear.line("{'event':'signin.state','state':'failed','error':{'type':'offline','message':'No.'}}");
        assertEquals(Arrays.asList("done", "failed offline"), said);
    }

    @Test
    public void whatIsSaidWhileItIsGoneGoesOutOnceItIsBack() {
        up();
        // It ends right after it started, so it isn't started again by itself.
        link.ear.closed("Chelus stopped (1).");
        assertTrue(chelus.lost);
        assertEquals("Chelus stopped (1).", chelus.trouble.message);
        assertEquals(1, link.starts);
        chelus.send("Are you there?", Collections.emptyList());
        assertEquals(2, link.starts);
        assertFalse(chelus.lost);
        link.yes("hello", READY);
        link.yes("chat.open", "{'session':7,'title':'','items':[]}");
        assertEquals("Are you there?", link.last("chat.send").getJSONObject("params").getString("text"));
        assertEquals(1, chelus.open.items.size());
        assertEquals("Are you there?", chelus.open.items.get(0).text);
    }

    @Test
    public void aTurnThatWasCutOffSaysSoAfterTheRestart() {
        up();
        chelus.send("Go", Collections.emptyList());
        link.yes("chat.send", "{'turn':'7.1'}");
        link.ear.closed("Chelus stopped (137).");
        assertEquals("gone", last().problem.type);
        chelus.wake();
        link.yes("hello", READY);
        link.yes("chat.open", "{'session':7,'items':[{'kind':'you','turn':'7.1','text':'Go'}]}");
        assertEquals(2, chelus.open.items.size());
        assertEquals("Chelus stopped (137).", last().problem.message);
        assertNull(chelus.open.turn);
    }

    @Test
    public void linesFromAnEndedStartAreNotHeard() {
        up();
        Link.Ear old = link.ear;
        old.closed("Chelus stopped (1).");
        chelus.wake();
        old.closed("Chelus stopped again.");
        assertFalse(chelus.lost);
        old.line("{'event':'notice','text':'late'}");
        assertTrue(chelus.open.items.stream().noneMatch(i -> i.text.equals("late")));
    }

    @Test
    public void aRefusedHelloIsTheReasonShown() {
        chelus.start();
        link.no("hello", "bad_settings", "config.toml line 3 can't be read.");
        assertTrue(chelus.lost);
        assertEquals("bad_settings", chelus.trouble.type);
        chelus.wake();
        assertEquals(2, link.starts);
    }

    @Test
    public void savedHistoryKeepsNoticesAndLeavesAnOpenQuestionToThePanel() {
        chelus.start();
        link.yes("hello", "{'session':7,'approvals':[{'id':'a_1','turn':'7.1','session':7,'step':'7.1.2','title':'Run it','command':'rm x',"
                + "'choices':[{'id':'once','label':'Allow once'}]}]}");
        link.yes("chat.open", new JSONObject().put("session", 7).put("items", new JSONArray(
                "[{'kind':'you','turn':'7.1','text':'Clean up'},"
                        + "{'kind':'step','turn':'7.1','step':'7.1.1','tool':'run_shell','title':'ls','status':'failed','summary':'no'},"
                        + "{'kind':'step','turn':'7.1','step':'7.1.2','tool':'run_shell','title':'rm x','status':'waiting'},"
                        + "{'kind':'notice','turn':'7.1','text':'You stopped this.'}]")).toString());
        assertEquals("a_1", chelus.open.ask.id);
        assertEquals(3, chelus.open.items.size());
        assertEquals(1, chelus.open.items.get(1).steps.size());
        assertEquals("failed", chelus.open.items.get(1).steps.get(0).status);
        assertEquals("You stopped this.", last().text);
    }

    // ---- The process itself, with a shell playing Chelus

    private static final class Heard implements Link.Ear {
        final BlockingQueue<String> said = new LinkedBlockingQueue<>();

        @Override public void line(String json) { said.add(json); }
        @Override public void closed(String why) { said.add("closed: " + why); }

        String next() throws InterruptedException { return said.poll(10, TimeUnit.SECONDS); }
    }

    private static ProcessLink shell(String script, List<String> log) {
        return new ProcessLink(() -> new ProcessBuilder("sh", "-c", script), log::add);
    }

    @Test
    public void aProcessGetsLinesAndSaysWhenItEnds() throws Exception {
        List<String> log = Collections.synchronizedList(new ArrayList<>());
        ProcessLink p = shell("echo a note >&2; while read -r x; do echo \"got $x\"; [ \"$x\" = bye ] && exit 3; done", log);
        Heard h = new Heard();
        p.start(h);
        p.write("h\u00e9llo");
        assertEquals("got h\u00e9llo", h.next());
        p.write("bye");
        assertEquals("got bye", h.next());
        assertEquals("closed: Chelus stopped (3).", h.next());
        p.write("nobody hears this");
        assertEquals(Collections.singletonList("a note"), log);
        // And once more.
        Heard again = new Heard();
        p.start(again);
        p.write("x");
        assertEquals("got x", again.next());
        p.stop();
        assertNull(again.said.poll(300, TimeUnit.MILLISECONDS));
    }

    @Test
    public void aProgramThatIsNotThereIsReportedNotThrown() throws Exception {
        ProcessLink p = new ProcessLink(() -> new ProcessBuilder("/no/such/program"), s -> {});
        Heard h = new Heard();
        p.start(h);
        assertTrue(h.next().startsWith("closed: Chelus couldn't start: "));
    }
}
