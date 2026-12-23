package com.chelus;

import android.app.Activity;
import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.os.Bundle;
import android.provider.OpenableColumns;
import android.speech.RecognizerIntent;
import android.text.TextUtils;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;

import com.chelus.link.Chelus;
import com.chelus.link.Conversation;
import com.chelus.term.Base;
import com.chelus.term.Shell;
import com.chelus.ui.Look;
import com.chelus.ui.Prose;

import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.ArrayList;
import java.util.Collections;
import java.util.List;

/**
 * The whole app is this one screen. Chat is home, with the avatar above it; the terminal takes its
 * place under the same header. The sidebar, its pages, the page behind the avatar and menus open on
 * top.
 */
public final class MainActivity extends Activity implements Chelus.Watcher {

    private static final int WRAP = ViewGroup.LayoutParams.WRAP_CONTENT, FULL = ViewGroup.LayoutParams.MATCH_PARENT;
    private static final int FILES = 1, SPEECH = 2;

    private Look look;
    private Chelus chelus;
    private Header header;
    private Shelf shelf;
    private Files files;
    private Library library;
    private Brain brain;
    private View chat;
    private Welcome welcome;
    private Base base;
    private TerminalPane terminal;
    private Shell shell;
    private Transcript transcript;
    private AskPanel ask;
    private Composer composer;
    private Drawer drawer;
    private Inside inside;
    private Sheet sheet;
    private FrameLayout root;
    private View page;
    private boolean onTerminal, waiting;

    @Override
    protected void onCreate(Bundle old) {
        setTheme(Look.isDark(this) ? R.style.Night : R.style.Day);
        super.onCreate(old);
        look = new Look(this);
        chelus = ((App) getApplication()).chelus();
        shell = ((App) getApplication()).shell();
        base = ((App) getApplication()).base();

        root = new FrameLayout(this);
        root.setBackgroundColor(look.bg);
        LinearLayout column = new LinearLayout(this);
        column.setOrientation(LinearLayout.VERTICAL);
        column.setClipChildren(false);
        column.addView(header = header(), new LinearLayout.LayoutParams(FULL, WRAP));
        FrameLayout stage = new FrameLayout(this);
        stage.setClipChildren(false);
        stage.addView(chat = chat());
        terminal = new TerminalPane(this, look, shell, base, text -> {
            showTerminal(false);
            composer.addScreen(text);
        });
        stage.addView(terminal);
        column.addView(stage, new LinearLayout.LayoutParams(FULL, 0, 1));
        root.addView(column);
        inside = new Inside(this, look, chelus, new Inside.Acts() {
            @Override public void close() { closeInside(); }

            @Override
            public void dark(boolean dark) {
                Look.setDark(MainActivity.this, dark);
                recreate();
            }

            @Override public void model() { openModel(); }
        });
        root.addView(inside);
        shelf = new Shelf(this, look, this::covered);
        root.addView(shelf);
        files = new Files(this, base.home, path -> {
            shelf.close();
            showTerminal(false);
            composer.addFile(path);
        });
        library = new Library(this, chelus);
        brain = new Brain(this, chelus, () -> {
            shelf.close();
            if (inside.isOpen()) closeInside();
            showTerminal(false);
            if (chelus.model != null) Toast.makeText(this, "Chelus now uses " + chelus.model.name, Toast.LENGTH_SHORT).show();
        });
        drawer = new Drawer(this, look, chelus, this::go);
        root.addView(drawer);
        sheet = new Sheet(this, look);
        root.addView(sheet);
        setContentView(root);

        if (old != null) {
            ArrayList<String> attached = old.getStringArrayList("files");
            if (old.getString("screen") != null) composer.addScreen(old.getString("screen"));
            if (attached != null) for (String f : attached) composer.addFile(f);
            if (old.getBoolean("inside")) inside.open();
            onTerminal = old.getBoolean("terminal");
        }
        showTerminal(onTerminal);
        chelus.watch(this);
        base.watch(unpacking);
        update();
        transcript.toEnd();
    }

    @Override
    protected void onSaveInstanceState(Bundle out) {
        super.onSaveInstanceState(out);
        out.putStringArrayList("files", composer.files());
        out.putString("screen", composer.screen());
        out.putBoolean("inside", inside.isOpen());
        out.putBoolean("terminal", onTerminal);
    }

    /** While the tools unpack, nothing else reports. */
    private final Runnable unpacking = this::changed;

    @Override
    protected void onStart() {
        super.onStart();
        ((App) getApplication()).away(false);
    }

    @Override
    protected void onStop() {
        // Turning the light on or off makes a new screen, which is not leaving.
        if (!isChangingConfigurations()) ((App) getApplication()).away(true);
        super.onStop();
    }

    @Override
    protected void onDestroy() {
        base.unwatch(unpacking);
        chelus.unwatch(this);
        terminal.gone();
        super.onDestroy();
    }

    // ---- Parts of the screen

    private Header header() {
        Header h = new Header(this, look, this::openInside);
        h.swap.setOnClickListener(v -> showTerminal(!onTerminal));
        h.menu.setOnClickListener(v -> {
            composer.hideKeyboard();
            drawer.open(onTerminal ? Drawer.Place.TERMINAL : Drawer.Place.CHAT);
        });
        return h;
    }

    private View chat() {
        LinearLayout c = new LinearLayout(this);
        c.setOrientation(LinearLayout.VERTICAL);
        c.setClipChildren(false);
        FrameLayout talk = new FrameLayout(this);
        transcript = new Transcript(this, look, chelus, shell, new Transcript.Acts() {
            @Override public void retry() { chelus.retry(); }

            @Override public void model() { openModel(); }

            @Override public void held(Conversation.Item it) { hold(it); }
        });
        talk.addView(transcript, new FrameLayout.LayoutParams(FULL, FULL));
        welcome = new Welcome(this, look, chelus, base, new Welcome.Acts() {
            @Override
            public void send(String words) {
                chelus.send(words, Collections.emptyList());
                transcript.toEnd();
            }

            @Override public void model() { openModel(); }
        });
        talk.addView(welcome, new FrameLayout.LayoutParams(FULL, FULL));
        c.addView(talk, new LinearLayout.LayoutParams(FULL, 0, 1));
        ask = new AskPanel(this, look, (a, choice) -> chelus.answer(a, choice));
        c.addView(ask, new LinearLayout.LayoutParams(FULL, WRAP));
        composer = new Composer(this, look, speech().resolveActivity(getPackageManager()) != null, new Composer.Acts() {
            @Override
            public void send(String text, List<String> files, String screen) {
                chelus.send(text, files, screen);
                transcript.toEnd();
            }

            @Override public void stop() { chelus.stopTurn(); }

            @Override public void attach() { pickFiles(); }

            @Override public void dictate() { listen(); }
        });
        c.addView(composer, new LinearLayout.LayoutParams(FULL, WRAP));
        return c;
    }

    // ---- Moving around

    private void showTerminal(boolean show) {
        onTerminal = show;
        if (show) composer.hideKeyboard();
        chat.setVisibility(show ? View.INVISIBLE : View.VISIBLE);
        terminal.setVisibility(show ? View.VISIBLE : View.INVISIBLE);
        terminal.show(show);
        header.swap.setImageResource(show ? R.drawable.ic_chat : R.drawable.ic_terminal);
        header.swap.setContentDescription(show ? "Back to chat" : "Terminal");
        header.fold(show);
        bars();
    }

    private void go(Drawer.Place place) {
        composer.hideKeyboard();
        if (inside.isOpen()) closeInside();
        switch (place) {
            case CHAT: shelf.close(); showTerminal(false); break;
            case TERMINAL: shelf.close(); showTerminal(true); break;
            case FILES: openPage(place, files.root()); break;
            case MEMORY: openPage(place, library.memory()); break;
            case NOTES: openPage(place, library.notes()); break;
            case SKILLS: openPage(place, library.skills()); break;
            case JOBS: openPage(place, library.jobs()); break;
            case CHELUS: shelf.close(); openInside(); break;
        }
    }

    private void openPage(Drawer.Place place, Shelf.Page page) {
        shelf.open(place.name, page);
        covered();
    }

    private void openModel() {
        composer.hideKeyboard();
        shelf.open("Model", brain.start());
        covered();
    }

    private void openInside() {
        composer.hideKeyboard();
        inside.open();
        covered();
    }

    private void closeInside() {
        inside.close(this::covered);
    }

    /** Something opened over the chat, or closed. */
    private void covered() {
        header.avatar.rest(shelf.isOpen() || inside.isOpen());
        bars();
    }

    @Override
    @SuppressWarnings("deprecation") // The newer call needs a newer target. This one works on every version we run on.
    public void onBackPressed() {
        if (sheet.isOpen()) sheet.close();
        else if (page != null) closePage();
        else if (drawer.isOpen()) drawer.close();
        else if (shelf.isOpen()) shelf.back();
        else if (inside.isOpen()) closeInside();
        else if (onTerminal) {
            if (!terminal.back()) showTerminal(false);
        }
        else moveTaskToBack(true);
    }

    /** Colors the system's bars to match what is next to them. */
    @SuppressWarnings("deprecation")
    private void bars() {
        boolean in = inside.isOpen(), over = in || shelf.isOpen();
        boolean askUp = !over && !onTerminal && ask.up();
        int top = in ? look.fill : look.bg, bottom = askUp ? look.fill : onTerminal && !over ? TerminalPane.BLACK : look.bg;
        getWindow().setStatusBarColor(top);
        getWindow().setNavigationBarColor(bottom);
        int f = 0;
        if (!look.dark && !in) f |= View.SYSTEM_UI_FLAG_LIGHT_STATUS_BAR;
        if (!look.dark && bottom == look.bg) f |= View.SYSTEM_UI_FLAG_LIGHT_NAVIGATION_BAR;
        root.setSystemUiVisibility(f);
    }

    // ---- What Chelus reports

    @Override
    public void changed() {
        // Text can arrive faster than the screen can use it. Draw at most every 50 ms.
        if (waiting) return;
        waiting = true;
        root.postDelayed(() -> {
            waiting = false;
            update();
        }, 50);
    }

    @Override
    public void opened() {
        update();
        transcript.toEnd();
    }

    private void update() {
        Conversation c = chelus.open;
        boolean asks = c.ask != null, works = c.turn != null;
        String now = now(chelus);
        String said = chelus.standIn ? "Stand-in: " + now.toLowerCase(java.util.Locale.ROOT).replace("ok", "OK") : now;
        header.status(said);
        drawer.status(said);
        // Chelus has no subagents, so there is never anyone to wait for.
        header.avatar.facts(chelus.reaching(), false, chelus.making(), chelus.working());
        welcome.setVisibility(c.items.isEmpty() && !works ? View.VISIBLE : View.GONE);
        welcome.refresh();
        if (asks && !ask.up()) composer.hideKeyboard();
        boolean was = ask.up();
        ask.show(c.ask, chelus.standIn);
        composer.setVisibility(asks ? View.GONE : View.VISIBLE);
        composer.working(works);
        transcript.refresh();
        drawer.refresh();
        if (inside.isOpen()) inside.refresh();
        if (was != asks) bars();
    }

    /** What Chelus is doing, in a word or two. It is one agent, so this counts every conversation. */
    static String now(Chelus chelus) {
        if (!chelus.started()) return "Getting ready";
        if (!chelus.connected) return chelus.lost ? "Not running" : "Connecting";
        if (chelus.anyAsking()) return "Needs an OK";
        if (chelus.reaching()) return "Reconnecting";
        if (chelus.model != null && !chelus.model.ready) return "Needs a model";
        if (chelus.making()) return "Making something";
        return chelus.working() ? "Working" : "Awake";
    }

    // ---- Holding a message

    private void hold(Conversation.Item it) {
        sheet.open(
                "Copy", (Runnable) () -> Prose.copy(this, it.text),
                "Select text", (Runnable) () -> openMessage(it.text),
                "Share", (Runnable) () -> startActivity(Intent.createChooser(
                        new Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, it.text), null)));
    }

    /** One message on its own, where any part of it can be selected. */
    private void openMessage(String text) {
        LinearLayout p = new LinearLayout(this);
        p.setOrientation(LinearLayout.VERTICAL);
        p.setBackgroundColor(look.bg);
        p.setClickable(true);
        ImageView shut = look.icon(R.drawable.ic_close, "Close", look.ink);
        shut.setOnClickListener(v -> closePage());
        LinearLayout.LayoutParams l = new LinearLayout.LayoutParams(look.px(44), look.px(44));
        l.setMargins(look.px(2), look.px(2), 0, 0);
        p.addView(shut, l);
        ScrollView s = new ScrollView(this);
        TextView t = look.prose(text, 15, look.ink);
        t.setTextIsSelectable(true);
        t.setPadding(look.px(16), look.px(4), look.px(16), look.px(24));
        s.addView(t);
        p.addView(s, new LinearLayout.LayoutParams(FULL, 0, 1));
        root.addView(page = p, new FrameLayout.LayoutParams(FULL, FULL));
    }

    private void closePage() {
        root.removeView(page);
        page = null;
    }

    // ---- Files and speech

    private static Intent speech() {
        return new Intent(RecognizerIntent.ACTION_RECOGNIZE_SPEECH)
                .putExtra(RecognizerIntent.EXTRA_LANGUAGE_MODEL, RecognizerIntent.LANGUAGE_MODEL_FREE_FORM);
    }

    private void listen() { launch(speech(), SPEECH, "This phone has no dictation app"); }

    private void pickFiles() {
        launch(new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*")
                .putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true), FILES, "This phone has no file picker");
    }

    private void launch(Intent i, int code, String sorry) {
        try {
            startActivityForResult(i, code);
        } catch (ActivityNotFoundException e) {
            Toast.makeText(this, sorry, Toast.LENGTH_SHORT).show();
        }
    }

    @Override
    protected void onActivityResult(int code, int result, Intent data) {
        if (result != RESULT_OK || data == null) return;
        if (code == SPEECH) {
            ArrayList<String> heard = data.getStringArrayListExtra(RecognizerIntent.EXTRA_RESULTS);
            if (heard != null && !heard.isEmpty() && !TextUtils.isEmpty(heard.get(0))) composer.insert(heard.get(0));
        } else if (code == FILES) {
            List<Uri> picked = new ArrayList<>();
            ClipData many = data.getClipData();
            for (int i = 0; many != null && i < many.getItemCount(); i++) picked.add(many.getItemAt(i).getUri());
            if (many == null && data.getData() != null) picked.add(data.getData());
            new Thread(() -> {
                for (Uri u : picked) bring(u);
            }).start();
        }
    }

    /** Copies a picked file into the home folder, where Chelus and the terminal can both reach it. */
    private void bring(Uri u) {
        File to = null;
        try {
            File dir = new File(((App) getApplication()).base().home, "attachments");
            if (!dir.isDirectory() && !dir.mkdirs()) throw new IOException("no folder");
            to = free(dir, name(u));
            try (InputStream in = getContentResolver().openInputStream(u); OutputStream out = new FileOutputStream(to)) {
                if (in == null) throw new IOException("nothing to read");
                byte[] b = new byte[65536];
                for (int n; (n = in.read(b)) > 0; ) out.write(b, 0, n);
            }
            String path = to.getPath();
            runOnUiThread(() -> composer.addFile(path));
        } catch (IOException | RuntimeException e) {
            if (to != null) to.delete();
            runOnUiThread(() -> Toast.makeText(this, "Couldn't read that file", Toast.LENGTH_SHORT).show());
        }
    }

    private String name(Uri u) {
        String n = null;
        try (Cursor c = getContentResolver().query(u, new String[]{OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (c != null && c.moveToFirst()) n = c.getString(0);
        }
        // The name comes from another app, so it must not be able to climb out of the folder.
        n = n == null ? "" : n.replaceAll("[/\\\\\\p{Cntrl}]", "_").trim();
        while (n.startsWith(".")) n = n.substring(1);
        if (n.length() > 100) n = n.substring(n.length() - 100);
        return n.isEmpty() ? "file" : n;
    }

    private static File free(File dir, String name) {
        File f = new File(dir, name);
        int dot = name.lastIndexOf('.');
        String stem = dot > 0 ? name.substring(0, dot) : name, end = dot > 0 ? name.substring(dot) : "";
        for (int i = 2; f.exists(); i++) f = new File(dir, stem + "-" + i + end);
        return f;
    }
}
