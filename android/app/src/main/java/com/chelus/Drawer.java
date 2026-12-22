package com.chelus;

import android.content.Context;
import android.content.res.ColorStateList;
import android.text.Editable;
import android.text.InputType;
import android.text.TextUtils;
import android.text.TextWatcher;
import android.text.format.DateFormat;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import com.chelus.link.Chelus;
import com.chelus.ui.Look;

import java.util.ArrayList;
import java.util.Calendar;
import java.util.Date;
import java.util.List;

/**
 * The sidebar: who this is, the places Chelus has, and past conversations with a search through
 * everything said in them.
 */
final class Drawer extends FrameLayout {

    /** Where the sidebar can take you. CHELUS is the page behind the avatar. */
    enum Place {
        CHAT("Chat", R.drawable.ic_chat),
        TERMINAL("Terminal", R.drawable.ic_terminal),
        FILES("Files", R.drawable.ic_folder),
        MEMORY("Memory", R.drawable.ic_memory),
        NOTES("Notes", R.drawable.ic_note),
        SKILLS("Skills", R.drawable.ic_skill),
        JOBS("Jobs", R.drawable.ic_job),
        CHELUS("Chelus", 0);

        final String name;
        final int icon;

        Place(String name, int icon) {
            this.name = name;
            this.icon = icon;
        }
    }

    interface Acts {
        void go(Place place);
    }

    private static final int WRAP = ViewGroup.LayoutParams.WRAP_CONTENT, FULL = ViewGroup.LayoutParams.MATCH_PARENT;

    private final Look look;
    private final Chelus chelus;
    private final Acts acts;
    private final View shade;
    private final LinearLayout panel, places, rows;
    private final ScrollView scroll;
    private final TextView status, none;
    private final EditText find;
    private final List<Chelus.Row> found = new ArrayList<>();
    private boolean open;

    Drawer(Context c, Look look, Chelus chelus, Acts acts) {
        super(c);
        this.look = look;
        this.chelus = chelus;
        this.acts = acts;
        setVisibility(GONE);

        shade = new View(c);
        shade.setBackgroundColor(0x99000000);
        shade.setContentDescription("Close");
        shade.setOnClickListener(v -> close());
        addView(shade, new LayoutParams(FULL, FULL));

        panel = new LinearLayout(c);
        panel.setOrientation(LinearLayout.VERTICAL);
        panel.setBackgroundColor(look.bg);
        panel.setClickable(true);
        panel.setPadding(look.px(8), look.px(10), look.px(8), look.px(8));
        int wide = Math.min(look.px(300), getResources().getDisplayMetrics().widthPixels - look.px(56));
        addView(panel, new LayoutParams(wide, FULL, Gravity.LEFT));

        LinearLayout me = new LinearLayout(c);
        me.setGravity(Gravity.CENTER_VERTICAL);
        me.setPadding(look.px(8), look.px(4), look.px(8), look.px(10));
        me.setBackground(look.press(look.box(0, 0, 14), look.bg));
        me.setContentDescription("About Chelus");
        me.setOnClickListener(v -> go(Place.CHELUS));
        Look.role(me, "android.widget.Button");
        ImageView face = new ImageView(c);
        face.setImageBitmap(com.chelus.ui.Face.head(c));
        face.setBackground(look.box(0xFF000000, 0, 24));
        face.setForeground(look.box(0, look.ring, 24));
        face.setClipToOutline(true);
        face.setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        me.addView(face, new LinearLayout.LayoutParams(look.px(48), look.px(48)));
        LinearLayout words = new LinearLayout(c);
        words.setOrientation(LinearLayout.VERTICAL);
        words.setPadding(look.px(12), 0, 0, 0);
        words.addView(look.title("Chelus", 22, look.title));
        status = look.text("", 12, look.mute);
        words.addView(status, new LinearLayout.LayoutParams(FULL, WRAP));
        me.addView(words, new LinearLayout.LayoutParams(0, WRAP, 1));
        me.addView(icon(R.drawable.ic_right, look.mute), new LinearLayout.LayoutParams(look.px(16), look.px(16)));
        panel.addView(me, new LinearLayout.LayoutParams(FULL, WRAP));

        LinearLayout search = new LinearLayout(c);
        search.setGravity(Gravity.CENTER_VERTICAL);
        search.setBackground(look.box(look.card, look.rule, 20));
        search.setPadding(look.px(12), 0, look.px(12), 0);
        search.addView(icon(R.drawable.ic_search, look.mute), new LinearLayout.LayoutParams(look.px(17), look.px(17)));
        find = new EditText(c);
        find.setBackground(null);
        find.setHint("Search everything said");
        find.setHintTextColor(look.mute);
        find.setTextColor(look.ink);
        find.setTypeface(Look.SANS);
        find.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
        find.setInputType(InputType.TYPE_CLASS_TEXT);
        find.setImeOptions(EditorInfo.IME_ACTION_SEARCH | EditorInfo.IME_FLAG_NO_EXTRACT_UI);
        find.setPadding(look.px(8), 0, 0, 0);
        find.addTextChangedListener(new TextWatcher() {
            @Override public void beforeTextChanged(CharSequence s, int a, int b, int n) {}
            @Override public void onTextChanged(CharSequence s, int a, int b, int n) {}
            @Override public void afterTextChanged(Editable s) {
                removeCallbacks(searchNow);
                postDelayed(searchNow, 180);
            }
        });
        search.addView(find, new LinearLayout.LayoutParams(0, FULL, 1));
        LinearLayout.LayoutParams sl = new LinearLayout.LayoutParams(FULL, look.px(40));
        sl.setMargins(look.px(4), 0, look.px(4), look.px(6));
        panel.addView(search, sl);

        LinearLayout middle = new LinearLayout(c);
        middle.setOrientation(LinearLayout.VERTICAL);
        places = new LinearLayout(c);
        places.setOrientation(LinearLayout.VERTICAL);
        for (Place p : Place.values()) {
            if (p == Place.CHELUS) continue;
            places.addView(place(p), new LinearLayout.LayoutParams(FULL, WRAP));
        }
        View line = new View(c);
        line.setBackgroundColor(look.rule);
        LinearLayout.LayoutParams ll = new LinearLayout.LayoutParams(FULL, Math.max(1, look.px(1)));
        ll.setMargins(look.px(12), look.px(8), look.px(12), 0);
        places.addView(line, ll);
        middle.addView(places);
        TextView label = look.text("Conversations", 12, look.mute);
        label.setTypeface(Look.MEDIUM);
        label.setPadding(look.px(12), look.px(12), look.px(12), look.px(6));
        middle.addView(label);
        rows = new LinearLayout(c);
        rows.setOrientation(LinearLayout.VERTICAL);
        middle.addView(rows);
        none = look.prose("", 13, look.mute);
        none.setPadding(look.px(12), look.px(4), look.px(12), 0);
        middle.addView(none);
        scroll = new ScrollView(c);
        scroll.setVerticalScrollBarEnabled(false);
        scroll.addView(middle, new LayoutParams(FULL, WRAP));
        panel.addView(scroll, new LinearLayout.LayoutParams(FULL, 0, 1));

        TextView fresh = look.mainButton("New conversation");
        fresh.setOnClickListener(v -> {
            chelus.newChat();
            go(Place.CHAT);
        });
        LinearLayout.LayoutParams fl = new LinearLayout.LayoutParams(FULL, look.px(44));
        fl.setMargins(look.px(4), look.px(4), look.px(4), 0);
        panel.addView(fresh, fl);
    }

    private final Runnable searchNow = this::load;

    private ImageView icon(int res, int color) {
        ImageView v = new ImageView(getContext());
        v.setImageResource(res);
        v.setImageTintList(ColorStateList.valueOf(color));
        return v;
    }

    private View place(Place p) {
        LinearLayout row = new LinearLayout(getContext());
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setMinimumHeight(look.px(44));
        row.setPadding(look.px(14), 0, look.px(12), 0);
        row.setTag(p);
        row.addView(icon(p.icon, look.ink), new LinearLayout.LayoutParams(look.px(20), look.px(20)));
        TextView t = look.text(p.name, 15, look.ink);
        t.setPadding(look.px(14), 0, 0, 0);
        row.addView(t);
        row.setOnClickListener(v -> go(p));
        Look.role(row, "android.widget.Button");
        return row;
    }

    private void go(Place p) {
        close();
        acts.go(p);
    }

    boolean isOpen() { return open; }

    /** @param here the place that is on screen, which gets the maroon wash. */
    void open(Place here) {
        if (open) return;
        open = true;
        for (int i = 0; i < places.getChildCount(); i++) {
            View row = places.getChildAt(i);
            if (row.getTag() == null) continue;
            boolean on = row.getTag() == here;
            row.setBackground(look.press(look.box(on ? look.tint : 0, 0, 14), look.bg));
            row.setSelected(on);
        }
        if (find.length() > 0) find.setText("");
        places.setVisibility(VISIBLE);
        scroll.scrollTo(0, 0);
        load();
        setVisibility(VISIBLE);
        shade.setAlpha(0);
        shade.animate().alpha(1).setDuration(160).start();
        panel.setTranslationX(-look.px(300));
        panel.animate().translationX(0).setDuration(180).withEndAction(null).start();
    }

    void close() {
        if (!open) return;
        open = false;
        getContext().getSystemService(InputMethodManager.class).hideSoftInputFromWindow(getWindowToken(), 0);
        find.clearFocus();
        shade.animate().alpha(0).setDuration(140).start();
        panel.animate().translationX(-panel.getWidth()).setDuration(150)
                .withEndAction(() -> { if (!open) setVisibility(GONE); }).start();
    }

    void status(String now) { status.setText(now); }

    /** Conversations can start asking or finish while the drawer is up. */
    void refresh() {
        if (!open) return;
        for (int i = 0; i < found.size() && i < rows.getChildCount(); i++) dress((LinearLayout) rows.getChildAt(i), found.get(i));
    }

    private void load() {
        String q = find.getText().toString().trim();
        chelus.chats(q, got -> {
            // While searching, the hits go right under the field.
            places.setVisibility(q.isEmpty() ? VISIBLE : GONE);
            found.clear();
            found.addAll(got);
            rows.removeAllViews();
            for (Chelus.Row r : found) rows.addView(row(r));
            none.setText(q.isEmpty() ? "Nothing here yet." : "Nobody said \u201c" + q + "\u201d.");
            none.setVisibility(found.isEmpty() ? VISIBLE : GONE);
        });
    }

    private View row(Chelus.Row r) {
        LinearLayout row = new LinearLayout(getContext());
        row.setOrientation(LinearLayout.VERTICAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setMinimumHeight(look.px(50));
        row.setPadding(look.px(14), look.px(8), look.px(12), look.px(8));
        TextView t = look.text("", 14, look.ink), u = look.text("", 12, look.mute);
        t.setSingleLine();
        t.setEllipsize(TextUtils.TruncateAt.END);
        u.setSingleLine();
        u.setEllipsize(TextUtils.TruncateAt.END);
        u.setPadding(0, look.px(3), 0, 0);
        row.addView(t);
        row.addView(u);
        row.setOnClickListener(v -> {
            chelus.openChat(r.id);
            go(Place.CHAT);
        });
        Look.role(row, "android.widget.Button");
        dress(row, r);
        return row;
    }

    private void dress(LinearLayout row, Chelus.Row r) {
        boolean here = r.id == chelus.open.id, asks = chelus.asking(r.id);
        // A new background on every streamed word would cut the press ripple short.
        if (row.getTag() == null || (Boolean) row.getTag() != here) {
            row.setTag(here);
            row.setBackground(look.press(look.box(here ? look.soft : 0, 0, 14), look.bg));
        }
        ((TextView) row.getChildAt(0)).setText(r.title);
        TextView under = (TextView) row.getChildAt(1);
        under.setText(asks ? "Needs an OK" : chelus.busy(r.id) ? "Working"
                : r.snippet.isEmpty() ? when(getContext(), r.updated) : r.snippet);
        under.setTextColor(asks ? look.bad : look.mute);
    }

    /** "3:00 PM" today, then "Yesterday", "Friday" within the week, then "Dec 14". */
    static String when(Context c, double seconds) {
        Calendar then = Calendar.getInstance(), day = Calendar.getInstance();
        then.setTimeInMillis((long) (seconds * 1000));
        day.set(Calendar.HOUR_OF_DAY, 0);
        day.set(Calendar.MINUTE, 0);
        day.set(Calendar.SECOND, 0);
        day.set(Calendar.MILLISECOND, 0);
        Date d = then.getTime();
        if (!then.before(day)) return DateFormat.getTimeFormat(c).format(d);
        day.add(Calendar.DAY_OF_YEAR, -1);
        if (!then.before(day)) return "Yesterday";
        day.add(Calendar.DAY_OF_YEAR, -5);
        if (!then.before(day)) return DateFormat.format("EEEE", d).toString();
        return DateFormat.format(DateFormat.getBestDateTimePattern(java.util.Locale.getDefault(), "MMMd"), d).toString();
    }
}
