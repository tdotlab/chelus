package com.chelus;

import static com.chelus.link.Chelus.json;
import static com.chelus.link.Chelus.put;

import android.content.ActivityNotFoundException;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.Toast;

import com.chelus.link.Chelus;
import com.chelus.link.Service;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.List;

/**
 * Which model does the thinking: pick a service, paste a key or sign in, pick a model. The same
 * pages serve the first run and every change after it. A key goes to Chelus and is not kept here.
 */
final class Brain {

    /** A service like OpenRouter lists hundreds. The search field finds the rest. */
    private static final int SHOWN = 60;

    private final Context c;
    private final Chelus chelus;
    private final Runnable done;

    Brain(Context c, Chelus chelus, Runnable done) {
        this.c = c;
        this.chelus = chelus;
        this.done = done;
    }

    Shelf.Page start() {
        return on -> {
            Chelus.Model m = chelus.model;
            if (m == null) {
                on.note(chelus.standIn ? "The stand-in has no model. It only plays scenes." : "Chelus isn't running.");
                return;
            }
            if (m.ready) {
                on.heading("In use", "");
                String of = Service.nameOf(m);
                on.row(R.drawable.ic_model, m.name, of.isEmpty() ? "Tap to pick another from the same service" : of,
                        () -> on.push("Model", models()));
                on.heading("Use another service", "");
            } else {
                on.note("Chelus needs a model to think with. Pick who runs it.");
            }
            for (Service s : Service.all())
                on.row(s.signIn ? R.drawable.ic_person : R.drawable.ic_key, s.name, s.about,
                        () -> on.push(s.name, s.signIn ? signIn() : key(s)));
        };
    }

    // ---- With a key

    private Shelf.Page key(Service s) {
        return on -> {
            EditText at = s.own ? on.field("Address, like https://example.com/v1", false) : null;
            EditText key = on.field("Paste the key", true);
            LinearLayout under = on.slot();
            on.mainButton("Check the key", () -> {
                String k = key.getText().toString().trim(), a = at == null ? "" : at.getText().toString().trim();
                if (k.isEmpty() || at != null && a.isEmpty()) {
                    on.say(under, at != null && a.isEmpty() ? "Type the address first." : "Paste the key first.", true);
                    return;
                }
                on.say(under, "Checking\u2026", false);
                int ticket = on.ticket();
                JSONObject ask = s.request(k, a);
                chelus.setUp("key.check", ask, (r, p) -> {
                    if (on.stale(ticket)) return;
                    if (r == null) {
                        on.say(under, p.message, true);
                        return;
                    }
                    on.say(under, "", false);
                    on.hideKeyboard();
                    List<Service.Choice> list = new ArrayList<>();
                    JSONArray names = r.optJSONArray("models");
                    for (int i = 0; names != null && i < names.length(); i++)
                        list.add(Service.Choice.from(json("id", names.optString(i))));
                    on.push("Pick a model", pick(list, r.optBoolean("checked")
                            ? "The key works." : "This service can't test a key for free, so your first message will.", null,
                            (id, no) -> save(on, ask, id, no)));
                });
            });
            if (!s.keys.isEmpty()) on.button("Get a key", () -> browse(s.keys));
            on.note("The key is saved on this phone, where only this app can read it. It goes to "
                    + (s.own ? "the address you type" : Uri.parse(s.address).getHost()) + " and nowhere else.");
        };
    }

    private void save(Shelf on, JSONObject ask, String model, Refused no) {
        JSONObject o = json("provider", ask.optString("provider"), "key", ask.optString("key"), "model", model);
        if (ask.has("base_url")) put(o, "base_url", ask.optString("base_url"));
        int ticket = on.ticket();
        chelus.setUp("key.save", o, (r, p) -> {
            if (on.stale(ticket)) return;
            if (r == null) no.because(p.message);
            else done.run();
        });
    }

    // ---- Models

    private interface Refused {
        void because(String message);
    }

    private interface Picked {
        void model(String id, Refused no);
    }

    /** The service in use says what it has. */
    private Shelf.Page models() {
        return on -> {
            on.note("Asking for the list\u2026");
            int ticket = on.ticket();
            chelus.setUp("model.list", new JSONObject(), (r, p) -> {
                if (on.stale(ticket)) return;
                if (r == null) {
                    on.clear();
                    on.note(p.message);
                    return;
                }
                List<Service.Choice> list = new ArrayList<>();
                List<String> levels = new ArrayList<>();
                String now = r.optString("current");
                JSONArray a = r.optJSONArray("models");
                for (int i = 0; a != null && i < a.length(); i++) {
                    JSONObject o = a.optJSONObject(i);
                    if (o == null) continue;
                    list.add(Service.Choice.from(o));
                    JSONArray l = o.optJSONArray("reasoning");
                    if (o.optString("id").equals(now)) for (int j = 0; l != null && j < l.length(); j++) levels.add(l.optString(j));
                }
                on.clear();
                if (!levels.isEmpty()) {
                    String how = r.optString("reasoning");
                    on.row(R.drawable.ic_skill, "How hard it thinks: " + how, "Harder is slower and uses more",
                            () -> on.push("How hard it thinks", hard(levels, how)));
                }
                pick(list, "", now, (id, no) -> set(on, json("model", id), no)).fill(on);
            });
        };
    }

    private Shelf.Page hard(List<String> levels, String now) {
        return on -> {
            LinearLayout under = on.slot();
            for (String l : levels) on.row(0, l.substring(0, 1).toUpperCase(java.util.Locale.ROOT) + l.substring(1),
                    l.equals(now) ? "In use" : "", () -> set(on, json("reasoning", l), why -> on.say(under, why, true)));
        };
    }

    private void set(Shelf on, JSONObject what, Refused no) {
        int ticket = on.ticket();
        chelus.setUp("model.set", what, (r, p) -> {
            if (on.stale(ticket)) return;
            if (r == null) no.because(p.message);
            else done.run();
        });
    }

    private Shelf.Page pick(List<Service.Choice> all, String says, String now, Picked to) {
        return on -> {
            if (!says.isEmpty()) on.note(says);
            LinearLayout under = on.slot();
            Refused no = why -> on.say(under, why, true);
            if (all.isEmpty()) {
                on.note("It didn't say which models it has, so type the name.");
                EditText name = on.field("Name of the model", false);
                on.mainButton("Use this model", () -> {
                    String n = name.getText().toString().trim();
                    if (n.isEmpty()) no.because("Type a name first.");
                    else to.model(n, no);
                });
                return;
            }
            EditText find = all.size() > 12 ? on.field("Search " + all.size() + " models", false) : null;
            LinearLayout list = on.slot();
            Runnable draw = () -> on.into(list, () -> {
                String q = find == null ? "" : find.getText().toString();
                int n = 0;
                for (Service.Choice m : all) {
                    if (!m.fits(q)) continue;
                    if (++n > SHOWN) continue;
                    String second = m.id.equals(now) ? "In use" : m.name.equals(m.id) ? "" : m.id;
                    on.row(R.drawable.ic_model, m.name, second, () -> to.model(m.id, no));
                }
                if (n == 0) on.note("No model with that in its name.");
                if (n > SHOWN) on.note("And " + (n - SHOWN) + " more. Search to narrow it down.");
            });
            draw.run();
            if (find != null) on.typed(find, draw);
        };
    }

    // ---- With an account

    private Shelf.Page signIn() {
        return on -> {
            on.note("Asking ChatGPT for a code\u2026");
            int ticket = on.ticket();
            chelus.setUp("signin.start", new JSONObject(), (r, p) -> {
                if (on.stale(ticket)) return;
                on.clear();
                if (r == null) {
                    on.note(p.message);
                    on.button("Try again", () -> on.swap("ChatGPT", signIn()));
                    return;
                }
                String code = r.optString("code"), url = r.optString("url");
                on.note("ChatGPT will ask for this code. It works for 15 minutes.");
                on.big(code);
                on.mainButton("Copy it and open ChatGPT", () -> {
                    c.getSystemService(ClipboardManager.class).setPrimaryClip(ClipData.newPlainText("Code", code));
                    browse(url);
                });
                on.note("Sign in there, paste the code, then come back. This page closes by itself.");
                chelus.onSignIn((state, why) -> {
                    if (on.stale(ticket)) return;
                    if (state.equals("done")) {
                        done.run();
                        return;
                    }
                    on.clear();
                    on.note(why != null ? why.message : state.equals("expired") ? "The code ran out." : "The sign-in was cancelled.");
                    on.button("Get a new code", () -> on.swap("ChatGPT", signIn()));
                });
            });
        };
    }

    private void browse(String url) {
        try {
            c.startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)));
        } catch (ActivityNotFoundException e) {
            Toast.makeText(c, "This phone has no browser. The page is " + url, Toast.LENGTH_LONG).show();
        }
    }
}
