package com.chelus.term;

import static org.junit.Assert.assertEquals;
import static org.junit.Assert.assertFalse;
import static org.junit.Assert.assertTrue;
import static org.junit.Assert.fail;

import org.junit.Rule;
import org.junit.Test;
import org.junit.rules.TemporaryFolder;

import java.io.ByteArrayInputStream;
import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.IOException;
import java.io.InputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.zip.ZipEntry;
import java.util.zip.ZipOutputStream;

/** What an app update changes in a Linux system that is already unpacked. */
public class BaseTest {

    @Rule public final TemporaryFolder dir = new TemporaryFolder();

    /** Names and contents, in turn. */
    private static InputStream zip(String... files) throws IOException {
        ByteArrayOutputStream out = new ByteArrayOutputStream();
        try (ZipOutputStream z = new ZipOutputStream(out)) {
            for (int i = 0; i < files.length; i += 2) {
                z.putNextEntry(new ZipEntry(files[i]));
                z.write(files[i + 1].getBytes(StandardCharsets.UTF_8));
            }
        }
        return new ByteArrayInputStream(out.toByteArray());
    }

    private File put(String name, String text) throws IOException {
        File f = new File(dir.getRoot(), name);
        f.getParentFile().mkdirs();
        Files.write(f.toPath(), text.getBytes(StandardCharsets.UTF_8));
        return f;
    }

    private static String read(File f) throws IOException {
        return new String(Files.readAllBytes(f.toPath()), StandardCharsets.UTF_8);
    }

    @Test
    public void onlyChelussOwnFilesAreReplaced() throws IOException {
        File hook = put("libexec/chelus/retarget", "old"), bash = put("bin/bash", "the person's newer bash");
        int n = Base.refresh(zip("OURS.txt", "libexec/chelus/retarget\netc/new/settings\n",
                "libexec/chelus/retarget", "#!/bin/bash\nnew", "bin/bash", "the app's bash",
                "etc/new/settings", "x"), dir.getRoot());
        assertEquals(2, n);
        assertEquals("#!/bin/bash\nnew", read(hook));
        assertTrue(hook.canExecute());
        assertEquals("the person's newer bash", read(bash));
        File settings = new File(dir.getRoot(), "etc/new/settings");
        assertEquals("x", read(settings));
        assertFalse(settings.canExecute());
        assertEquals("nothing half-written stays", 1, hook.getParentFile().list().length);
    }

    @Test
    public void aBaseThatListsNothingChangesNothing() throws IOException {
        File hook = put("libexec/chelus/retarget", "old");
        assertEquals(0, Base.refresh(zip("libexec/chelus/retarget", "new"), dir.getRoot()));
        assertEquals("old", read(hook));
    }

    @Test
    public void aNameThatLeavesTheFolderIsRefused() throws IOException {
        try {
            Base.refresh(zip("OURS.txt", "../out\n", "../out", "x"), dir.newFolder("usr"));
            fail();
        } catch (IOException e) {
            assertFalse(new File(dir.getRoot(), "out").exists());
        }
    }
}
