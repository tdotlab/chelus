package com.chelus.term;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertNull;
import static org.junit.Assert.assertTrue;

import org.junit.Test;

import java.util.Arrays;
import java.util.Collections;
import java.util.List;

public class AboveTest {

    /** Just enough of a terminal to follow what {@link Above#print} uses. */
    private static final class Screen {
        final String[] row;
        final StringBuilder history = new StringBuilder();
        int r, c, bottom;

        Screen(int rows) {
            row = new String[rows];
            Arrays.fill(row, "");
            bottom = rows;
        }

        void feed(String s) {
            for (int i = 0; i < s.length(); i++) {
                char ch = s.charAt(i);
                if (ch == '\n') {
                    if (r == bottom - 1) {
                        history.append(row[0]).append('/');
                        System.arraycopy(row, 1, row, 0, bottom - 1);
                        row[bottom - 1] = "";
                    } else r++;
                } else if (ch == 27) {
                    int j = i + 2;
                    while (!Character.isLetter(s.charAt(j))) j++;
                    String[] p = s.substring(i + 2, j).split(";");
                    switch (s.charAt(j)) {
                        case 'H': r = Integer.parseInt(p[0]) - 1; c = Integer.parseInt(p[1]) - 1; break;
                        case 'L':
                            System.arraycopy(row, r, row, r + 1, row.length - r - 1);
                            row[r] = "";
                            break;
                        case 'r': bottom = p[0].isEmpty() ? row.length : Integer.parseInt(p[1]); r = c = 0; break;
                        case 'm': break;
                        default: throw new AssertionError(s.substring(i, j + 1));
                    }
                    i = j;
                } else {
                    row[r] += ch;
                    c++;
                }
            }
        }
    }

    @Test
    public void withRoomBelowThePromptMovesDown() {
        Screen s = new Screen(6);
        s.row[0] = "old";
        s.row[1] = "$ typed";
        s.feed(Above.print(Arrays.asList("one", "two"), 6, 1, 1, 7));
        assertEquals("[old, one, two, $ typed, , ]", Arrays.toString(s.row));
        assertEquals(3, s.r);
        assertEquals(7, s.c);
    }

    @Test
    public void atTheBottomOnlyWhatIsAboveScrolls() {
        Screen s = new Screen(4);
        for (int i = 0; i < 3; i++) s.row[i] = "l" + i;
        s.row[3] = "$ typed";
        s.feed(Above.print(Arrays.asList("one", "two"), 4, 3, 3, 7));
        assertEquals("[l2, one, two, $ typed]", Arrays.toString(s.row));
        assertEquals("l0/l1/", s.history.toString());
        assertEquals(3, s.r);
    }

    @Test
    public void reachingTheBottomOnTheWay() {
        Screen s = new Screen(4);
        s.row[0] = "l0";
        s.row[1] = "l1";
        s.row[2] = "$";
        s.feed(Above.print(Arrays.asList("a", "b", "c"), 4, 2, 2, 1));
        assertEquals("[a, b, c, $]", Arrays.toString(s.row));
        assertEquals("l0/l1/", s.history.toString());
    }

    @Test
    public void aWrappedPromptStaysInOnePiece() {
        Screen s = new Screen(5);
        for (int i = 0; i < 3; i++) s.row[i] = "l" + i;
        s.row[3] = "$ long";
        s.row[4] = "tail";
        s.feed(Above.print(Collections.singletonList("one"), 5, 3, 4, 4));
        assertEquals("[l1, l2, one, $ long, tail]", Arrays.toString(s.row));
    }

    @Test
    public void noRoomMeansNotNow() {
        assertNull(Above.print(Collections.singletonList("x"), 3, 1, 2, 0));
    }

    @Test
    public void rowsKeepColorAcrossTheCut() {
        List<String> r = Above.rows("\033[32mabcdef\033[0m", 3);
        assertEquals(Arrays.asList("\033[32mabc", "\033[32mdef\033[0m"), r);
        assertEquals(1, Above.rows("abc", 3).size());
        assertEquals("a       b", Above.rows("a\tb", 40).get(0));
    }

    @Test
    public void outputCannotSteerTheTerminal() {
        String nasty = "a\033]52;c;ZXZpbA==\007b\033[2Jc\033[1;1Hd\033]0;title\033\\e\033cf\u009bg\010h";
        String clean = Above.rows(nasty, 80).get(0);
        assertEquals("abcdefgh", clean);
        assertFalse(clean.contains("\033"));
        assertTrue(Above.rows("\033]52;never closed", 80).get(0).isEmpty());
    }

    @Test
    public void aProgressLineShowsItsLastState() {
        assertEquals("100%", Above.rows("10%\r50%\r100%", 80).get(0));
        assertEquals("100%", Above.rows("10%\r100%\r", 80).get(0));
    }
}
