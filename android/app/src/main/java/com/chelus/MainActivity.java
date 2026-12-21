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
import com.chelus.link.StandIn;
import com.chelus.term.Shell;
import com.chelus.ui.Look;
import com.chelus.ui.Mark;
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
 * The whole app is this one screen. The header stays put; below it, chat and the terminal trade
 * places. The drawer, the inside of the shell and menus open on top.
 */
public final class MainActivity extends Activity implements Chelus.Watcher {

    private static final int WRAP = ViewGroup.LayoutParams.WRAP_CONTENT, FULL = ViewGroup.LayoutParams.MATCH_PARENT;
    private static final int FILES = 1, SPEECH = 2;

    private Look look;
    private Chelus chelus;
    private Mark mark;
    private TextView status;
    private ImageView swap;
    private View chat, empty;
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

        root = new FrameLayout(this);
        root.setBackgroundColor(look.bg);
        LinearLayout column = new LinearLayout(this);
        column.setOrientation(LinearLayout.VERTICAL);
        column.setClipChildren(false);
        column.addView(header(), new LinearLayout.LayoutParams(FULL, LinearLayout.LayoutParams.WRAP_CONTENT));
        FrameLayout stage = new FrameLayout(this);
        stage.setClipChildren(false);
        stage.addView(chat = chat());
        terminal = new TerminalPane(this, look, shell, ((App) getApplication()).base(), text -> {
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
        });
        root.addView(inside);
        drawer = new Drawer(this, look, chelus);
        root.addView(drawer);
        sheet = new Sheet(this, look);
        root.addView(sheet);
        setContentView(root);

        if (old != null) {
            ArrayList<String> files = old.getStringArrayList("files");
            if (old.getString("screen") != null) composer.addScreen(old.getString("screen"));
            if (files != null) for (String f : files) composer.addFile(f);
            if (old.getBoolean("inside")) inside.open();
            onTerminal = old.getBoolean("terminal");
        }
        showTerminal(onTerminal);
        chelus.watch(this);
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

    @Override
    protected void onDestroy() {
        chelus.unwatch(this);
        terminal.gone();
        super.onDestroy();
    }

    // ---- Parts of the screen

    private View header() {
        LinearLayout h = new LinearLayout(this);
        h.setGravity(Gravity.CENTER_VERTICAL);
        h.setPadding(look.px(10), 0, look.px(2), 0);
        h.setMinimumHeight(look.px(48)); // Taller with large text.

        LinearLayout me = new LinearLayout(this);
        me.setGravity(Gravity.CENTER_VERTICAL);
        me.setPadding(look.px(6), 0, look.px(6), 0);
        me.setBackground(look.press(look.box(0, 0, 9), look.bg));
        me.setContentDescription("Open Chelus");
        me.setOnClickListener(v -> openInside());
        Look.role(me, "android.widget.Button");
        mark = new Mark(this, look.title, look.bg);
        me.addView(mark, new LinearLayout.LayoutParams(look.px(30), look.px(30)));
        LinearLayout words = new LinearLayout(this);
        words.setOrientation(LinearLayout.VERTICAL);
        words.setPadding(look.px(9), 0, 0, 0);
        words.addView(look.title("Chelus", 20, look.title));
        status = look.text("", 12, look.mute);
        status.setSingleLine();
        // Not the default full width: a text view that wide doesn't ask for more room when it changes.
        words.addView(status, new LinearLayout.LayoutParams(WRAP, WRAP));
        me.addView(words);
        me.setMinimumHeight(look.px(44));
        h.addView(me, new LinearLayout.LayoutParams(WRAP, WRAP));
        h.addView(new View(this), new LinearLayout.LayoutParams(0, 1, 1));

        swap = look.icon(R.drawable.ic_terminal, "Terminal", look.ink);
        swap.setOnClickListener(v -> showTerminal(!onTerminal));
        h.addView(swap, new LinearLayout.LayoutParams(look.px(44), look.px(44)));
        ImageView menu = look.icon(R.drawable.ic_menu, "Conversations", look.ink);
        menu.setOnClickListener(v -> {
            composer.hideKeyboard();
            drawer.open();
        });
        h.addView(menu, new LinearLayout.LayoutParams(look.px(44), look.px(44)));
        return h;
    }

    private View chat() {
        LinearLayout c = new LinearLayout(this);
        c.setOrientation(LinearLayout.VERTICAL);
        c.setClipChildren(false);
        FrameLayout talk = new FrameLayout(this);
        transcript = new Transcript(this, look, chelus, shell, new Transcript.Acts() {
            @Override public void retry() { chelus.retry(); }

            @Override public void held(Conversation.Item it) { hold(it); }
        });
        talk.addView(transcript, new FrameLayout.LayoutParams(FULL, FULL));
        talk.addView(empty = empty(), new FrameLayout.LayoutParams(FULL, FULL));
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

    /** What an empty conversation says while the stand-in is on the other end. */
    private View empty() {
        ScrollView s = new ScrollView(this);
        s.setFillViewport(true);
        s.setVerticalScrollBarEnabled(false);
        LinearLayout in = new LinearLayout(this);
        in.setOrientation(LinearLayout.VERTICAL);
        in.setGravity(Gravity.BOTTOM);
        in.setPadding(look.px(16), look.px(8), look.px(16), look.px(12));
        in.addView(look.title("This isn't Chelus yet", 22, look.title));
        TextView why = look.prose("It's a stand-in that plays a few scenes, so you can try the app before the real one is "
                + "wired in. It can't think, go online or change anything on your phone.", 15, look.ink);
        why.setPadding(0, look.px(8), 0, look.px(8));
        in.addView(why);
        for (String scene : StandIn.SCENES) {
            TextView t = look.plainButton(scene);
            t.setTypeface(Look.SANS);
            t.setGravity(Gravity.CENTER_VERTICAL | Gravity.START);
            t.setOnClickListener(v -> {
                chelus.send(scene, Collections.emptyList());
                transcript.toEnd();
            });
            in.addView(t, new LinearLayout.LayoutParams(FULL, WRAP));
        }
        s.addView(in);
        return s;
    }

    // ---- Moving around

    private void showTerminal(boolean show) {
        onTerminal = show;
        if (show) composer.hideKeyboard();
        chat.setVisibility(show ? View.INVISIBLE : View.VISIBLE);
        terminal.setVisibility(show ? View.VISIBLE : View.INVISIBLE);
        terminal.show(show);
        swap.setImageResource(show ? R.drawable.ic_chat : R.drawable.ic_terminal);
        swap.setContentDescription(show ? "Back to chat" : "Terminal");
        bars();
    }

    private void openInside() {
        composer.hideKeyboard();
        inside.open();
        bars();
    }

    private void closeInside() {
        inside.close(this::bars);
    }

    @Override
    @SuppressWarnings("deprecation") // The newer call needs a newer target. This one works on every version we run on.
    public void onBackPressed() {
        if (sheet.isOpen()) sheet.close();
        else if (page != null) closePage();
        else if (drawer.isOpen()) drawer.close();
        else if (inside.isOpen()) closeInside();
        else if (onTerminal) {
            if (!terminal.back()) showTerminal(false);
        }
        else moveTaskToBack(true);
    }

    /** Colors the system's bars to match what is next to them. */
    @SuppressWarnings("deprecation")
    private void bars() {
        boolean in = inside.isOpen();
        boolean askUp = !in && !onTerminal && ask.up();
        int top = in ? look.fill : look.bg, bottom = askUp ? look.fill : onTerminal && !in ? TerminalPane.BLACK : look.bg;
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
        String now = !chelus.connected ? "Not running" : asks ? "Needs an OK" : works ? "Working" : "Awake";
        status.setText(chelus.standIn ? "Stand-in: " + now.toLowerCase(java.util.Locale.ROOT).replace("ok", "OK") : now);
        mark.state(!chelus.connected ? Mark.ASLEEP : asks ? Mark.ASKING : works ? Mark.WORKING : Mark.AWAKE);
        empty.setVisibility(chelus.standIn && c.items.isEmpty() && !works ? View.VISIBLE : View.GONE);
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

    // ---- Holding a message

    private void hold(Conversation.Item it) {
        sheet.open(
                "Copy", (Runnable) () -> Prose.copy(this, it.text),
                "Select text", (Runnable) () -> openPage(it.text),
                "Share", (Runnable) () -> startActivity(Intent.createChooser(
                        new Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, it.text), null)));
    }

    /** One message on its own, where any part of it can be selected. */
    private void openPage(String text) {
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
