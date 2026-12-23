package com.chelus.link;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.Collections;
import java.util.List;
import java.util.Locale;

/** The models on offer, as {@code model.list} answers, and how the app names them. */
public final class Models {

    public static final class One {
        public final String id, name;
        /** What it can do about reasoning. Empty when that can't be chosen. */
        public final List<String> levels;

        One(String id, String name, List<String> levels) {
            this.id = id;
            this.name = name;
            this.levels = levels;
        }
    }

    /** The service these came from: another one has other models. */
    public final String provider;
    public final List<One> all = new ArrayList<>();

    Models(String provider, JSONObject answer) { this(provider, answer.optJSONArray("models")); }

    /** Also takes the {@code list} of {@code key.check}. */
    public Models(String provider, JSONArray list) {
        this.provider = provider;
        for (int i = 0; list != null && i < list.length(); i++) {
            JSONObject m = list.optJSONObject(i);
            if (m == null || m.optString("id").isEmpty()) continue;
            List<String> levels = new ArrayList<>();
            JSONArray r = m.optJSONArray("reasoning");
            for (int j = 0; r != null && j < r.length(); j++) levels.add(r.optString(j));
            all.add(new One(m.optString("id"), m.optString("name", m.optString("id")), levels));
        }
    }

    /**
     * The ones with every word of the search in their name or id. Services with many makers list
     * hundreds, so there has to be a way to get to one.
     */
    public List<One> like(String search) {
        String[] words = search.trim().toLowerCase(Locale.ROOT).split("\\s+");
        List<One> out = new ArrayList<>();
        for (One m : all) {
            String in = (m.name + " " + m.id).toLowerCase(Locale.ROOT);
            boolean has = true;
            for (String w : words) has &= in.contains(w);
            if (has) out.add(m);
        }
        return out;
    }

    private One find(String id) {
        for (One m : all) if (m.id.equals(id)) return m;
        return null;
    }

    public List<String> levels(String id) {
        One m = find(id);
        return m == null ? Collections.emptyList() : m.levels;
    }

    /** ChatGPT's models always think; there, "off" leaves it to the model how much. */
    public static String level(String provider, String level) {
        if (level.equals("off")) return provider.equals("codex") ? "Automatic" : "Off";
        if (level.equals("xhigh")) return "Extra high";
        return level.isEmpty() ? "" : level.substring(0, 1).toUpperCase(Locale.ROOT) + level.substring(1);
    }

    /** A model and its reasoning, short enough for the message box. {@code list} may be null. */
    public static String label(Chelus.Model m, Models list) {
        One one = list == null ? null : list.find(m.name);
        String name = one == null ? m.name : one.name;
        // "maker/model" is how services with many makers name them. The maker can go.
        name = name.substring(name.lastIndexOf('/') + 1);
        // For services where reasoning can't be chosen, the setting says nothing.
        boolean says = one != null ? !one.levels.isEmpty() : m.provider.equals("codex") || m.provider.equals("deepseek");
        return says && !m.reasoning.isEmpty() ? name + " \u00b7 " + level(m.provider, m.reasoning) : name;
    }
}
