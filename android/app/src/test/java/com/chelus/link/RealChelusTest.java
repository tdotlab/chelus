package com.chelus.link;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertNotNull;
import static org.junit.Assert.assertTrue;
import static org.junit.Assume.assumeTrue;

import org.json.JSONArray;
import org.json.JSONObject;
import org.junit.After;
import org.junit.Before;
import org.junit.Rule;
import org.junit.Test;
import org.junit.rules.TemporaryFolder;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.net.InetAddress;
import java.net.ServerSocket;
import java.net.Socket;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.concurrent.DelayQueue;
import java.util.concurrent.Delayed;
import java.util.concurrent.TimeUnit;
import java.util.function.BooleanSupplier;

/**
 * The app's side of the link against the real {@code chelus app}, the way the app runs it, with a
 * pretend model on this machine. Skipped unless CHELUS_BIN names a Chelus built for this machine:
 *
 * <pre>cargo build &amp;&amp; CHELUS_BIN=$PWD/target/debug/chelus android/gradlew -p android testArm64ReleaseUnitTest</pre>
 */
public class RealChelusTest {

    /** The app's main thread is this test's thread: it runs what is due while it waits. */
    private static final class Loop implements Later {
        private static final class Due implements Delayed {
            private static long made;
            final long at, order;
            final Runnable what;

            Due(long millis, Runnable what) {
                at = System.nanoTime() + TimeUnit.MILLISECONDS.toNanos(millis);
                synchronized (Due.class) { order = made++; }
                this.what = what;
            }

            @Override public long getDelay(TimeUnit u) { return u.convert(at - System.nanoTime(), TimeUnit.NANOSECONDS); }

            @Override public int compareTo(Delayed o) {
                Due d = (Due) o;
                return at != d.at ? Long.compare(at, d.at) : Long.compare(order, d.order);
            }
        }

        private final DelayQueue<Due> due = new DelayQueue<>();

        @Override public void after(long millis, Runnable what) { due.add(new Due(millis, what)); }

        void until(String what, BooleanSupplier done) {
            long end = System.nanoTime() + TimeUnit.SECONDS.toNanos(30);
            while (!done.getAsBoolean()) {
                if (System.nanoTime() > end) throw new AssertionError("never happened: " + what);
                try {
                    Due d = due.poll(20, TimeUnit.MILLISECONDS);
                    if (d != null) d.what.run();
                } catch (InterruptedException e) {
                    throw new AssertionError(e);
                }
            }
        }
    }

    /** Speaks just enough of the OpenAI way: a model list, and a reply that may ask for a command. */
    private static final class Model implements AutoCloseable {
        private final ServerSocket server;

        Model() throws IOException {
            server = new ServerSocket(0, 16, InetAddress.getByName("127.0.0.1"));
            Thread t = new Thread(() -> {
                while (!server.isClosed()) {
                    try {
                        Socket s = server.accept();
                        new Thread(() -> serve(s)).start();
                    } catch (IOException e) {
                        return;
                    }
                }
            });
            t.setDaemon(true);
            t.start();
        }

        String url() { return "http://127.0.0.1:" + server.getLocalPort(); }

        private static String line(InputStream in) throws IOException {
            ByteArrayOutputStream b = new ByteArrayOutputStream();
            for (int c; (c = in.read()) >= 0 && c != '\n'; ) if (c != '\r') b.write(c);
            return new String(b.toByteArray(), StandardCharsets.UTF_8);
        }

        private void serve(Socket socket) {
            try (Socket s = socket; InputStream in = s.getInputStream(); OutputStream out = s.getOutputStream()) {
                String first = line(in);
                int length = 0;
                boolean known = false;
                for (String h; !(h = line(in)).isEmpty(); ) {
                    String low = h.toLowerCase(java.util.Locale.ROOT);
                    if (low.startsWith("content-length:")) length = Integer.parseInt(low.substring(15).trim());
                    if (low.startsWith("authorization: bearer ")) known = true;
                }
                byte[] body = new byte[length];
                for (int at = 0, n; at < length && (n = in.read(body, at, length - at)) > 0; ) at += n;
                if (first.startsWith("GET")) {
                    send(out, known ? "200 OK" : "401 Unauthorized", "application/json",
                            known ? "{\"data\":[{\"id\":\"pretend\"}]}" : "{}");
                    return;
                }
                JSONArray messages = new JSONObject(new String(body, StandardCharsets.UTF_8)).getJSONArray("messages");
                JSONObject last = messages.getJSONObject(messages.length() - 1);
                StringBuilder sse = new StringBuilder();
                if (last.getString("role").equals("user") && last.getString("content").contains("run")) {
                    String args = new JSONObject().put("command", "echo ran >> proof; echo from-the-shell")
                            .put("purpose", "To try it.").toString();
                    JSONObject call = new JSONObject().put("index", 0).put("id", "c" + System.nanoTime())
                            .put("function", new JSONObject().put("name", "run_shell").put("arguments", args));
                    piece(sse, new JSONObject().put("tool_calls", new JSONArray().put(call)), "tool_calls");
                } else {
                    for (String word : new String[]{"It ", "works ", "here."}) piece(sse, new JSONObject().put("content", word), null);
                    piece(sse, new JSONObject(), "stop");
                }
                sse.append("data: [DONE]\n\n");
                send(out, "200 OK", "text/event-stream", sse.toString());
            } catch (Exception e) {
                System.err.println("pretend model: " + e);
            }
        }

        private static void piece(StringBuilder to, JSONObject delta, String end) throws org.json.JSONException {
            JSONObject choice = new JSONObject().put("index", 0).put("delta", delta)
                    .put("finish_reason", end == null ? JSONObject.NULL : end);
            to.append("data: ").append(new JSONObject().put("choices", new JSONArray().put(choice))).append("\n\n");
        }

        private static void send(OutputStream out, String status, String type, String body) throws IOException {
            byte[] b = body.getBytes(StandardCharsets.UTF_8);
            out.write(("HTTP/1.1 " + status + "\r\nContent-Type: " + type + "\r\nContent-Length: " + b.length
                    + "\r\nConnection: close\r\n\r\n").getBytes(StandardCharsets.UTF_8));
            out.write(b);
            out.flush();
        }

        @Override public void close() throws IOException { server.close(); }
    }

    @Rule public final TemporaryFolder dir = new TemporaryFolder();

    private final Loop loop = new Loop();
    private Model model;
    private File home;
    private ProcessLink link;
    private Chelus chelus;
    private final List<String> terminal = new ArrayList<>();

    @Before
    public void start() throws IOException {
        String bin = System.getenv("CHELUS_BIN");
        assumeTrue("CHELUS_BIN is not set", bin != null && !bin.isEmpty());
        model = new Model();
        home = dir.newFolder("home");
        link = new ProcessLink(() -> {
            ProcessBuilder p = new ProcessBuilder(bin, "app").directory(home);
            p.environment().clear();
            p.environment().put("HOME", home.getPath());
            p.environment().put("PATH", "/usr/bin:/bin");
            p.environment().put("TMPDIR", home.getPath());
            return p;
        }, line -> System.out.println("chelus: " + line));
        chelus = new Chelus(link, loop, at -> "3:00 PM", home.getPath());
        chelus.commands(new Chelus.Commands() {
            @Override public void began(String step, String command, String folder, String by, String note) {
                terminal.add("$ " + command + (note.isEmpty() ? "" : " # " + note));
            }

            @Override public void said(String step, String text) { terminal.add(text); }

            @Override public void finished(String step, String how) { terminal.add("end " + how); }
        });
        chelus.start();
        loop.until("hello", () -> chelus.connected && chelus.open.id > 0);
    }

    @After
    public void stop() throws IOException {
        if (link != null) link.stop();
        if (model != null) model.close();
    }

    private JSONObject call(String method, Object... pairs) {
        JSONObject[] got = new JSONObject[1];
        Conversation.Problem[] problem = new Conversation.Problem[1];
        chelus.call(method, Chelus.json(pairs), (r, p) -> {
            got[0] = r;
            problem[0] = p;
        });
        loop.until(method, () -> got[0] != null || problem[0] != null);
        if (got[0] == null) throw new AssertionError(method + ": " + problem[0].type + " " + problem[0].message);
        return got[0];
    }

    /** The same two requests the API key page makes. */
    private void connectModel() {
        JSONObject checked = call("key.check", "provider", "openai", "key", "not-a-real-key", "base_url", model.url());
        assertTrue(checked.optBoolean("ok"));
        assertEquals("pretend", checked.optJSONArray("models").optString(0));
        call("key.save", "provider", "openai", "key", "not-a-real-key", "base_url", model.url(), "model", "pretend");
        assertTrue(chelus.model.ready);
        assertEquals("pretend", chelus.model.name);
    }

    private Conversation.Item last() { return chelus.open.items.get(chelus.open.items.size() - 1); }

    private void turn(String text, String choice) {
        chelus.send(text, Collections.emptyList());
        loop.until("an approval", () -> chelus.open.ask != null);
        assertEquals("run_shell", chelus.open.ask.tool);
        assertTrue(chelus.open.ask.command.contains("from-the-shell"));
        assertTrue(chelus.open.ask.offers("once"));
        chelus.answer(chelus.open.ask, choice);
        loop.until("the end of the turn", () -> chelus.open.turn == null);
        assertEquals("It works here.", last().text);
    }

    @Test
    public void aFreshStartHasNoModelUntilAKeyIsSaved() {
        assertFalse(chelus.model.ready);
        assertFalse(chelus.version.isEmpty());
        connectModel();
        JSONObject list = call("model.list");
        assertEquals("pretend", list.optString("current"));
    }

    @Test
    public void everyServiceIsOnOfferAndOnesWithAKeyCanBeGoneBackTo() {
        List<Services.One> all = Services.from(call("provider.list"));
        assertTrue(all.size() >= 12);
        assertEquals("OpenRouter", all.get(0).name);
        for (Services.One s : all) assertFalse(s.name, s.ready || s.kind.equals("key") && s.keyPage.isEmpty());
        call("key.save", "provider", "openrouter", "key", "not-a-real-key", "model", "maker/model");
        assertEquals("OpenRouter", chelus.model.service);
        call("key.save", "provider", "custom", "key", "not-a-real-key-either", "base_url", model.url(), "model", "pretend");
        chelus.listModels((r, p) -> {});
        loop.until("the models", () -> chelus.offered() != null);
        turn("please run it", "once");
        // Its key is still there, so nobody has to type it again.
        call("provider.use", "provider", "openrouter");
        assertTrue(chelus.model.ready);
        assertEquals("openrouter", chelus.model.provider);
        assertNull("another service has other models", chelus.offered());
        for (Services.One s : Services.from(call("provider.list"))) if (s.id.equals("openrouter")) assertEquals("In use", s.under());
    }

    @Test
    public void theMessageBoxCanListAndChangeTheModel() {
        connectModel();
        assertNull(chelus.offered());
        boolean[] done = {false, false};
        chelus.listModels((r, p) -> done[0] = p == null);
        loop.until("the models", () -> done[0]);
        assertEquals("pretend", chelus.offered().all.get(0).id);
        chelus.choose("another", null, (r, p) -> done[1] = p == null);
        loop.until("the change", () -> done[1]);
        assertEquals("another", chelus.model.name);
    }

    @Test
    public void anAllowedCommandRunsAndShowsInBothPlaces() {
        connectModel();
        turn("please run it", "once");
        assertTrue(new File(home, "proof").isFile());
        assertTrue(terminal.get(0).startsWith("$ echo ran"));
        assertTrue(String.join("", terminal).contains("from-the-shell"));
        Conversation.Item trail = chelus.open.items.get(1);
        assertEquals(Conversation.Kind.TRAIL, trail.kind);
        assertEquals("Ran one command you allowed", trail.headline());
    }

    @Test
    public void aDeniedCommandDoesNotRun() {
        connectModel();
        turn("please run it", "deny");
        assertFalse(new File(home, "proof").exists());
        assertEquals("You denied one command", chelus.open.items.get(1).headline());
    }

    @Test
    public void thePagesAndTheSidebarReadWhatChelusKeeps() {
        connectModel();
        turn("please run it", "once");
        for (String method : new String[]{"memory.list", "note.list", "skill.list", "job.list"}) {
            Object[] got = new Object[1];
            chelus.list(method, (kept, problem) -> got[0] = kept != null ? kept : problem.message);
            loop.until(method, () -> got[0] != null);
            assertTrue(method + " said " + got[0], got[0] instanceof List);
            if (method.equals("skill.list")) assertFalse("starter skills", ((List<?>) got[0]).isEmpty());
        }
        List<Chelus.Row> rows = new ArrayList<>();
        chelus.chats("", rows::addAll);
        loop.until("the conversations", () -> !rows.isEmpty());
        assertEquals("please run it", rows.get(0).title);
    }

    private List<Kept> jobs() {
        List<List<Kept>> got = new ArrayList<>();
        chelus.list("job.list", (kept, p) -> got.add(kept));
        loop.until("the jobs", () -> !got.isEmpty());
        return got.get(0);
    }

    @Test
    public void aJobRunsRingsAndSetsTheAlarm() throws Exception {
        connectModel();
        List<String> rung = new ArrayList<>();
        double[] next = {-1};
        chelus.alarm(at -> next[0] = at);
        chelus.bell(new Chelus.Bell() {
            @Override public void asked(Conversation.Ask a) {}

            @Override public void settled(String ask) {}

            @Override public void ended(long session, String words, boolean failed) {}

            @Override public void job(String job, String name, String words, boolean failed) { rung.add(name + ": " + words); }

            @Override public void back() {}
        });
        // Made in the terminal, behind the app's back.
        ProcessBuilder add = new ProcessBuilder(System.getenv("CHELUS_BIN"), "cron", "add", "--name", "tea", "every day at 9am", "Say hello");
        add.environment().clear();
        add.environment().put("HOME", home.getPath());
        assertEquals(0, add.redirectErrorStream(true).redirectOutput(new File(home, "said")).start().waitFor());
        chelus.front(false);
        loop.until("the alarm", () -> next[0] > System.currentTimeMillis() / 1000d);

        Kept tea = jobs().get(0);
        assertEquals("tea", tea.title);
        assertEquals(tea.at, next[0], 1);
        call("job.run", "job", tea.name);
        loop.until("the result", () -> !rung.isEmpty());
        assertEquals("tea: It works here.", rung.get(0));
        JSONArray runs = call("job.history", "job", tea.name, "limit", 5).optJSONArray("runs");
        assertEquals("ok", runs.optJSONObject(0).optString("status"));
        assertTrue(jobs().get(0).under, jobs().get(0).under.endsWith("Last time: it worked"));

        call("job.pause", "job", tea.name);
        assertEquals("paused", jobs().get(0).state);
        loop.until("no alarm", () -> next[0] == 0);
        call("job.resume", "job", tea.name);
        loop.until("the alarm again", () -> next[0] > 0);
        chelus.check();
        assertTrue(chelus.holding());
        loop.until("the end of the look", () -> !chelus.holding());
        call("job.remove", "job", tea.name);
        assertTrue(jobs().isEmpty());
    }

    @Test
    public void storageAddsUp() {
        JSONObject r = call("storage.sizes", "app", 1000);
        assertEquals(5, r.optJSONArray("layers").length());
        assertTrue(r.optLong("free") > 0);
        assertTrue(r.optLong("total") >= r.optLong("free"));
    }

    @Test
    public void aProgramThatEndedWhileIdleIsStartedAgainWithTheHistory() {
        connectModel();
        turn("please run it", "once");
        long session = chelus.open.id;
        // What closing from the other side looks like: the program ends without the app asking.
        chelus.call("quit", new JSONObject(), (r, p) -> {});
        loop.until("the loss", () -> chelus.lost);
        assertNull("nothing was lost, so nothing is said", last().problem);
        chelus.front(true);
        loop.until("the restart", () -> chelus.connected && chelus.open.id == session && chelus.open.items.size() >= 3);
        assertTrue(chelus.model.ready);
        assertNull(chelus.open.turn);
        assertNotNull(chelus.open.items.get(0).text);
        assertEquals("It works here.", last().text);
    }

    @Test
    public void aTurnThatWasCutOffSaysSoAndCanBeSentAgain() {
        connectModel();
        long session = chelus.open.id;
        chelus.send("please run it", Collections.emptyList());
        loop.until("the turn", () -> chelus.open.turn != null && !chelus.open.turn.isEmpty());
        // As if Android had ended the program at the worst moment.
        link.stop();
        chelus.closed("Chelus stopped (137).");
        loop.until("the loss", () -> chelus.lost);
        chelus.front(true);
        loop.until("the restart", () -> chelus.connected && chelus.open.id == session
                && (chelus.open.ask != null || last().problem != null));
        // Depending on how far it got, the question is asked again or the message can be sent again.
        if (chelus.open.ask == null) {
            assertEquals("cut", last().problem.type);
            chelus.retry();
            loop.until("an approval", () -> chelus.open.ask != null);
        }
        chelus.answer(chelus.open.ask, "once");
        loop.until("the end of the turn", () -> chelus.open.turn == null);
        assertEquals("It works here.", last().text);
    }

    @Test
    public void aProgramThatCannotStartIsReportedAsLost() {
        ProcessLink broken = new ProcessLink(() -> new ProcessBuilder(new File(home, "nothing").getPath()), line -> {});
        Chelus other = new Chelus(broken, loop, at -> "", home.getPath());
        other.start();
        loop.until("the loss", () -> other.lost);
        assertEquals("gone", other.open.items.get(0).problem.type);
    }
}
