package com.chelus;

import android.content.Context;
import android.graphics.drawable.ColorDrawable;
import android.graphics.drawable.GradientDrawable;
import android.text.TextUtils;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.AbsListView;
import android.widget.BaseAdapter;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.TextView;

import com.chelus.link.Chelus;
import com.chelus.link.Conversation;
import com.chelus.term.Shell;
import com.chelus.ui.Look;
import com.chelus.ui.Prose;

import java.io.File;

/** The conversation. Rows redraw only when their item changed, so a long chat stays cheap. */
final class Transcript extends ListView {

    interface Acts {
        void retry();

        void model();

        void held(Conversation.Item item);
    }

    private static final int WRAP = ViewGroup.LayoutParams.WRAP_CONTENT, FULL = ViewGroup.LayoutParams.MATCH_PARENT;

    private final Look look;
    private final Chelus chelus;
    private final Shell shell;
    private final Acts acts;
    private final Rows rows = new Rows();

    Transcript(Context c, Look look, Chelus chelus, Shell shell, Acts acts) {
        super(c);
        this.look = look;
        this.chelus = chelus;
        this.shell = shell;
        this.acts = acts;
        setDivider(new ColorDrawable(0));
        setDividerHeight(look.px(10));
        setSelector(new ColorDrawable(0));
        setCacheColorHint(0);
        setStackFromBottom(true);
        setTranscriptMode(TRANSCRIPT_MODE_NORMAL);
        setVerticalScrollBarEnabled(false);
        setPadding(look.px(16), look.px(8), look.px(16), look.px(16));
        setClipToPadding(false);
        setItemsCanFocus(true);
        setAdapter(rows);
        setOnItemLongClickListener((p, v, i, id) -> {
            Conversation.Item it = chelus.open.items.get(i);
            if (it.text.isEmpty()) return false;
            acts.held(it);
            return true;
        });
    }

    /** Redraws what changed. Stays at the bottom if the person is there, and leaves them alone if not. */
    void refresh() { rows.notifyDataSetChanged(); }

    /** Goes to the newest message, for when the person sends one or opens a conversation. */
    void toEnd() {
        rows.notifyDataSetChanged();
        if (rows.getCount() > 0) setSelection(rows.getCount() - 1);
    }

    private final class Rows extends BaseAdapter {
        @Override public int getCount() { return chelus.open.items.size(); }
        @Override public Object getItem(int i) { return chelus.open.items.get(i); }
        @Override public long getItemId(int i) { return i; }
        @Override public int getViewTypeCount() { return Conversation.Kind.values().length; }
        @Override public int getItemViewType(int i) { return chelus.open.items.get(i).kind.ordinal(); }

        @Override
        public View getView(int i, View old, ViewGroup parent) {
            Conversation.Item it = chelus.open.items.get(i);
            Row row = old != null ? (Row) old : make(it.kind);
            boolean last = i == getCount() - 1;
            if (row.item != it || row.version != it.version || row.last != last) {
                row.item = it;
                row.version = it.version;
                row.last = last;
                row.bind(it);
            }
            return row;
        }
    }

    private Row make(Conversation.Kind kind) {
        switch (kind) {
            case YOU: return new Mine();
            case CHELUS: return new Said();
            case TRAIL: return new Trail();
            case PROBLEM: return new Trouble();
            default: return new Note();
        }
    }

    private abstract class Row extends LinearLayout {
        Conversation.Item item;
        int version;
        boolean last;

        Row() {
            super(Transcript.this.getContext());
            setOrientation(VERTICAL);
            setLayoutParams(new AbsListView.LayoutParams(FULL, WRAP));
        }

        abstract void bind(Conversation.Item it);
    }

    private final class Mine extends Row {
        private final LinearLayout bubble = new LinearLayout(getContext());
        private final TextView files = look.prose("", 13, look.on), text = look.prose("", 15, look.on);

        Mine() {
            setGravity(Gravity.END);
            bubble.setOrientation(VERTICAL);
            GradientDrawable g = look.box(look.fill, 0, 20);
            float r = look.px(20), tail = look.px(6);
            g.setCornerRadii(new float[]{r, r, r, r, tail, tail, r, r});
            bubble.setBackground(g);
            bubble.setPadding(look.px(14), look.px(9), look.px(14), look.px(9));
            int most = Math.min(look.px(480), Math.round(getResources().getDisplayMetrics().widthPixels * .745f));
            text.setMaxWidth(most - look.px(28));
            files.setMaxWidth(most - look.px(28));
            files.setAlpha(.75f);
            bubble.addView(files);
            bubble.addView(text);
            addView(bubble, new LayoutParams(WRAP, WRAP));
        }

        @Override
        void bind(Conversation.Item it) {
            StringBuilder names = new StringBuilder();
            if (!it.screen.isEmpty()) names.append("Terminal, ").append(shell.shown(it.screen));
            for (String f : it.files) names.append(names.length() == 0 ? "" : "\n").append(new File(f).getName());
            files.setText(names);
            files.setVisibility(names.length() == 0 ? GONE : VISIBLE);
            text.setText(it.text);
            text.setVisibility(it.text.isEmpty() ? GONE : VISIBLE);
        }
    }

    private final class Said extends Row {
        private final TextView label = look.text("", 12, look.mute);
        private final Prose prose = new Prose(getContext(), look);

        Said() {
            label.setPadding(0, look.px(4), 0, look.px(3));
            // A link or a wide block takes touches away from the list, so the words listen for a hold themselves.
            prose.setOnLongClickListener(v -> {
                acts.held(item);
                return true;
            });
            addView(label);
            addView(prose);
        }

        @Override
        void bind(Conversation.Item it) {
            label.setText(it.label);
            label.setVisibility(it.label.isEmpty() ? GONE : VISIBLE);
            prose.show(it.text);
        }
    }

    /** What Chelus did, folded into one line until it's tapped. */
    private final class Trail extends Row {
        private final TextView line = look.text("", 13, look.mute);
        private final ImageView arrow = new ImageView(getContext());
        private final LinearLayout steps = new LinearLayout(getContext());

        Trail() {
            LinearLayout head = new LinearLayout(getContext());
            head.setGravity(Gravity.CENTER_VERTICAL);
            // Taller to touch than it looks: the row overlaps the gaps around it.
            head.setMinimumHeight(look.px(36));
            line.setSingleLine();
            line.setEllipsize(TextUtils.TruncateAt.END);
            head.addView(line, new LayoutParams(WRAP, WRAP, 0));
            arrow.setImageTintList(android.content.res.ColorStateList.valueOf(look.mute));
            LayoutParams a = new LayoutParams(look.px(15), look.px(15));
            a.leftMargin = look.px(5);
            head.addView(arrow, a);
            head.setOnClickListener(v -> {
                item.open = !item.open;
                item.version++;
                refresh();
            });
            Look.role(head, "android.widget.Button");
            LayoutParams h = new LayoutParams(WRAP, WRAP);
            h.topMargin = h.bottomMargin = look.px(-8);
            addView(head, h);
            steps.setOrientation(VERTICAL);
            steps.setPadding(look.px(12), 0, 0, 0);
            steps.setBackground(new Edge());
            LayoutParams s = new LayoutParams(FULL, WRAP);
            s.topMargin = look.px(8);
            s.leftMargin = look.px(3);
            addView(steps, s);
        }

        @Override
        void bind(Conversation.Item it) {
            line.setText(it.headline());
            line.setMaxWidth(getResources().getDisplayMetrics().widthPixels - look.px(56));
            arrow.setImageResource(it.open ? R.drawable.ic_up : R.drawable.ic_down);
            steps.setVisibility(it.open ? VISIBLE : GONE);
            steps.removeAllViews();
            if (!it.open) return;
            for (Conversation.Step s : it.steps) {
                LinearLayout one = new LinearLayout(getContext());
                one.setOrientation(VERTICAL);
                one.setPadding(0, look.px(4), 0, look.px(4));
                one.addView(look.mono(s.title, 12, look.ink));
                String under = s.running() ? "Running" : s.status.equals("stopped") ? "Stopped"
                        : s.status.equals("not_run") ? "Didn't run" : s.summary;
                if (!under.isEmpty()) one.addView(look.prose(under, 12, s.status.equals("failed") ? look.bad : look.mute));
                steps.addView(one);
            }
        }

        private final class Edge extends ColorDrawable {
            Edge() { super(look.rule); }

            @Override
            public void setBounds(int l, int t, int r, int b) { super.setBounds(l, t, l + Math.max(2, look.px(1.5f)), b); }
        }
    }

    private final class Trouble extends Row {
        private final TextView text = look.prose("", 15, look.bad);
        private final TextView again = look.plainButton("Try again"), other = look.plainButton("Change the model or key");
        private final LinearLayout two = new LinearLayout(getContext());

        Trouble() {
            addView(text);
            LayoutParams l = new LayoutParams(WRAP, look.px(44));
            l.setMarginEnd(look.px(8));
            two.addView(again, l);
            two.addView(other, new LayoutParams(WRAP, look.px(44)));
            LayoutParams t = new LayoutParams(FULL, WRAP);
            t.topMargin = look.px(4);
            addView(two, t);
            again.setOnClickListener(v -> acts.retry());
            other.setOnClickListener(v -> acts.model());
        }

        @Override
        void bind(Conversation.Item it) {
            text.setText(it.problem.message);
            text.setTextColor(it.waiting ? look.mute : look.bad);
            two.setVisibility(last ? VISIBLE : GONE);
            String t = it.problem.type;
            boolean account = t.equals("signed_out") || t.equals("key_rejected") || t.equals("no_credit") || t.equals("provider_refused");
            other.setVisibility(account && !chelus.standIn ? VISIBLE : GONE);
            count();
        }

        /** Counts down to when it's worth trying again. */
        private void count() {
            if (item == null || item.problem == null) return;
            long wait = (long) Math.ceil(item.problem.retryAt - System.currentTimeMillis() / 1000d);
            boolean ready = wait <= 0 && !item.waiting;
            again.setEnabled(ready);
            again.setAlpha(ready ? 1 : .6f);
            String says = item.waiting ? "Trying again" : "Try again";
            again.setText(wait <= 0 ? says : wait < 90 ? says + " in " + wait + " s" : says + " in " + (wait + 59) / 60 + " min");
            removeCallbacks(tick);
            if (wait > 0 && isAttachedToWindow()) postDelayed(tick, 1000);
        }

        private final Runnable tick = this::count;

        @Override
        protected void onAttachedToWindow() {
            super.onAttachedToWindow();
            count();
        }

        @Override
        protected void onDetachedFromWindow() {
            removeCallbacks(tick);
            super.onDetachedFromWindow();
        }
    }

    private final class Note extends Row {
        private final TextView text = look.prose("", 12, look.mute);

        Note() { addView(text); }

        @Override
        void bind(Conversation.Item it) { text.setText(it.text); }
    }
}
