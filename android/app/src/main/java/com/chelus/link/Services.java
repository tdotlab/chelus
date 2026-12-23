package com.chelus.link;

import static com.chelus.link.Conversation.text;

import org.json.JSONArray;
import org.json.JSONObject;

import java.util.ArrayList;
import java.util.List;

/** Who can run the model, as {@code provider.list} answers. A newer Chelus may know more of them. */
public final class Services {

    public static final class One {
        public final String id, name, note;
        /** What a tap leads to: "key", "signin" or "address". */
        public final String kind;
        /** The page where a person gets a key, or "". */
        public final String keyPage;
        /** The address the person gave, or "". */
        public final String address;
        /** Its key or sign-in is saved. */
        public final boolean ready;
        /** Chelus is set to use it. */
        public final boolean active;

        One(JSONObject o) {
            id = text(o, "id");
            name = text(o, "name").isEmpty() ? id : text(o, "name");
            note = text(o, "note");
            kind = text(o, "kind");
            String page = text(o, "key_url");
            keyPage = page.startsWith("https://") ? page : "";
            address = text(o, "base_url");
            ready = o.optBoolean("ready");
            active = o.optBoolean("active");
        }

        /** What stands under its name. */
        public String under() {
            if (active && ready) return "In use";
            if (!ready) return note;
            return kind.equals("signin") ? "Signed in" : "Its key is saved";
        }
    }

    private Services() {}

    /** The ones this app knows how to set up, in Chelus's order. */
    public static List<One> from(JSONObject answer) {
        List<One> all = new ArrayList<>();
        JSONArray list = answer.optJSONArray("providers");
        for (int i = 0; list != null && i < list.length(); i++) {
            JSONObject o = list.optJSONObject(i);
            if (o == null || text(o, "id").isEmpty()) continue;
            One one = new One(o);
            if (one.kind.equals("key") || one.kind.equals("signin") || one.kind.equals("address")) all.add(one);
        }
        return all;
    }
}
