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
    public void aLongListCanBeSearched() throws JSONException {
        Models m = new Models("openrouter", new JSONObject("{'l':[{'id':'anthropic/claude-x','name':'Anthropic: Claude X'},"
                + "{'id':'openai/gpt-x','name':'OpenAI: GPT X'},{'id':'openai/gpt-x-mini','name':'OpenAI: GPT X Mini'}]}").optJSONArray("l"));
        assertEquals(3, m.like("  ").size());
        assertEquals(2, m.like("gpt").size());
        assertEquals("openai/gpt-x-mini", m.like("Mini openai").get(0).id);
        assertEquals("anthropic/claude-x", m.like("anthropic/cl").get(0).id);
        assertTrue(m.like("nothing like it").isEmpty());
        assertTrue(new Models("custom", (org.json.JSONArray) null).like("x").isEmpty());
    }

    @Test
    public void theServicesComeFromChelusAndUnknownKindsStayOut() throws JSONException {
        java.util.List<Services.One> all = Services.from(new JSONObject("{'providers':["
                + "{'id':'openrouter','name':'OpenRouter','note':'One key','kind':'key','key_url':'https://openrouter.ai/settings/keys','ready':true},"
                + "{'id':'codex','name':'ChatGPT','note':'No key','kind':'signin','ready':true,'active':true},"
                + "{'id':'custom','name':'Another service','kind':'address','base_url':'https://a.example/v1','key_url':'javascript:x'},"
                + "{'id':'later','kind':'telepathy'},{'name':'no id','kind':'key'},3]}"));
        assertEquals(3, all.size());
        assertEquals("Its key is saved", all.get(0).under());
        assertEquals("In use", all.get(1).under());
        assertEquals("https://a.example/v1", all.get(2).address);
        assertEquals("", all.get(2).keyPage);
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
