package com.chelus;

import android.content.Context;
import android.graphics.drawable.GradientDrawable;
import android.os.Debug;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import com.chelus.link.Chelus;
import com.chelus.ui.Look;

import java.io.File;

/** Behind the avatar: Chelus itself, and what it takes up on the phone. */
final class Inside extends FrameLayout {

    interface Acts {
        void close();

        void dark(boolean dark);

        void model();
    }

    private static final int WRAP = ViewGroup.LayoutParams.WRAP_CONTENT, FULL = ViewGroup.LayoutParams.MATCH_PARENT;

    private final Look look;
    private final Chelus chelus;
    private final TextView word, line, memory, model;

    Inside(Context c, Look look, Chelus chelus, Acts acts) {
        super(c);
        this.look = look;
        this.chelus = chelus;
        setVisibility(GONE);
        setClickable(true);
        setBackgroundColor(look.fill);

        int wide = Math.min(getResources().getDisplayMetrics().widthPixels, look.px(520)) - look.px(24);
        ScrollView arch = new ScrollView(c);
        GradientDrawable door = look.box(look.bg, 0, 0);
        float r = Math.min(wide / 2f, look.px(183));
        door.setCornerRadii(new float[]{r, r, r, r, 0, 0, 0, 0});
        arch.setBackground(door);
        arch.setClipToOutline(false);
        arch.setVerticalScrollBarEnabled(false);
        LayoutParams al = new LayoutParams(wide, FULL, Gravity.CENTER_HORIZONTAL);
        al.topMargin = look.px(18);
        addView(arch, al);

        ImageView shut = look.icon(R.drawable.ic_close, "Back to chat", look.on);
        shut.setOnClickListener(v -> acts.close());
        LayoutParams sl = new LayoutParams(look.px(44), look.px(44));
        sl.setMargins(look.px(2), look.px(2), 0, 0);
        addView(shut, sl);

        LinearLayout in = new LinearLayout(c);
        in.setOrientation(LinearLayout.VERTICAL);
        in.setPadding(look.px(20), look.px(30), look.px(20), look.px(16));
        arch.addView(in, new LayoutParams(FULL, WRAP));

        LinearLayout top = new LinearLayout(c);
        top.setOrientation(LinearLayout.VERTICAL);
        top.setGravity(Gravity.CENTER_HORIZONTAL);
        top.setPadding(0, 0, 0, look.px(16));
        ImageView face = new ImageView(c);
        face.setImageBitmap(com.chelus.ui.Face.get(c));
        face.setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        top.addView(face, new LinearLayout.LayoutParams(look.px(168), look.px(168)));
        word = look.title("", 26, look.title);
        word.setPadding(0, look.px(4), 0, look.px(4));
        top.addView(word, new LinearLayout.LayoutParams(WRAP, WRAP));
        line = look.prose("", 13, look.mute);
        line.setGravity(Gravity.CENTER_HORIZONTAL);
        top.addView(line);
        in.addView(top);

        LinearLayout first = group(in);
        row(first, "Look", look.dark ? "Dark" : "Light", v -> acts.dark(!look.dark));
        model = row(first, "Model", "", v -> acts.model());
        model.setSingleLine();
        model.setEllipsize(android.text.TextUtils.TruncateAt.MIDDLE);
        model.setMaxWidth(wide - look.px(140));

        LinearLayout second = group(in);
        row(second, "Test build", version(c), null);
        row(second, "Size of the app", mb(new File(c.getApplicationInfo().sourceDir).length()), null);
        long tools = ((App) c.getApplicationContext()).base().size();
        if (tools > 0) row(second, "Its Linux tools, unpacked", mb(tools), null);
        memory = row(second, "Memory in use", "", null);

        TextView later = look.prose("Memory, notes, skills and jobs are in the menu. Storage gets a row here "
                + "once it's built.", 13, look.mute);
        LinearLayout third = group(in);
        later.setPadding(0, look.px(10), 0, 0);
        third.addView(later);
    }

    boolean isOpen() { return getVisibility() == VISIBLE; }

    void open() {
        refresh();
        setVisibility(VISIBLE);
        setAlpha(0);
        animate().alpha(1).setDuration(140).withEndAction(null).start();
        // Reading this takes a moment on a slow phone, so it doesn't hold the screen up.
        new Thread(() -> {
            long kb = Debug.getPss();
            post(() -> memory.setText(mb(kb * 1024)));
        }).start();
    }

    void close(Runnable then) {
        animate().alpha(0).setDuration(120).withEndAction(() -> {
            setVisibility(GONE);
            then.run();
        }).start();
    }

    void refresh() {
        word.setText(MainActivity.now(chelus));
        model.setText(chelus.model == null ? "" : chelus.model.ready ? chelus.model.name : "None yet");
        line.setText(chelus.standIn ? "This is a stand-in, not Chelus yet.\nIt can't think or touch your phone. The terminal is real."
                : "Chelus " + chelus.version);
    }

    private LinearLayout group(LinearLayout in) {
        View rule = new View(getContext());
        rule.setBackgroundColor(look.rule);
        in.addView(rule, new LinearLayout.LayoutParams(FULL, Math.max(1, look.px(1))));
        LinearLayout g = new LinearLayout(getContext());
        g.setOrientation(LinearLayout.VERTICAL);
        g.setPadding(0, look.px(4), 0, look.px(4));
        in.addView(g);
        return g;
    }

    private TextView row(LinearLayout in, String name, String value, OnClickListener tap) {
        LinearLayout r = new LinearLayout(getContext());
        r.setGravity(Gravity.CENTER_VERTICAL);
        r.setMinimumHeight(look.px(tap == null ? 40 : 44));
        r.addView(look.text(name, 15, look.ink), new LinearLayout.LayoutParams(0, WRAP, 1));
        TextView v = look.text(value, 13, look.mute);
        r.addView(v);
        if (tap != null) {
            ImageView go = new ImageView(getContext());
            go.setImageResource(R.drawable.ic_right);
            go.setImageTintList(android.content.res.ColorStateList.valueOf(look.mute));
            LinearLayout.LayoutParams l = new LinearLayout.LayoutParams(look.px(14), look.px(14));
            l.setMarginStart(look.px(4));
            r.addView(go, l);
            r.setOnClickListener(tap);
            Look.role(r, "android.widget.Button");
        }
        in.addView(r);
        return v;
    }

    private static String version(Context c) {
        try {
            return c.getPackageManager().getPackageInfo(c.getPackageName(), 0).versionName;
        } catch (android.content.pm.PackageManager.NameNotFoundException e) {
            return "";
        }
    }

    static String mb(long bytes) {
        double m = bytes / 1048576d;
        return m < 10 ? String.format(java.util.Locale.US, "%.1f MB", m) : Math.round(m) + " MB";
    }
}
