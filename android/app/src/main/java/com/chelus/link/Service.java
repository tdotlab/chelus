package com.chelus.link;

import static com.chelus.link.Conversation.text;

import org.json.JSONObject;

import java.util.Arrays;
import java.util.List;

/** Someone whose models Chelus can use, and what it takes to get in. */
public final class Service {

    /** What Chelus calls it in key.check and key.save. */
    public final String provider;
    public final String name;
    /** Where it answers. Empty means Chelus knows, or the person has to say: see {@link #own}. */
    public final String address;
    /** The page where a person makes a key, or "". */
    public final String keys;
    public final String about;
    /** Signs in with an account instead of a key. */
    public final boolean signIn;
    /** The person types the address. */
    public final boolean own;

    private Service(String provider, String name, String address, String keys, String about, boolean signIn, boolean own) {
        this.provider = provider;
        this.name = name;
        this.address = address;
        this.keys = keys;
        this.about = about;
        this.signIn = signIn;
        this.own = own;
    }

    /** The ones this Chelus can talk to. */
    public static List<Service> all() {
        return Arrays.asList(
                new Service("openai", "OpenRouter", "https://openrouter.ai/api/v1", "https://openrouter.ai/settings/keys",
                        "One key for models from nearly everyone", false, false),
                new Service("openai", "OpenAI", "https://api.openai.com/v1", "https://platform.openai.com/api-keys",
                        "An API key, billed by use", false, false),
                new Service("deepseek", "DeepSeek", "https://api.deepseek.com", "https://platform.deepseek.com/api_keys",
                        "An API key, billed by use", false, false),
                new Service("codex", "ChatGPT", "", "", "Your ChatGPT subscription, no key", true, false),
                new Service("openai", "Something else", "", "", "Any service that speaks OpenAI's language, by its address",
                        false, true));
    }

    /** The key.check or key.save request, without the model. */
    public JSONObject request(String key, String typed) {
        JSONObject o = Chelus.json("provider", provider, "key", key.trim());
        String at = own ? typed.trim() : address;
        if (!at.isEmpty()) Chelus.put(o, "base_url", at);
        return o;
    }

    /** What the person sees for the provider Chelus reports. */
    public static String nameOf(Chelus.Model m) {
        if (m == null) return "";
        for (Service s : all()) if (s.provider.equals(m.provider) && !s.provider.equals("openai")) return s.name;
        // "openai" covers every service with a key, and hello doesn't say which.
        return "";
    }

    /** One line of model.list. */
    public static final class Choice {
        public final String id, name;

        Choice(String id, String name) {
            this.id = id;
            this.name = name;
        }

        public static Choice from(JSONObject o) {
            String id = text(o, "id"), name = text(o, "name");
            return new Choice(id, name.isEmpty() ? id : name);
        }

        /** Every word of the search has to be somewhere in the name. */
        public boolean fits(String search) {
            String all = (id + " " + name).toLowerCase(java.util.Locale.ROOT);
            for (String w : search.toLowerCase(java.util.Locale.ROOT).trim().split("\\s+")) if (!all.contains(w)) return false;
            return true;
        }
    }
}
