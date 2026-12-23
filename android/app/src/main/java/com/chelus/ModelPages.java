package com.chelus;

import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.text.InputType;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.Toast;

import com.chelus.link.Chelus;
import com.chelus.link.Models;
import com.chelus.link.Services;
import com.chelus.ui.Prose;

import org.json.JSONObject;

import java.util.ArrayList;
import java.util.List;
import java.util.Locale;

/**
 * Where Chelus gets its thinking from: an API key for one of the services it knows, a ChatGPT
 * sign-in or an address, and which model. A key is typed here, sent down the pipe and forgotten; it
 * is never kept or logged by the app.
 */
final class ModelPages {

    /** More rows than this help nobody, and slow phones draw them slowly. The search has the rest. */
    private static final int SHOWN = 80;
    private static final int SEARCH_FROM = 12;
    private static final int SECRET = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD;
    private static final int ADDRESS = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI;
    private static final int NAME = InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS;

    private final Context c;
    private final Chelus chelus;
    private final Shelf shelf;

    private final Shelf.Page home = this::home;
    private final Shelf.Page signIn = this::signInPage;
    private String signInError = "";
    /** What the sign-in page last showed, so it is only redrawn when that changes. */
    private String shown = "";
    /** As last listed, so that coming back to the page doesn't show it empty first. */
    private List<Services.One> services = new ArrayList<>();

    ModelPages(Context c, Chelus chelus, Shelf shelf) {
        this.c = c;
        this.chelus = chelus;
        this.shelf = shelf;
    }

    /** The first of these pages, for the sidebar's shelf. */
    Shelf.Page home() { return home; }

    /** Straight to the list of models of the service in use. */
    Shelf.Page list() { return this::models; }

    /** Something changed on Chelus's side. */
    void changed() {
        if (!shown.equals(state())) {
            shelf.redraw(signIn);
            shelf.redraw(home);
        }
    }

    private String state() {
        Chelus.SignIn s = chelus.signIn;
        return chelus.connected + " " + chelus.model.ready + " " + chelus.model.provider + " " + chelus.model.name + " "
                + (s == null ? "" : s.code + s.state) + signInError;
    }

    private void home(Shelf on) {
        shown = state();
        if (!chelus.connected) {
            on.note(chelus.lost ? "Chelus isn't running." : "Chelus is still starting.");
            return;
        }
        Chelus.Model m = chelus.model;
        if (m.ready) {
            on.heading(m.name, "Through " + m.service + (m.reasoning.isEmpty() ? ""
                    : ", reasoning " + Models.level(m.provider, m.reasoning).toLowerCase(Locale.ROOT)));
            on.button("Choose model or reasoning", () -> on.push("Model", this::models));
        } else {
            on.note("No model yet. Chelus needs one to answer.");
        }
        on.heading(m.ready ? "Use another service" : "Pick who runs it", "");
        LinearLayout rows = on.slot();
        draw(on, rows);
        int ticket = on.ticket();
        chelus.call("provider.list", new JSONObject(), (r, p) -> {
            if (on.stale(ticket)) return;
            if (r == null) {
                on.say(rows, p.message);
                return;
            }
            services = Services.from(r);
            draw(on, rows);
        });
        if (m.ready && m.provider.equals("codex")) {
            on.button("Sign out of ChatGPT", () -> chelus.call("signin.out", new JSONObject(), (r, p) -> {
                if (p != null) toast(p.message);
                shelf.redraw(home);
            }));
        }
    }

    private void draw(Shelf on, LinearLayout rows) {
        on.into(rows, () -> {
            for (Services.One s : services) on.row(0, s.name, s.under(), () -> on.push(s.name, service(s)));
        });
    }

    /** What a tap on a service opens. */
    private Shelf.Page service(Services.One s) {
        if (!s.kind.equals("signin")) return keyPage(s);
        if (s.ready && !s.active) return useOrRenew(s);
        if (chelus.signIn == null || !chelus.signIn.waiting()) askForCode();
        return signIn;
    }

    /** Signed in from before, while another service is in use. */
    private Shelf.Page useOrRenew(Services.One s) {
        return on -> {
            on.note("You're signed in already.");
            LinearLayout under = on.slot();
            on.mainButton("Use " + s.name, () -> use(on, s, under));
            on.button("Sign in again", () -> {
                askForCode();
                on.swap(s.name, signIn);
            });
        };
    }

    private void use(Shelf on, Services.One s, LinearLayout under) {
        int ticket = on.ticket();
        chelus.call("provider.use", Chelus.json("provider", s.id), (r, p) -> {
            if (on.stale(ticket)) return;
            if (r == null) on.say(under, p.message);
            else settled(on);
        });
    }

    private void settled(Shelf on) {
        toast("Using " + chelus.model.name);
        // From the first run there is nothing to go back to but the chat.
        on.close();
    }

    // ---- ChatGPT

    private void askForCode() {
        signInError = "";
        chelus.signIn = null;
        chelus.signIn((r, p) -> {
            if (p != null) signInError = p.message;
            shelf.redraw(signIn);
        });
    }

    private void signInPage(Shelf on) {
        shown = state();
        Chelus.SignIn s = chelus.signIn;
        if (s == null) {
            if (signInError.isEmpty()) on.note("Asking for a code\u2026");
            else {
                on.note(signInError);
                on.button("Try again", () -> {
                    askForCode();
                    on.swap("Sign in", signIn);
                });
            }
            return;
        }
        if (s.waiting()) {
            on.note("Open the page, sign in to ChatGPT and type this code there. Then come back here.");
            on.card(s.code);
            on.button("Copy the code and open the page", () -> {
                Prose.copy(c, s.code);
                try {
                    c.startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(s.url)));
                } catch (ActivityNotFoundException e) {
                    toast("This phone has no browser. Open the address below somewhere else.");
                }
            });
            on.plain(s.url, true);
            on.note("Waiting for you. The code is good for 15 minutes.");
            on.button("Cancel", () -> {
                chelus.cancelSignIn();
                on.back();
            });
        } else if (s.state.equals("done")) {
            on.note("Signed in. Chelus will use " + chelus.model.name + ".");
            on.button("Start chatting", on::close);
        } else {
            on.note(!s.problem.isEmpty() ? s.problem : s.state.equals("expired") ? "The code ran out." : "The sign-in was cancelled.");
            on.button("Try again", () -> {
                askForCode();
                on.swap("Sign in", signIn);
            });
        }
    }

    // ---- With a key

    private Shelf.Page keyPage(Services.One s) {
        boolean own = s.kind.equals("address");
        return on -> {
            LinearLayout top = on.slot();
            if (s.ready && !s.active) {
                on.into(top, () -> {
                    on.note("Its key is saved already.");
                    LinearLayout under = on.slot();
                    on.mainButton("Use " + s.name, () -> use(on, s, under));
                    on.heading("Or with a new key", "");
                });
            }
            EditText address = own ? on.field("Address, like https://example.com/v1", s.address, ADDRESS) : null;
            EditText key = on.field(own ? "API key, if it wants one" : "API key", "", SECRET);
            LinearLayout under = on.slot();
            on.mainButton("Check the key", () -> {
                String k = key.getText().toString().trim(), at = own ? address.getText().toString().trim() : "";
                if (own ? at.isEmpty() : k.isEmpty()) {
                    on.say(under, own ? "Type the address first." : "Paste a key first.");
                    return;
                }
                on.say(under, "Checking\u2026");
                JSONObject form = Chelus.json("provider", s.id, "key", k);
                if (own) Chelus.put(form, "base_url", at);
                int ticket = on.ticket();
                chelus.call("key.check", form, (r, p) -> {
                    if (on.stale(ticket)) return;
                    if (r == null) {
                        on.say(under, p.message);
                        return;
                    }
                    on.say(under, "");
                    on.hideKeyboard();
                    String went = r.optBoolean("checked") ? "The key works. Pick a model."
                            : "This service can't check a key for free, so your first message will. Pick a model.";
                    Models list = new Models(s.id, r.optJSONArray("list"));
                    on.push("Pick a model", next -> pick(next, list, "", went, (id, no) -> save(next, form, id, no)));
                });
            });
            if (!s.keyPage.isEmpty()) on.button("Get a key", () -> browse(s.keyPage));
            on.note("The key stays on this phone, in Chelus's own files, and goes only to "
                    + (own ? "that address." : s.name + "."));
        };
    }

    private void save(Shelf on, JSONObject form, String model, No no) {
        int ticket = on.ticket();
        Chelus.put(form, "model", model);
        chelus.call("key.save", form, (r, p) -> {
            if (on.stale(ticket)) return;
            if (r == null) no.because(p.message);
            else settled(on);
        });
    }

    // ---- Which model

    private interface No {
        void because(String message);
    }

    private interface Picked {
        void model(String id, No no);
    }

    private void models(Shelf on) {
        on.note("Asking for the list\u2026");
        int ticket = on.ticket();
        chelus.listModels((r, p) -> {
            if (on.stale(ticket)) return;
            on.clear();
            if (r == null) on.note(p.message);
            else listed(on);
        });
    }

    private void listed(Shelf on) {
        Models offered = chelus.offered();
        if (offered == null) return;
        Chelus.Model now = chelus.model;
        List<String> levels = offered.levels(now.name);
        if (!levels.isEmpty()) {
            on.heading("Reasoning", "Counts from the next message.");
            for (String level : levels) {
                on.row(0, dot(level.equals(now.reasoning)) + Models.level(now.provider, level), "", () -> set(on, null, level));
            }
        }
        on.heading("Model", "");
        pick(on, offered, now.name, "", (id, no) -> set(on, id, null));
    }

    /** The list, with a search when it's long, and a way to type a name that isn't in it. */
    private void pick(Shelf on, Models list, String now, String says, Picked to) {
        if (!says.isEmpty()) on.note(says);
        LinearLayout under = on.slot();
        No no = why -> on.say(under, why);
        boolean few = list.all.size() < SEARCH_FROM;
        EditText find = on.field(list.all.isEmpty() ? "Name of the model" : few ? "Or type a name" : "Search " + list.all.size() + " models", "", NAME);
        LinearLayout rows = on.slot();
        Runnable draw = () -> on.into(rows, () -> {
            String q = find.getText().toString().trim();
            List<Models.One> hits = list.like(q);
            boolean exact = false;
            for (int i = 0; i < hits.size(); i++) {
                Models.One m = hits.get(i);
                exact |= m.id.equals(q);
                if (i < SHOWN) on.row(0, dot(m.id.equals(now)) + m.name, m.name.equals(m.id) ? "" : m.id, () -> to.model(m.id, no));
            }
            if (hits.size() > SHOWN) on.note("And " + (hits.size() - SHOWN) + " more. Type to narrow it down.");
            // Services take names they don't list, such as one that came out today.
            if (!q.isEmpty() && !exact && q.indexOf(' ') < 0) on.button("Use \u201c" + q + "\u201d", () -> to.model(q, no));
        });
        on.typed(find, draw);
        draw.run();
    }

    private static String dot(boolean on) { return on ? "\u25cf  " : "\u25cb  "; }

    private void set(Shelf on, String model, String reasoning) {
        chelus.choose(model, reasoning, (r, p) -> {
            if (p != null) toast(p.message);
            else on.swap("Model", this::listed);
        });
    }

    private void browse(String url) {
        try {
            c.startActivity(new Intent(Intent.ACTION_VIEW, Uri.parse(url)));
        } catch (ActivityNotFoundException e) {
            toast("This phone has no browser. The page is " + url);
        }
    }

    private void toast(String words) { Toast.makeText(c, words, Toast.LENGTH_SHORT).show(); }
}
