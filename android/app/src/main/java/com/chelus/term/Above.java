package com.chelus.term;

import java.util.ArrayList;
import java.util.List;

/**
 * Prints lines above the line the cursor is on, so Chelus's commands can appear in a terminal
 * whose shell is waiting at its prompt, or even in the middle of something. The prompt and what is
 * typed at it stay as they are, only pushed down. Works in plain terminal escapes and knows nothing
 * of Android.
 */
public final class Above {

    private Above() {}

    /**
     * What to feed the terminal. Rows and columns count from 0; {@code promptRow} is where the
     * line under the cursor begins, which is higher up when it has wrapped. Null if there is no
     * room to print in, because what's being typed fills the screen.
     */
    static String print(List<String> lines, int rows, int promptRow, int cursorRow, int cursorCol) {
        if (promptRow < 2 && cursorRow == rows - 1) return null;
        StringBuilder b = new StringBuilder();
        for (String line : lines) {
            if (cursorRow < rows - 1) {
                // Room below: open an empty row where the prompt is, which moves the prompt down.
                b.append("\033[").append(promptRow + 1).append(";1H\033[L");
                b.append("\033[0m").append(line).append("\033[0m");
                promptRow++;
                cursorRow++;
            } else {
                // The cursor is on the last row: scroll only what is above the prompt.
                b.append("\033[1;").append(promptRow).append('r');
                b.append("\033[").append(promptRow).append(";1H\n");
                b.append("\033[0m").append(line).append("\033[0m\033[r");
            }
        }
        return b.append("\033[").append(cursorRow + 1).append(';').append(cursorCol + 1).append('H').toString();
    }

    /**
     * Cuts one line of a program's output into rows that fit, keeping its colors. Every other
     * escape is taken out: this text never went through the person's own shell, so it gets no say
     * over the cursor, the title or the clipboard.
     */
    static List<String> rows(String line, int columns) {
        // A progress bar rewrites its line over and over. Only the last version matters.
        int cr = line.lastIndexOf('\r', line.length() - 2);
        if (cr >= 0) line = line.substring(cr + 1);
        List<String> out = new ArrayList<>();
        StringBuilder row = new StringBuilder();
        String color = "";
        int wide = 0;
        for (int i = 0; i < line.length(); ) {
            int c = line.codePointAt(i);
            if (c == 27) {
                int end = escape(line, i);
                String e = line.substring(i, end);
                if (e.matches("\033\\[[0-9;:]*m")) {
                    row.append(e);
                    color = e.matches("\033\\[0*m") ? "" : color + e;
                }
                i = end;
                continue;
            }
            i += Character.charCount(c);
            boolean tab = c == '\t';
            if (!tab && (c < 32 || c == 127 || (c >= 128 && c < 160))) continue;
            int cells = tab ? 1 : width(c);
            if (wide + cells > columns) {
                out.add(row.toString());
                row = new StringBuilder(color);
                wide = 0;
            }
            if (tab) {
                do {
                    row.append(' ');
                    wide++;
                } while (wide % 8 != 0 && wide < columns);
            } else {
                row.appendCodePoint(c);
                wide += cells;
            }
        }
        out.add(row.toString());
        return out;
    }

    /** Where the escape sequence that starts at {@code i} ends. */
    private static int escape(String s, int i) {
        int n = s.length();
        if (i + 1 >= n) return n;
        char kind = s.charAt(i + 1);
        if (kind == '[') {
            int j = i + 2;
            while (j < n && s.charAt(j) >= 0x20 && s.charAt(j) < 0x40) j++;
            return Math.min(n, j + 1);
        }
        if (kind == ']' || kind == 'P' || kind == '_' || kind == '^' || kind == 'X') {
            for (int j = i + 2; j < n; j++) {
                if (s.charAt(j) == 7) return j + 1;
                if (s.charAt(j) == 27 && j + 1 < n && s.charAt(j + 1) == '\\') return j + 2;
            }
            return n;
        }
        return Math.min(n, i + 2);
    }

    private static int width(int c) {
        int type = Character.getType(c);
        if (type == Character.NON_SPACING_MARK || type == Character.ENCLOSING_MARK || type == Character.FORMAT) return 0;
        // East Asian wide characters and emoji take two cells.
        return c >= 0x1100 && (c <= 0x115f || (c >= 0x2e80 && c <= 0xa4cf) || (c >= 0xac00 && c <= 0xd7a3)
                || (c >= 0xf900 && c <= 0xfaff) || (c >= 0xfe30 && c <= 0xfe6f) || (c >= 0xff00 && c <= 0xff60)
                || (c >= 0x1f300 && c <= 0x1faff) || (c >= 0x20000 && c <= 0x3fffd)) ? 2 : 1;
    }
}
