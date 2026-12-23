package com.chelus.link;

import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.BlockingQueue;
import java.util.concurrent.LinkedBlockingQueue;

/**
 * The real Chelus: the program that comes with the app, run as a child with its stdin and stdout as
 * the pipe. It ends by itself when that pipe closes, so it never outlives the app. Can be started
 * again after it ended.
 */
public final class ProcessLink implements Link {

    /** Made anew for every start, since the folders and the environment can change in between. */
    public interface Setup {
        ProcessBuilder make() throws IOException;
    }

    /** What Chelus writes for people to read, one line at a time. */
    public interface Log {
        void line(String text);
    }

    /** Tells the writer to close the pipe. Not something anyone could send. */
    private static final String END = new String("end");

    private final class Run {
        final Ear ear;
        final BlockingQueue<String> out = new LinkedBlockingQueue<>();

        Run(Ear ear) { this.ear = ear; }

        void go() {
            Process p;
            try {
                p = setup.make().start();
            } catch (IOException | RuntimeException e) {
                over("Chelus couldn't start: " + e.getMessage());
                return;
            }
            thread("chelus-write", () -> send(p.getOutputStream()));
            thread("chelus-log", () -> read(p.getErrorStream(), log::line));
            read(p.getInputStream(), line -> { if (this == run) ear.line(line); });
            out.add(END);
            int code = -1;
            try {
                code = p.waitFor();
            } catch (InterruptedException ignored) {
                // Nobody interrupts this thread. The code is only for the message.
            }
            over("Chelus stopped" + (code == 0 ? "." : " (" + code + ")."));
        }

        private void send(OutputStream to) {
            try (OutputStream o = to) {
                for (String s; (s = out.take()) != END; ) {
                    o.write((s + "\n").getBytes(StandardCharsets.UTF_8));
                    o.flush();
                }
            } catch (IOException | InterruptedException e) {
                // The other end is gone. The reader sees that too, and says so.
            }
        }

        private void over(String why) {
            if (this != run) return;
            run = null;
            ear.closed(why);
        }
    }

    private final Setup setup;
    private final Log log;
    private volatile Run run;

    public ProcessLink(Setup setup, Log log) {
        this.setup = setup;
        this.log = log;
    }

    @Override
    public void start(Ear ear) {
        stop();
        Run r = run = new Run(ear);
        thread("chelus-read", r::go);
    }

    @Override
    public void write(String json) {
        Run r = run;
        if (r != null) r.out.add(json);
    }

    /** Lets it finish what it is saving. It takes up to a few seconds and isn't heard from again. */
    @Override
    public void stop() {
        Run r = run;
        run = null;
        if (r != null) r.out.add(END);
    }

    @Override
    public boolean pretends() { return false; }

    private static void read(InputStream from, Log to) {
        try (BufferedReader r = new BufferedReader(new InputStreamReader(from, StandardCharsets.UTF_8))) {
            for (String s; (s = r.readLine()) != null; ) to.line(s);
        } catch (IOException e) {
            // Android ends a pipe with an error when the process is killed. Same as the end.
        }
    }

    private static void thread(String name, Runnable what) {
        Thread t = new Thread(what, name);
        t.setDaemon(true);
        t.start();
    }
}
