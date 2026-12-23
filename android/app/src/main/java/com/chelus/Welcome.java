package com.chelus;

import android.content.Context;
import android.view.Gravity;
import android.view.ViewGroup;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import com.chelus.link.Chelus;
import com.chelus.link.StandIn;
import com.chelus.term.Base;
import com.chelus.ui.Look;

/** What an empty conversation says: what is still missing, or a few things to start with. */
final class Welcome extends ScrollView {

    interface Acts {
        void send(String words);

        void model();
    }

    private static final int WRAP = ViewGroup.LayoutParams.WRAP_CONTENT, FULL = ViewGroup.LayoutParams.MATCH_PARENT;
    private static final String[] STARTS = {"What's taking up space on this phone?", "What can you do here?"};

    private final Look look;
    private final Chelus chelus;
    private final Base base;
    private final Acts acts;
    private final LinearLayout in;
    private String shows = "";

    Welcome(Context c, Look look, Chelus chelus, Base base, Acts acts) {
        super(c);
        this.look = look;
        this.chelus = chelus;
        this.base = base;
        this.acts = acts;
        setFillViewport(true);
        setVerticalScrollBarEnabled(false);
        in = new LinearLayout(c);
        in.setOrientation(LinearLayout.VERTICAL);
        in.setGravity(Gravity.BOTTOM);
        in.setPadding(look.px(16), look.px(8), look.px(16), look.px(12));
        addView(in);
    }

    void refresh() {
        Base.State b = base.state();
        String now = chelus.standIn ? "stand-in"
                : !chelus.started() ? b == Base.State.FAILED ? "failed " + base.problem() : "unpacking " + (base.done() >> 20)
                : chelus.lost ? "lost " + (chelus.trouble == null ? "" : chelus.trouble.message)
                : !chelus.connected || chelus.model == null ? "starting"
                : chelus.model.ready ? "ready" : "model";
        if (now.equals(shows)) return;
        shows = now;
        in.removeAllViews();
        if (now.equals("stand-in")) {
            say("This isn't Chelus yet", "It's a stand-in that plays a few scenes, so you can try the app without the "
                    + "real one. It can't think, go online or change anything on your phone.");
            for (String scene : StandIn.SCENES) offer(scene);
        } else if (now.startsWith("failed")) {
            say("The tools didn't unpack", base.problem());
            button("Try again", base::prepare);
        } else if (now.startsWith("unpacking")) {
            say("Getting ready", "Chelus is unpacking its Linux tools, " + (base.done() >> 20) + " of "
                    + (base.total() >> 20) + " MB. It only does this once.");
        } else if (now.startsWith("lost")) {
            say("Chelus isn't running", chelus.trouble == null ? "" : chelus.trouble.message);
            button("Start it", chelus::wake);
        } else if (now.equals("model")) {
            say("Pick a model", "Chelus lives on your phone, but it needs a model to think with. "
                    + "Paste a key from OpenRouter, OpenAI, DeepSeek or another service, or sign in to ChatGPT.");
            button("Choose who runs it", acts::model);
        } else if (now.equals("ready")) {
            say("What do you need?", "Chelus can run commands, work on files, look things up, take notes and do things "
                    + "on a schedule. It asks before anything risky.");
            for (String s : STARTS) offer(s);
        }
    }

    private void say(String title, String words) {
        in.addView(look.title(title, 22, look.title));
        if (words.isEmpty()) return;
        TextView t = look.prose(words, 15, look.ink);
        t.setPadding(0, look.px(8), 0, look.px(8));
        in.addView(t);
    }

    private void offer(String words) {
        TextView t = look.plainButton(words);
        t.setTypeface(Look.SANS);
        t.setGravity(Gravity.CENTER_VERTICAL | Gravity.START);
        t.setOnClickListener(v -> acts.send(words));
        in.addView(t, new LinearLayout.LayoutParams(FULL, WRAP));
    }

    private void button(String name, Runnable tap) {
        TextView t = look.mainButton(name);
        t.setOnClickListener(v -> tap.run());
        in.addView(t, new LinearLayout.LayoutParams(FULL, look.px(48)));
    }
}
