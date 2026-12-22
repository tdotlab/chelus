package com.chelus.link;

import java.io.BufferedReader;
import java.io.IOException;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.LinkedBlockingQueue;

/**
 * The real Chelus: {@code chelus app} run as a child process, one JSON object per line on its stdin
 * and stdout. There is no port and no socket, so no other app can reach it. Its stderr is a log for
 * people. What goes over the pipe is never logged here: it can hold an API key.
 */
public final class ProcessLink implements Link {

    /** Says what to run, at the moment it starts: the path and environment may have changed since. */
    public interface Program {
        ProcessBuilder build() throws IOException;
    }

    public interface Log {
        void line(String text);
    }

    /** Ends the writer. Never a real line, as those are JSON objects. */
    private static final String STOP = "";

    private static final class Run {
        final Process process;
        final Ear ear;
        final LinkedBlockingQueue<String> lines = new LinkedBlockingQueue<>();
        /** The app asked for the end, so nobody needs telling. */
        volatile boolean stopped;
        volatile String lastSaid = "";

        Run(Process process, Ear ear) {
            this.process = process;
            this.ear = ear;
        }
    }

    private final Program program;
    private final Log log;
    private Run run;

    public ProcessLink(Program program, Log log) {
        this.program = program;
        this.log = log;
    }

    @Override
    public synchronized void start(Ear ear) {
        stop();
        Process p;
        try {
            p = program.build().start();
        } catch (IOException | RuntimeException e) {
            log.line("can't start: " + e);
            ear.closed("Chelus couldn't start: " + e.getMessage());
            return;
        }
        Run r = new Run(p, ear);
        run = r;
        Thread errors = thread("chelus-log", () -> errors(r));
        thread("chelus-out", () -> read(r, errors));
        thread("chelus-in", () -> feed(r));
    }

    @Override
    public synchronized void write(String json) {
        if (run != null) run.lines.add(json);
    }

    /** Closing stdin is how Chelus is told to save what it's doing and leave. */
    @Override
    public synchronized void stop() {
        if (run == null) return;
        run.stopped = true;
        run.lines.add(STOP);
        run = null;
    }

    private static Thread thread(String name, Runnable what) {
        Thread t = new Thread(what, name);
        t.setDaemon(true);
        t.start();
        return t;
    }

    private void feed(Run r) {
        try (OutputStream out = r.process.getOutputStream()) {
            for (String line; !(line = r.lines.take()).equals(STOP); ) {
                out.write((line + "\n").getBytes(StandardCharsets.UTF_8));
                out.flush();
            }
        } catch (IOException e) {
            // The other end is gone. The reader notices and says so.
            r.process.destroy();
        } catch (InterruptedException e) {
            r.process.destroy();
        }
    }

    private void read(Run r, Thread errors) {
        // Chelus waits if nobody reads, so this never stops while there is something to read.
        try (BufferedReader in = reader(r.process.getInputStream())) {
            for (String line; (line = in.readLine()) != null; ) if (!r.stopped) r.ear.line(line);
        } catch (IOException e) {
            log.line("reading: " + e);
        }
        String why = "Chelus stopped.";
        try {
            int code = r.process.waitFor();
            errors.join(500);
            log.line("chelus app ended with " + code);
            if (code != 0) why = "Chelus stopped (" + code + ")" + (r.lastSaid.isEmpty() ? "." : ": " + r.lastSaid);
        } catch (InterruptedException e) {
            Thread.currentThread().interrupt();
        }
        r.lines.add(STOP);
        if (!r.stopped) r.ear.closed(why);
    }

    private void errors(Run r) {
        try (BufferedReader in = reader(r.process.getErrorStream())) {
            for (String line; (line = in.readLine()) != null; ) {
                if (line.trim().isEmpty()) continue;
                r.lastSaid = line.length() > 200 ? line.substring(0, 200) : line;
                log.line(line);
            }
        } catch (IOException e) {
            // Nothing lost but the log.
        }
    }

    private static BufferedReader reader(InputStream in) {
        return new BufferedReader(new InputStreamReader(in, StandardCharsets.UTF_8));
    }
}
