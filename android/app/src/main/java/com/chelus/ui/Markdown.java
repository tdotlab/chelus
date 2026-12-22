package com.chelus.ui;

import java.util.ArrayList;
import java.util.List;

/**
 * The bit of Markdown models actually write: paragraphs, headings, lists, code, quotes, tables,
 * bold, italic, inline code and links. Works on half-written text, since replies arrive in pieces.
 * No Android in here; {@link Prose} turns the result into views.
 */
public final class Markdown {

    public enum Block { TEXT, HEADING, ITEM, QUOTE, CODE, TABLE, RULE }

    public static final class Part {
        public final Block block;
        public final String text;
        /** ITEM: the bullet or number. */
        public final String mark;
        /** ITEM: how deep it is nested, from 0. */
        public final int depth;

        Part(Block block, String text, String mark, int depth) {
            this.block = block;
            this.text = text;
            this.mark = mark;
            this.depth = depth;
        }

        Part(Block block, String text) { this(block, text, "", 0); }
    }

    public enum Style { BOLD, ITALIC, CODE, LINK }

    public static final class Span {
        public final Style style;
        public final int start, end;
        public final String url;

        Span(Style style, int start, int end, String url) {
            this.style = style;
            this.start = start;
            this.end = end;
            this.url = url;
        }
    }

    /** Text with its marks taken out, and where they applied. */
    public static final class Line {
        public String text = "";
        public final List<Span> spans = new ArrayList<>();
    }

    private Markdown() {}

    public static List<Part> parts(String source) {
        List<Part> out = new ArrayList<>();
        String[] lines = source.replace("\r", "").split("\n", -1);
        StringBuilder para = new StringBuilder();
        for (int i = 0; i < lines.length; i++) {
            String line = lines[i], t = line.trim();
            if (t.startsWith("```") || t.startsWith("~~~")) {
                flush(out, para);
                String fence = t.substring(0, 3);
                StringBuilder code = new StringBuilder();
                for (i++; i < lines.length && !lines[i].trim().equals(fence); i++) {
                    if (code.length() > 0) code.append('\n');
                    code.append(lines[i]);
                }
                out.add(new Part(Block.CODE, code.toString()));
                continue;
            }
            if (t.isEmpty()) { flush(out, para); continue; }
            if (t.startsWith("|") && i + 1 < lines.length && divider(lines[i + 1])) {
                flush(out, para);
                List<String[]> rows = new ArrayList<>();
                rows.add(cells(t));
                for (i += 2; i < lines.length && lines[i].trim().startsWith("|"); i++) rows.add(cells(lines[i].trim()));
                i--;
                out.add(new Part(Block.TABLE, table(rows)));
                continue;
            }
            int hashes = 0;
            while (hashes < t.length() && t.charAt(hashes) == '#') hashes++;
            if (hashes > 0 && hashes < 7 && hashes < t.length() && t.charAt(hashes) == ' ') {
                flush(out, para);
                out.add(new Part(Block.HEADING, t.substring(hashes).trim(), "", hashes));
                continue;
            }
            if (t.matches("(-\\s?){3,}|(\\*\\s?){3,}|_{3,}")) {
                flush(out, para);
                out.add(new Part(Block.RULE, ""));
                continue;
            }
            if (t.startsWith("> ") || t.equals(">")) {
                flush(out, para);
                String q = t.substring(1).trim();
                Part last = out.isEmpty() ? null : out.get(out.size() - 1);
                if (last != null && last.block == Block.QUOTE && i > 0 && lines[i - 1].trim().startsWith(">")) {
                    out.set(out.size() - 1, new Part(Block.QUOTE, last.text + "\n" + q));
                } else out.add(new Part(Block.QUOTE, q));
                continue;
            }
            String mark = mark(t);
            if (mark != null) {
                flush(out, para);
                int spaces = 0;
                while (spaces < line.length() && (line.charAt(spaces) == ' ' || line.charAt(spaces) == '\t'))
                    spaces++;
                boolean bullet = !Character.isDigit(mark.charAt(0));
                out.add(new Part(Block.ITEM, t.substring(mark.length()).trim(), bullet ? "\u2022" : mark,
                        Math.min(3, spaces / 2)));
                continue;
            }
            // An indented line under a list item belongs to that item.
            Part last = out.isEmpty() ? null : out.get(out.size() - 1);
            if (para.length() == 0 && last != null && last.block == Block.ITEM && line.startsWith("  ")
                    && i > 0 && !lines[i - 1].trim().isEmpty()) {
                out.set(out.size() - 1, new Part(Block.ITEM, last.text + " " + t, last.mark, last.depth));
                continue;
            }
            if (para.length() > 0) para.append('\n');
            para.append(t);
        }
        flush(out, para);
        return out;
    }

    private static void flush(List<Part> out, StringBuilder para) {
        if (para.length() > 0) out.add(new Part(Block.TEXT, para.toString()));
        para.setLength(0);
    }

    /** "-", "*", "+" or "12." at the start of a list line, or null. */
    private static String mark(String t) {
        if (t.length() > 1 && "-*+".indexOf(t.charAt(0)) >= 0 && t.charAt(1) == ' ') return t.substring(0, 1);
        int n = 0;
        while (n < t.length() && n < 4 && Character.isDigit(t.charAt(n))) n++;
        if (n > 0 && n + 1 < t.length() && (t.charAt(n) == '.' || t.charAt(n) == ')') && t.charAt(n + 1) == ' ')
            return t.substring(0, n + 1);
        return null;
    }

    private static boolean divider(String line) {
        String t = line.trim();
        return t.startsWith("|") && t.contains("-") && t.matches("[|:\\-\\s]+");
    }

    private static String[] cells(String row) {
        String t = row.trim();
        if (t.startsWith("|")) t = t.substring(1);
        if (t.endsWith("|")) t = t.substring(0, t.length() - 1);
        String[] c = t.split("(?<!\\\\)\\|", -1);
        for (int i = 0; i < c.length; i++) c[i] = line(c[i].trim().replace("\\|", "|")).text;
        return c;
    }

    private static String table(List<String[]> rows) {
        int cols = 0;
        for (String[] r : rows) cols = Math.max(cols, r.length);
        int[] wide = new int[cols];
        for (String[] r : rows) for (int i = 0; i < r.length; i++) wide[i] = Math.max(wide[i], r[i].length());
        StringBuilder b = new StringBuilder();
        for (int n = 0; n < rows.size(); n++) {
            String[] r = rows.get(n);
            if (n > 0) b.append('\n');
            for (int i = 0; i < r.length; i++) {
                b.append(r[i]);
                if (i < r.length - 1) for (int k = r[i].length(); k < wide[i] + 2; k++) b.append(' ');
            }
        }
        return b.toString();
    }

    /** Takes the inline marks out of a stretch of text. */
    public static Line line(String s) {
        Line out = new Line();
        StringBuilder b = new StringBuilder();
        inline(s, 0, s.length(), b, out.spans);
        out.text = b.toString();
        return out;
    }

    private static void inline(String s, int from, int to, StringBuilder b, List<Span> spans) {
        int i = from;
        while (i < to) {
            char c = s.charAt(i);
            if (c == '\\' && i + 1 < to && "\\`*_[]()#|~>".indexOf(s.charAt(i + 1)) >= 0) {
                b.append(s.charAt(i + 1));
                i += 2;
                continue;
            }
            if (c == '`') {
                int n = 1;
                while (i + n < to && s.charAt(i + n) == '`') n++;
                int end = s.indexOf(s.substring(i, i + n), i + n);
                if (end > 0 && end < to) {
                    int at = b.length();
                    b.append(s.substring(i + n, end).trim());
                    spans.add(new Span(Style.CODE, at, b.length(), null));
                    i = end + n;
                    continue;
                }
            }
            if ((c == '*' || c == '_') && i + 1 < to) {
                boolean two = s.charAt(i + 1) == c;
                int n = two ? 2 : 1;
                // Stricter than the standard, so file patterns like old-*.apk keep their stars.
                boolean opens = i + n < to && !Character.isWhitespace(s.charAt(i + n))
                        && (i == from || Character.isWhitespace(s.charAt(i - 1)) || "(\"'[*_>/".indexOf(s.charAt(i - 1)) >= 0);
                int end = opens ? close(s, i + n, to, c, n) : -1;
                if (end > 0) {
                    int at = b.length();
                    inline(s, i + n, end, b, spans);
                    spans.add(new Span(two ? Style.BOLD : Style.ITALIC, at, b.length(), null));
                    i = end + n;
                    continue;
                }
            }
            if (c == '[') {
                int mid = s.indexOf("](", i);
                int end = mid < 0 ? -1 : s.indexOf(')', mid);
                if (mid > i && end > 0 && end < to && s.lastIndexOf('[', mid) == i) {
                    String url = s.substring(mid + 2, end).trim();
                    int at = b.length();
                    inline(s, i + 1, mid, b, spans);
                    if (web(url)) spans.add(new Span(Style.LINK, at, b.length(), url));
                    i = end + 1;
                    continue;
                }
            }
            if (c == 'h' && (s.startsWith("https://", i) || s.startsWith("http://", i))
                    && (i == from || !Character.isLetterOrDigit(s.charAt(i - 1)))) {
                int end = i;
                while (end < to && !Character.isWhitespace(s.charAt(end)) && "<>\"`".indexOf(s.charAt(end)) < 0) end++;
                while (end > i && ".,;:!?)*_'".indexOf(s.charAt(end - 1)) >= 0) end--;
                int at = b.length();
                b.append(s, i, end);
                spans.add(new Span(Style.LINK, at, b.length(), s.substring(i, end)));
                i = end;
                continue;
            }
            b.append(c);
            i++;
        }
    }

    private static int close(String s, int from, int to, char c, int n) {
        for (int i = from + 1; i + n <= to; i++) {
            if (s.charAt(i) == '`') {
                int skip = s.indexOf('`', i + 1);
                if (skip > 0 && skip < to) { i = skip; continue; }
            }
            if (s.charAt(i) != c || Character.isWhitespace(s.charAt(i - 1)) || s.charAt(i - 1) == '\\') continue;
            int run = 1;
            while (i + run < to && s.charAt(i + run) == c) run++;
            if (n == 1 && run == 2) { i++; continue; } // that is bold's mark, not ours
            if (run < n) continue;
            boolean ends = i + n >= to || !Character.isLetterOrDigit(s.charAt(i + n));
            if (ends) return run == 3 && n == 2 ? i + 1 : i;
        }
        return -1;
    }

    /** Only web and mail addresses become links. Anything else a model writes stays plain text. */
    static boolean web(String url) {
        String u = url.toLowerCase(java.util.Locale.ROOT);
        return u.startsWith("https://") || u.startsWith("http://") || u.startsWith("mailto:");
    }
}
