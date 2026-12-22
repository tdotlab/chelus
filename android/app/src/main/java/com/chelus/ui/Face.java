package com.chelus.ui;

import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.util.Base64;

import java.io.ByteArrayOutputStream;
import java.io.InputStream;

/**
 * The still Chelus turtle on a clear background, decoded from a base64 text asset.
 *
 * The still ships as text (assets/chelus_face.b64) rather than a binary
 * drawable so the whole tree stays pushable through text-only tooling;
 * the decoded bitmap is a 512 px webp of the same turtle as the videos, cached after first use.
 */
public final class Face {
    private static Bitmap cached, head;

    private Face() {}

    public static Bitmap get(Context c) {
        if (cached != null) return cached;
        try {
            InputStream in = c.getAssets().open("chelus_face.b64");
            ByteArrayOutputStream buf = new ByteArrayOutputStream();
            byte[] chunk = new byte[8192];
            int n;
            while ((n = in.read(chunk)) > 0) buf.write(chunk, 0, n);
            in.close();
            byte[] webp = Base64.decode(buf.toString("UTF-8"), Base64.DEFAULT);
            cached = BitmapFactory.decodeByteArray(webp, 0, webp.length);
        } catch (Exception e) {
            cached = null;
        }
        return cached;
    }

    /** Head and shoulders, for places too small for the whole turtle. */
    public static Bitmap head(Context c) {
        Bitmap all = get(c);
        if (head == null && all != null) {
            int w = all.getWidth();
            head = Bitmap.createBitmap(all, Math.round(w * .21f), Math.round(w * .05f), Math.round(w * .58f), Math.round(w * .58f));
        }
        return head;
    }
}
