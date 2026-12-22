package com.chelus;

import android.content.Context;
import android.graphics.drawable.ColorDrawable;
import android.text.Editable;
import android.text.InputType;
import android.text.TextWatcher;
import android.text.format.DateFormat;
import android.util.TypedValue;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.view.inputmethod.EditorInfo;
import android.view.inputmethod.InputMethodManager;
import android.widget.AbsListView;
import android.widget.BaseAdapter;
import android.widget.EditText;
import android.widget.FrameLayout;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.TextView;

import com.chelus.link.Chelus;
import com.chelus.ui.Look;

import java.util.ArrayList;
import java.util.Calendar;
import java.util.Date;
import java.util.List;

/** Past conversations, with a search through everything said in them. */
final class Drawer extends FrameLayout {

    private static final int WRAP = ViewGroup.LayoutParams.WRAP_CONTENT, FULL = ViewGroup.LayoutParams.MATCH_PARENT;

    private final Look look;
    private final Chelus chelus;
    private final View shade;
    private final LinearLayout panel;
    private final EditText find;
    private final TextView none;
    private final List<Chelus.Row> rows = new ArrayList<>();
    private final Rows list = new Rows();
    private boolean open;

    Drawer(Context c, Look look, Chelus chelus) {
        super(c);
        this.look = look;
        this.chelus = chelus;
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

        TextView title = look.title("Conversations", 22, look.title);
        title.setPadding(look.px(12), 0, look.px(12), look.px(8));
        panel.addView(title);

        LinearLayout search = new LinearLayout(c);
        search.setGravity(Gravity.CENTER_VERTICAL);
        search.setBackground(look.box(0, look.rule, 9));
        search.setPadding(look.px(10), 0, look.px(10), 0);
        ImageView glass = new ImageView(c);
        glass.setImageResource(R.drawable.ic_search);
        glass.setImageTintList(android.content.res.ColorStateList.valueOf(look.mute));
        search.addView(glass, new LinearLayout.LayoutParams(look.px(17), look.px(17)));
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

        FrameLayout middle = new FrameLayout(c);
        ListView view = new ListView(c);
        view.setDivider(new ColorDrawable(0));
        view.setDividerHeight(look.px(1));
        view.setSelector(new ColorDrawable(0));
        view.setVerticalScrollBarEnabled(false);
        view.setAdapter(list);
        view.setOnItemClickListener((p, v, i, id) -> {
            chelus.openChat(rows.get(i).id);
            close();
        });
        middle.addView(view, new LayoutParams(FULL, FULL));
        none = look.prose("", 13, look.mute);
        none.setPadding(look.px(12), look.px(8), look.px(12), 0);
        middle.addView(none, new LayoutParams(FULL, WRAP));
        view.setEmptyView(none);
        panel.addView(middle, new LinearLayout.LayoutParams(FULL, 0, 1));

        TextView fresh = look.mainButton("New conversation");
        fresh.setOnClickListener(v -> {
            chelus.newChat();
            close();
        });
        LinearLayout.LayoutParams fl = new LinearLayout.LayoutParams(FULL, look.px(44));
        fl.setMargins(look.px(4), look.px(4), look.px(4), 0);
        panel.addView(fresh, fl);
    }

    private final Runnable searchNow = this::load;

    boolean isOpen() { return open; }

    void open() {
        if (open) return;
        open = true;
        if (find.length() > 0) find.setText("");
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

    /** Conversations can start asking or finish while the drawer is up. */
    void refresh() { if (open) list.notifyDataSetChanged(); }

    private void load() {
        String q = find.getText().toString().trim();
        chelus.chats(q, got -> {
            rows.clear();
            rows.addAll(got);
            none.setText(q.isEmpty() ? "Nothing here yet." : "Nobody said \u201c" + q + "\u201d.");
            list.notifyDataSetChanged();
        });
    }

    private final class Rows extends BaseAdapter {
        @Override public int getCount() { return rows.size(); }
        @Override public Object getItem(int i) { return rows.get(i); }
        @Override public long getItemId(int i) { return rows.get(i).id; }

        @Override
        public View getView(int i, View old, ViewGroup parent) {
            LinearLayout row = (LinearLayout) old;
            if (row == null) {
                row = new LinearLayout(getContext());
                row.setOrientation(LinearLayout.VERTICAL);
                row.setGravity(Gravity.CENTER_VERTICAL);
                row.setMinimumHeight(look.px(50));
                row.setPadding(look.px(12), look.px(8), look.px(12), look.px(8));
                row.setLayoutParams(new AbsListView.LayoutParams(FULL, WRAP));
                TextView t = look.text("", 14, look.ink), u = look.text("", 12, look.mute);
                t.setSingleLine();
                t.setEllipsize(android.text.TextUtils.TruncateAt.END);
                u.setSingleLine();
                u.setEllipsize(android.text.TextUtils.TruncateAt.END);
                u.setPadding(0, look.px(3), 0, 0);
                row.addView(t);
                row.addView(u);
            }
            Chelus.Row r = rows.get(i);
            boolean here = r.id == chelus.open.id, asks = chelus.asking(r.id);
            row.setBackground(look.press(look.box(here ? look.soft : 0, 0, 8), look.bg));
            ((TextView) row.getChildAt(0)).setText(r.title);
            TextView under = (TextView) row.getChildAt(1);
            under.setText(asks ? "Needs an OK" : chelus.busy(r.id) ? "Working"
                    : r.snippet.isEmpty() ? when(getContext(), r.updated) : r.snippet);
            under.setTextColor(asks ? look.bad : look.mute);
            return row;
        }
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
