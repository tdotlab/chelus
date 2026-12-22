package com.chelus.term;

import android.annotation.SuppressLint;
import android.content.Context;
import android.content.res.AssetManager;
import android.os.Handler;
import android.os.Looper;
import android.os.StatFs;
import android.system.ErrnoException;
import android.system.Os;
import android.system.OsConstants;
import android.util.Log;

import java.io.BufferedReader;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.InputStreamReader;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;
import java.util.zip.ZipEntry;
import java.util.zip.ZipInputStream;

/**
 * The small Linux that chat's commands and the terminal share. It comes inside the app as a zip and
 * is unpacked once, beside its real place, then moved there in one step, so the app being killed
 * halfway never leaves half a system behind.
 */
public final class Base {

    public enum State { NONE, UNPACKING, READY, FAILED }

    private static final String TAG = "Chelus base";

    public final File files, prefix, home;
    private final Context context;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final List<Runnable> watchers = new ArrayList<>();
    private volatile State state;
    private volatile long done, total;
    private volatile String problem = "";

    @SuppressLint("SdCardPath") // The programs have this exact path written inside them.
    public Base(Context c) {
        context = c;
        files = new File("/data/data/" + c.getPackageName() + "/files");
        prefix = new File(files, "usr");
        home = new File(files, "home");
        state = new File(prefix, "etc/chelus/ready").isFile() ? State.READY : State.NONE;
    }

    public State state() { return state; }

    public String problem() { return problem; }

    public long done() { return done; }

    public long total() { return total; }

    /** How big the tools are once unpacked, or 0 if this build has none. */
    public long size() {
        String[] info = info(context.getAssets());
        return info == null ? 0 : Long.parseLong(info[1]);
    }

    /** Called on the main thread whenever something above changed. */
    public void watch(Runnable r) { watchers.add(r); }

    public void unwatch(Runnable r) { watchers.remove(r); }

    private void tell() {
        main.post(() -> {
            for (Runnable r : new ArrayList<>(watchers)) r.run();
        });
    }

    /** Unpacks if that's still to do and this build carries a base. */
    public void prepare() {
        if (state == State.READY || state == State.UNPACKING) return;
        String[] info = info(context.getAssets());
        if (info == null) return;
        total = Long.parseLong(info[1]);
        done = 0;
        state = State.UNPACKING;
        tell();
        new Thread(() -> {
            try {
                unpack(info[0]);
                state = State.READY;
            } catch (IOException | ErrnoException | RuntimeException e) {
                Log.e(TAG, "unpacking", e);
                problem = full(e) ? "The phone is too full. Chelus needs " + (total * 5 / 4 >> 20)
                        + " MB free to unpack its tools." : "The tools didn't unpack: " + e.getMessage();
                state = State.FAILED;
                remove(new File(files, "usr-new"));
            }
            tell();
        }, "unpack").start();
    }

    private static boolean full(Exception e) {
        for (Throwable t = e; t != null; t = t.getCause())
            if (t instanceof ErrnoException && ((ErrnoException) t).errno == OsConstants.ENOSPC || t instanceof NoRoom) return true;
        return false;
    }

    private static final class NoRoom extends IOException {}

    private static String[] info(AssetManager assets) {
        try (BufferedReader r = new BufferedReader(new InputStreamReader(assets.open("base.txt"), StandardCharsets.UTF_8))) {
            String[] parts = r.readLine().trim().split(" ");
            return parts.length < 2 ? null : parts;
        } catch (IOException e) {
            return null;
        }
    }

    private void unpack(String id) throws IOException, ErrnoException {
        files.mkdirs();
        home.mkdirs();
        // Every file takes whole blocks, so it needs a little more than its size.
        if (new StatFs(files.getPath()).getAvailableBytes() < total * 5 / 4) throw new NoRoom();
        File to = new File(files, "usr-new");
        remove(to);
        String links = "", programs = "";
        byte[] b = new byte[65536];
        long told = 0;
        String root = to.getPath() + "/";
        try (ZipInputStream zip = new ZipInputStream(context.getAssets().open("base.zip"))) {
            for (ZipEntry e; (e = zip.getNextEntry()) != null; ) {
                String name = e.getName();
                if (name.equals("SYMLINKS.txt")) { links = text(zip); continue; }
                if (name.equals("PROGRAMS.txt")) { programs = text(zip); continue; }
                File f = new File(to, name);
                if (!f.getCanonicalPath().startsWith(root) && !f.getPath().startsWith(root)) throw new IOException("bad name " + name);
                if (e.isDirectory()) { f.mkdirs(); continue; }
                f.getParentFile().mkdirs();
                try (FileOutputStream out = new FileOutputStream(f)) {
                    for (int n; (n = zip.read(b)) > 0; ) {
                        out.write(b, 0, n);
                        done += n;
                    }
                }
                if (done - told > 1 << 20) {
                    told = done;
                    tell();
                }
            }
        }
        for (String p : programs.split("\n")) if (!p.isEmpty()) Os.chmod(root + p, 0700);
        for (String l : links.split("\n")) {
            int arrow = l.indexOf('\u2190');
            if (arrow < 0) continue;
            File f = new File(to, l.substring(arrow + 1));
            f.getParentFile().mkdirs();
            Os.symlink(l.substring(0, arrow), f.getPath());
        }
        remove(prefix);
        Os.rename(to.getPath(), prefix.getPath());
        first();
        File ready = new File(prefix, "etc/chelus/ready");
        ready.getParentFile().mkdirs();
        try (FileOutputStream out = new FileOutputStream(ready)) {
            out.write(id.getBytes(StandardCharsets.UTF_8));
        }
    }

    /** Runs the packages' own setup steps. One of them failing costs a convenience, not the base. */
    private void first() throws IOException {
        ProcessBuilder p = new ProcessBuilder(prefix + "/libexec/chelus/first-run").redirectErrorStream(true);
        p.environment().clear();
        for (String e : env()) p.environment().put(e.substring(0, e.indexOf('=')), e.substring(e.indexOf('=') + 1));
        Process run = p.start();
        run.getOutputStream().close();
        String said = text(run.getInputStream());
        int code;
        try {
            code = run.waitFor();
        } catch (InterruptedException e) {
            throw new IOException(e);
        }
        Log.i(TAG, "first run: exit " + code + "\n" + said);
        if (!new File(prefix, "bin/bash").canExecute()) throw new IOException("bash is missing");
    }

    /** What every program here starts with, whether the person runs it or Chelus does. */
    public List<String> env() {
        List<String> env = new ArrayList<>();
        env.add("HOME=" + home);
        env.add("TERM=xterm-256color");
        env.add("COLORTERM=truecolor");
        env.add("LANG=en_US.UTF-8");
        if (state == State.READY || state == State.UNPACKING) {
            env.add("PREFIX=" + prefix);
            env.add("PATH=" + prefix + "/bin");
            env.add("TMPDIR=" + prefix + "/tmp");
            env.add("SHELL=" + prefix + "/bin/bash");
            env.add("TERMUX__ROOTFS=" + files);
            env.add("TERMUX__PREFIX=" + prefix);
            env.add("TERMUX__HOME=" + home);
            env.add("TERMUX_APP__PACKAGE_NAME=" + context.getPackageName());
            env.add("TERMUX_APP__PACKAGE_MANAGER=apt");
            env.add("TERMUX_APP_PACKAGE_MANAGER=apt");
            env.add("TERMUX_APP__DATA_DIR=" + files.getParent());
            env.add("TERMUX_APP__LEGACY_DATA_DIR=" + files.getParent());
            env.add("TERMUX_VERSION=0.118.0");
            // Lets scripts that begin with #!/bin/sh or #!/usr/bin/env find this system's own.
            for (String so : new String[]{"libtermux-exec-ld-preload.so", "libtermux-exec.so"}) {
                File f = new File(prefix, "lib/" + so);
                if (!f.exists()) continue;
                env.add("LD_PRELOAD=" + f);
                break;
            }
        } else {
            env.add("TMPDIR=" + files);
            env.add("PATH=" + System.getenv("PATH"));
        }
        for (String keep : new String[]{"ANDROID_ROOT", "ANDROID_DATA", "ANDROID_ART_ROOT", "ANDROID_I18N_ROOT",
                "ANDROID_TZDATA_ROOT", "ANDROID_RUNTIME_ROOT", "BOOTCLASSPATH", "DEX2OATBOOTCLASSPATH", "EXTERNAL_STORAGE"}) {
            String v = System.getenv(keep);
            if (v != null) env.add(keep + "=" + v);
        }
        return env;
    }

    private static String text(InputStream in) throws IOException {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        byte[] b = new byte[8192];
        for (int n; (n = in.read(b)) > 0; ) out.write(b, 0, n);
        return new String(out.toByteArray(), StandardCharsets.UTF_8);
    }

    /** Deletes a folder without ever following a link out of it. */
    private static void remove(File f) {
        try {
            if (OsConstants.S_ISDIR(Os.lstat(f.getPath()).st_mode)) {
                File[] in = f.listFiles();
                if (in != null) for (File x : in) remove(x);
            }
        } catch (ErrnoException e) {
            return;
        }
        f.delete();
    }
}
