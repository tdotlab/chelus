package com.chelus.ui;

import android.content.Context;
import android.content.Intent;
import android.graphics.Typeface;
import android.net.Uri;
import android.text.Spannable;
import android.text.SpannableStringBuilder;
import android.text.TextPaint;
import android.text.method.LinkMovementMethod;
import android.text.style.BackgroundColorSpan;
import android.text.style.ClickableSpan;
import android.text.style.RelativeSizeSpan;
import android.text.style.StyleSpan;
import android.text.style.TypefaceSpan;
import android.view.View;
import android.view.ViewGroup;
import android.widget.HorizontalScrollView;
import android.widget.LinearLayout;
import android.widget.TextView;
import android.widget.Toast;

import java.util.List;

/** Chelus's words on screen. Keeps the views it has while a reply grows, so streaming is cheap. */
public final class Prose extends LinearLayout {

    private final Look look;

    public Prose(Context c, Look look) {
        super(c);
        this.look = look;
        setOrientation(VERTICAL);
    }

    public void show(String markdown) {
        List<Markdown.Part> parts = Markdown.parts(markdown);
        for (int i = 0; i < parts.size(); i++) {
            Markdown.Part p = parts.get(i);
            String key = p.block + "/" + p.depth + "/" + p.mark + "/" + p.text;
            View old = i < getChildCount() ? getChildAt(i) : null;
            if (old != null && key.equals(old.getTag())) continue;
            TextView into = old == null ? null : reuse(old, p);
            if (into == null) {
                View made = make(p);
                if (old != null) removeViewAt(i);
                addView(made, i, gap(p, i));
                made.setTag(key);
            } else {
                fill(into, p);
                old.setTag(key);
            }
        }
        while (getChildCount() > parts.size()) removeViewAt(getChildCount() - 1);
    }

    private LayoutParams gap(Markdown.Part p, int i) {
        LayoutParams l = new LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT);
        l.topMargin = i == 0 ? 0 : look.px(p.block == Markdown.Block.ITEM ? 4 : p.block == Markdown.Block.HEADING ? 12 : 8);
        return l;
    }

    /** The text view inside a row that can take this part as it is, or null to build a new one. */
    private TextView reuse(View old, Markdown.Part p) {
        String key = String.valueOf(old.getTag());
        if (!key.startsWith(p.block + "/" + p.depth + "/" + p.mark + "/")) return null;
        switch (p.block) {
            case TEXT: return (TextView) old;
            case CODE: case TABLE: return (TextView) ((ViewGroup) old).getChildAt(0);
            case ITEM: return (TextView) ((ViewGroup) old).getChildAt(1);
            default: return null;
        }
    }

    private View make(Markdown.Part p) {
        switch (p.block) {
            case CODE: case TABLE: {
                TextView t = look.mono("", 12, look.ink);
                t.setPadding(look.px(10), look.px(7), look.px(10), look.px(7));
                fill(t, p);
                HorizontalScrollView s = new HorizontalScrollView(getContext());
                s.setHorizontalScrollBarEnabled(false);
                s.setBackground(look.box(look.soft, 0, 8));
                s.addView(t);
                t.setOnLongClickListener(v -> {
                    copy(getContext(), t.getText());
                    return true;
                });
                return s;
            }
            case ITEM: {
                LinearLayout row = new LinearLayout(getContext());
                row.setPadding(look.px(4 + 16 * p.depth), 0, 0, 0);
                TextView mark = look.prose(p.mark, 15, look.mute);
                mark.setMinWidth(look.px(p.mark.length() > 2 ? 26 : 18));
                row.addView(mark);
                TextView t = look.prose("", 15, look.ink);
                fill(t, p);
                row.addView(t, new LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
                return row;
            }
            case RULE: {
                View v = new View(getContext());
                v.setBackgroundColor(look.rule);
                v.setMinimumHeight(Math.max(1, look.px(1)));
                return v;
            }
            case HEADING: {
                TextView t = look.prose("", p.depth <= 1 ? 17 : p.depth == 2 ? 16 : 15, look.ink);
                fill(t, p);
                t.setTypeface(Look.MEDIUM);
                return t;
            }
            case QUOTE: {
                TextView t = look.prose("", 15, look.mute);
                fill(t, p);
                t.setPadding(look.px(12), 0, 0, 0);
                return t;
            }
            default: {
                TextView t = look.prose("", 15, look.ink);
                fill(t, p);
                return t;
            }
        }
    }

    private void fill(TextView t, Markdown.Part p) {
        if (p.block == Markdown.Block.CODE || p.block == Markdown.Block.TABLE) {
            t.setText(p.text);
            return;
        }
        Markdown.Line line = Markdown.line(p.text);
        SpannableStringBuilder b = new SpannableStringBuilder(line.text);
        boolean links = false;
        for (Markdown.Span s : line.spans) {
            if (s.end <= s.start) continue;
            switch (s.style) {
                case BOLD: set(b, new StyleSpan(Typeface.BOLD), s); break;
                case ITALIC: set(b, new StyleSpan(Typeface.ITALIC), s); break;
                case CODE:
                    set(b, new TypefaceSpan("monospace"), s);
                    set(b, new RelativeSizeSpan(.88f), s);
                    set(b, new BackgroundColorSpan(look.soft), s);
                    break;
                case LINK: set(b, new Web(s.url), s); links = true; break;
            }
        }
        t.setText(b);
        if (links) {
            t.setMovementMethod(LinkMovementMethod.getInstance());
            t.setHighlightColor(0);
            t.setOnLongClickListener(v -> ((View) getParent()).performLongClick());
        } else if (t.getMovementMethod() != null) {
            t.setMovementMethod(null);
            t.setOnLongClickListener(null);
            t.setClickable(false);
            t.setLongClickable(false);
        }
    }

    private static void set(Spannable b, Object span, Markdown.Span s) {
        b.setSpan(span, s.start, s.end, Spannable.SPAN_EXCLUSIVE_EXCLUSIVE);
    }

    public static void copy(Context c, CharSequence text) {
        c.getSystemService(android.content.ClipboardManager.class)
                .setPrimaryClip(android.content.ClipData.newPlainText("Chelus", text));
        // Android 13 and later show their own notice.
        if (android.os.Build.VERSION.SDK_INT < 33) Toast.makeText(c, "Copied", Toast.LENGTH_SHORT).show();
    }

    private static final class Web extends ClickableSpan {
        private final String url;

        Web(String url) { this.url = url; }

        @Override
        public void onClick(View v) {
            try {
                v.getContext().startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)));
            } catch (Exception e) {
                Toast.makeText(v.getContext(), "No app here opens that link", Toast.LENGTH_SHORT).show();
            }
        }

        @Override
        public void updateDrawState(TextPaint p) { p.setUnderlineText(true); }
    }
}
