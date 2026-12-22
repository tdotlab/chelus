package com.chelus;

import android.content.ActivityNotFoundException;
import android.content.Context;
import android.content.Intent;
import android.net.Uri;
import android.text.InputType;
import android.widget.EditText;
import android.widget.Toast;

import com.chelus.link.Chelus;
import com.chelus.ui.Look;
import com.chelus.ui.Prose;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

/**
 * Where Chelus gets its thinking from: a ChatGPT sign-in or an API key, and which model. A key is
 * typed here, sent down the pipe and forgotten; it is never kept or logged by the app.
 */
final class ModelPages {

    private final Context c;
    private final Look look;
    private final Chelus chelus;
    private final Shelf shelf;

    private final Shelf.Page home = this::home;
    private final Shelf.Page signIn = this::signInPage;
    private final Shelf.Page keys = this::keyPage;
    private String signInError = "";
    /** What the sign-in page last showed, so it is only redrawn when that changes. */
    private String shown = "";

    private boolean compatible;
    private String key = "", address = "", model = "";
    /** A line under the key form: progress, or why it didn't work. */
    private String said = "";
    private JSONArray offered;
    private boolean busy;
    private EditText keyBox, addressBox, modelBox;

    ModelPages(Context c, Look look, Chelus chelus, Shelf shelf) {
        this.c = c;
        this.look = look;
        this.chelus = chelus;
        this.shelf = shelf;
    }

    /** The first of these pages, for the sidebar's shelf. */
    Shelf.Page home() { return home; }

    /** Something changed on Chelus's side. */
    void changed() {
        if (!shown.equals(state())) {
            shelf.redraw(signIn);
            shelf.redraw(home);
        }
    }

    private String state() {
        Chelus.SignIn s = chelus.signIn;
        return chelus.connected + " " + chelus.model.ready + " " + chelus.model.name + " "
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
            on.heading(m.name, "Through " + through(m.provider) + (m.reasoning.isEmpty() ? "" : ", reasoning " + m.reasoning));
            on.button("Choose model or reasoning", () -> on.push("Model", this::models));
        } else {
            on.note("No model yet. Chelus needs one to answer.");
        }
        on.heading("Connect", "");
        on.row(0, "ChatGPT", "Sign in with your account. No API key.", () -> {
            if (chelus.signIn == null || !chelus.signIn.waiting()) askForCode();
            on.push("Sign in", signIn);
        });
        on.row(0, "API key", "DeepSeek, or anything that speaks the OpenAI way.", () -> {
            said = "";
            offered = null;
            on.push("API key", keys);
        });
        if (m.ready && m.provider.equals("codex")) {
            on.button("Sign out of ChatGPT", () -> chelus.call("signin.out", new JSONObject(), (r, p) -> {
                if (p != null) toast(p.message);
                shelf.redraw(home);
            }));
        }
    }

    private static String through(String provider) {
        if (provider.equals("codex")) return "your ChatGPT account";
        if (provider.equals("deepseek")) return "DeepSeek";
        return "your own service";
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

    // ---- API keys

    private void keyPage(Shelf on) {
        on.row(0, (compatible ? "\u25cb  " : "\u25cf  ") + "DeepSeek", "", () -> pick(on, false));
        on.row(0, (compatible ? "\u25cf  " : "\u25cb  ") + "OpenAI-compatible", "", () -> pick(on, true));
        keyBox = on.field("API key", key, InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
        addressBox = modelBox = null;
        if (compatible) {
            addressBox = on.field("Address, https://api.openai.com/v1", address,
                    InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_URI);
            modelBox = on.field("Model name", model, InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        }
        on.button(busy ? "Checking\u2026" : "Check and save", () -> check(on));
        if (!said.isEmpty()) on.note(said);
        for (int i = 0; offered != null && i < offered.length() && i < 100; i++) {
            String name = offered.optString(i);
            on.row(0, name, "", () -> {
                keep();
                model = name;
                save(on);
            });
        }
    }

    private void keep() {
        if (keyBox != null) key = keyBox.getText().toString().trim();
        if (addressBox != null) address = addressBox.getText().toString().trim();
        if (modelBox != null) model = modelBox.getText().toString().trim();
    }

    private void pick(Shelf on, boolean other) {
        keep();
        compatible = other;
        offered = null;
        said = "";
        on.swap("API key", keys);
    }

    private JSONObject form() {
        JSONObject o = new JSONObject();
        try {
            o.put("provider", compatible ? "openai" : "deepseek");
            o.put("key", key);
            if (compatible && !address.isEmpty()) o.put("base_url", address);
            if (compatible && !model.isEmpty()) o.put("model", model);
        } catch (JSONException e) {
            throw new IllegalStateException(e);
        }
        return o;
    }

    private void check(Shelf on) {
        if (busy) return;
        keep();
        offered = null;
        if (key.isEmpty()) {
            said = "Paste a key first.";
            on.swap("API key", keys);
            return;
        }
        busy = true;
        said = "";
        on.swap("API key", keys);
        int ticket = on.ticket();
        chelus.call("key.check", form(), (r, p) -> {
            busy = false;
            if (on.stale(ticket)) return;
            if (r == null) {
                said = p.message;
                on.swap("API key", keys);
            } else if (compatible && model.isEmpty()) {
                offered = r.optJSONArray("models");
                said = offered == null || offered.length() == 0 ? "The key works. Type the model's name and save again."
                        : "The key works. Pick a model.";
                on.swap("API key", keys);
            } else {
                save(on);
            }
        });
    }

    private void save(Shelf on) {
        int ticket = on.ticket();
        chelus.call("key.save", form(), (r, p) -> {
            if (on.stale(ticket)) return;
            if (r == null) {
                said = p.message;
                on.swap("API key", keys);
                return;
            }
            key = said = "";
            offered = null;
            keyBox = null;
            toast("Saved. Using " + chelus.model.name + ".");
            on.back();
        });
    }

    // ---- Which model

    private void models(Shelf on) {
        on.note("Asking for the list\u2026");
        int ticket = on.ticket();
        chelus.call("model.list", new JSONObject(), (r, p) -> {
            if (on.stale(ticket)) return;
            on.clear();
            if (r == null) {
                on.note(p.message);
                return;
            }
            String current = r.optString("current"), effort = r.optString("reasoning");
            JSONArray list = r.optJSONArray("models");
            JSONArray levels = null;
            for (int i = 0; list != null && i < list.length(); i++) {
                JSONObject m = list.optJSONObject(i);
                if (m != null && m.optString("id").equals(current)) levels = m.optJSONArray("reasoning");
            }
            if (levels != null && levels.length() > 0) {
                on.heading("Reasoning", "Counts from the next message.");
                for (int i = 0; i < levels.length(); i++) {
                    String level = levels.optString(i);
                    on.row(0, (level.equals(effort) ? "\u25cf  " : "\u25cb  ") + level, "", () -> set(on, "reasoning", level));
                }
            }
            on.heading("Model", "");
            for (int i = 0; list != null && i < list.length() && i < 200; i++) {
                JSONObject m = list.optJSONObject(i);
                if (m == null) continue;
                String id = m.optString("id");
                on.row(0, (id.equals(current) ? "\u25cf  " : "\u25cb  ") + m.optString("name", id), "", () -> set(on, "model", id));
            }
        });
    }

    private void set(Shelf on, String what, String to) {
        JSONObject o = new JSONObject();
        try {
            o.put(what, to);
        } catch (JSONException e) {
            throw new IllegalStateException(e);
        }
        chelus.call("model.set", o, (r, p) -> {
            if (p != null) toast(p.message);
            else on.swap("Model", this::models);
        });
    }

    private void toast(String words) { Toast.makeText(c, words, Toast.LENGTH_SHORT).show(); }
}
