package com.chelus.ui;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

import java.util.List;

public class MarkdownTest {

    private static String shape(String s) {
        StringBuilder b = new StringBuilder();
        for (Markdown.Part p : Markdown.parts(s)) b.append(p.block).append(' ');
        return b.toString().trim();
    }

    private static String spans(String s) {
        Markdown.Line l = Markdown.line(s);
        StringBuilder b = new StringBuilder(l.text);
        for (Markdown.Span p : l.spans) b.append(" {").append(p.style).append(' ').append(l.text, p.start, p.end).append('}');
        return b.toString();
    }

    @Test
    public void blocks() {
        assertEquals("TEXT HEADING TEXT ITEM ITEM CODE TABLE QUOTE RULE TEXT", shape(
                "one\ntwo\n\n## Head\nbody\n- a\n- b\n```sh\nx\n\ny\n```\n| a | b |\n|---|---|\n| 1 | 2 |\n> q\n> r\n---\nend"));
        assertEquals("one\ntwo", Markdown.parts("one\ntwo").get(0).text);
        assertEquals("x\n\ny", Markdown.parts("```\nx\n\ny\n```").get(0).text);
    }

    @Test
    public void lists() {
        List<Markdown.Part> p = Markdown.parts("1. one\n   more\n2. two\n  - deep");
        assertEquals("one more", p.get(0).text);
        assertEquals("1.", p.get(0).mark);
        assertEquals("\u2022", p.get(2).mark);
        assertEquals(1, p.get(2).depth);
    }

    @Test
    public void tablesLineUp() {
        assertEquals("What    Size\nPhotos  1 GB", Markdown.parts("| What | Size |\n| --- | --- |\n| **Photos** | 1 GB |").get(0).text);
    }

    @Test
    public void inlineMarks() {
        assertEquals("a b c {BOLD b}", spans("a **b** c"));
        assertEquals("a b c {ITALIC b}", spans("a *b* c"));
        assertEquals("rm *.apk {CODE rm *.apk}", spans("`rm *.apk`"));
        assertEquals("b i {ITALIC i} {BOLD b i}", spans("**b *i***"));
        assertEquals("gnu {LINK gnu}", spans("[gnu](https://www.gnu.org)"));
        assertEquals("see https://a.b/c. {LINK https://a.b/c}", spans("see https://a.b/c."));
    }

    @Test
    public void thingsThatOnlyLookLikeMarks() {
        assertEquals("snake_case_name", spans("snake_case_name"));
        assertEquals("2 * 3 * 4", spans("2 * 3 * 4"));
        assertEquals("rm tenrex-*.apk lemux-*.apk", spans("rm tenrex-*.apk lemux-*.apk"));
        assertEquals("tap me", spans("[tap me](javascript:void)"));
        assertEquals("*", spans("\\*"));
    }

    @Test
    public void everyPrefixOfAReplyParses() {
        String s = "Hi **bold** and `code`\n\n1. a\n2. b\n\n```sh\nrm *\n```\n| a | b |\n| - | - |\n| 1 | [x](https://y.z) |\n\n> *q*";
        for (int i = 0; i <= s.length(); i++)
            for (Markdown.Part p : Markdown.parts(s.substring(0, i))) Markdown.line(p.text);
        assertTrue(Markdown.parts("").isEmpty());
    }
}
