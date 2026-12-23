package com.chelus.ui;

import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.util.Base64;

import java.io.ByteArrayOutputStream;
import java.io.InputStream;

/**
 * The Chelus tortoise face, decoded from a base64 text asset.
 *
 * The still ships as text (assets/chelus_face.b64) rather than a binary
 * drawable so the whole tree stays pushable through text-only tooling;
 * the decoded bitmap is the exact generated webp, cached after first use.
 */
public final class Face {
    private static Bitmap cached;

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
}
