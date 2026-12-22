package com.chelus.link;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

import org.json.JSONException;
import org.json.JSONObject;
import org.junit.Test;

import java.util.Arrays;

public class ModelsTest {

    private static Chelus.Model using(String provider, String name, String reasoning) throws JSONException {
        return Chelus.Model.from(new JSONObject().put("provider", provider).put("model", name).put("reasoning", reasoning).put("ready", true));
    }

    private static final String LIST = "{'models':[{'id':'gpt-6-luna','name':'GPT-6 Luna','reasoning':['off','low','xhigh']},"
            + "{'id':'plain','reasoning':[]},{'name':'no id'},7]}";

    @Test
    public void aListKeepsWhatEachModelCanDo() throws JSONException {
        Models m = new Models("codex", new JSONObject(LIST));
        assertEquals(2, m.all.size());
        assertEquals(Arrays.asList("off", "low", "xhigh"), m.levels("gpt-6-luna"));
        assertTrue(m.levels("plain").isEmpty());
        assertTrue(m.levels("never heard of").isEmpty());
        assertEquals("plain", m.all.get(1).name);
        assertTrue(new Models("codex", new JSONObject()).all.isEmpty());
    }

    @Test
    public void theLabelSaysTheModelAndItsReasoning() throws JSONException {
        Models list = new Models("codex", new JSONObject(LIST));
        assertEquals("gpt-6-luna \u00b7 Medium", Models.label(using("codex", "gpt-6-luna", "medium"), null));
        assertEquals("GPT-6 Luna \u00b7 Extra high", Models.label(using("codex", "gpt-6-luna", "xhigh"), list));
        assertEquals("GPT-6 Luna \u00b7 Automatic", Models.label(using("codex", "gpt-6-luna", "off"), list));
        assertEquals("deepseek-flash \u00b7 Off", Models.label(using("deepseek", "deepseek-flash", "off"), null));
        // Reasoning can't be chosen here, so it isn't mentioned.
        assertEquals("small-3b", Models.label(using("openai", "maker/small-3b", "high"), null));
        assertEquals("", Models.label(new Chelus.Model(), null));
    }
}
