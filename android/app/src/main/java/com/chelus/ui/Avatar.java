package com.chelus.ui;

import android.animation.ValueAnimator;
import android.content.Context;
import android.content.res.AssetFileDescriptor;
import android.graphics.Color;
import android.graphics.Matrix;
import android.graphics.Outline;
import android.graphics.SurfaceTexture;
import android.graphics.drawable.GradientDrawable;
import android.media.MediaPlayer;
import android.os.SystemClock;
import android.util.Log;
import android.view.Surface;
import android.view.TextureView;
import android.view.View;
import android.view.ViewOutlineProvider;
import android.widget.FrameLayout;
import android.widget.ImageView;

import java.io.IOException;
import java.util.HashSet;
import java.util.Set;

/**
 * Chelus's face: a circle that plays the video for what Chelus is doing. The videos are
 * {@code assets/avatar/<state>.mp4}, named as in {@link AvatarState.Mood}. A state without one
 * borrows another's. Under the video lies the still turtle ({@link Face}), so there is a face before
 * the first frame, and when no video can play.
 */
public final class Avatar extends FrameLayout implements TextureView.SurfaceTextureListener {

    private static final String FOLDER = "avatar", TAG = "Chelus avatar";

    private final AvatarState state = new AvatarState();
    private final Set<String> have = new HashSet<>();
    private final Runnable apply = this::apply;
    /** Null when there are no videos, so a build without them costs nothing. */
    private TextureView film;
    private Surface surface;
    private MediaPlayer player;
    /** The video the player has, or null. */
    private AvatarState.Mood playing;
    private boolean seen = true, resting;

    public Avatar(Context c, int ring) {
        super(c);
        try {
            String[] names = c.getAssets().list(FOLDER);
            if (names != null) for (String n : names) {
                if (n.endsWith(".mp4")) have.add(n.substring(0, n.length() - 4));
            }
        } catch (IOException e) {
            Log.w(TAG, "can't list the videos", e);
        }
        GradientDrawable disc = new GradientDrawable();
        disc.setShape(GradientDrawable.OVAL);
        disc.setColor(Color.BLACK);
        setBackground(disc);
        GradientDrawable edge = new GradientDrawable();
        edge.setShape(GradientDrawable.OVAL);
        edge.setStroke(Math.max(1, Math.round(2 * getResources().getDisplayMetrics().density)), ring);
        setForeground(edge);
        setOutlineProvider(new ViewOutlineProvider() {
            @Override
            public void getOutline(View v, Outline o) { o.setOval(0, 0, v.getWidth(), v.getHeight()); }
        });
        setClipToOutline(true);
        ImageView still = new ImageView(c);
        still.setImageBitmap(Face.get(c));
        still.setImportantForAccessibility(IMPORTANT_FOR_ACCESSIBILITY_NO);
        addView(still, new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT));
        if (!have.isEmpty()) {
            film = new TextureView(c);
            // Until it has a frame it lets the still show through.
            film.setOpaque(false);
            film.setSurfaceTextureListener(this);
            addView(film, new LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.MATCH_PARENT));
        }
    }

    /** See {@link AvatarState#facts}. */
    public void facts(boolean reaching, boolean subagents, boolean making, boolean working) {
        state.facts(reaching, subagents, making, working);
        apply();
    }

    /** See {@link AvatarState#play}. */
    public void play(AvatarState.Mood once) {
        state.play(once);
        apply();
    }

    /** Stops the video while something covers it, to spare the battery. */
    public void rest(boolean now) {
        if (resting == now) return;
        resting = now;
        apply();
    }

    private void apply() {
        removeCallbacks(apply);
        long now = SystemClock.uptimeMillis();
        AvatarState.Mood mood = state.at(now);
        AvatarState.Mood want = AvatarState.clip(mood, have);
        // A one-time state with no video of its own has nothing to show, so it's over at once.
        if (state.once(mood) && want != mood) state.played(mood);
        long hold = state.holds(now);
        if (hold > 0) postDelayed(apply, hold);

        // Back to the still only when there is no video to show. A paused one keeps its last frame.
        if (want == null && film != null && surface != null) film.setAlpha(0);
        if (!seen || resting || surface == null || want == null) {
            release();
            return;
        }
        if (want != playing) load(want);
    }

    private void load(AvatarState.Mood clip) {
        if (player == null) player = new MediaPlayer();
        else player.reset();
        playing = clip;
        try (AssetFileDescriptor f = getContext().getAssets().openFd(FOLDER + "/" + clip.file + ".mp4")) {
            player.setDataSource(f.getFileDescriptor(), f.getStartOffset(), f.getLength());
            player.setSurface(surface);
            player.setVolume(0, 0);
            boolean one = clip == AvatarState.Mood.MILESTONE_LEVEL_UP;
            player.setLooping(!one);
            player.setOnVideoSizeChangedListener((p, w, h) -> fill(w, h));
            player.setOnCompletionListener(p -> {
                if (!one) return;
                state.played(clip);
                apply();
            });
            player.setOnErrorListener((p, what, extra) -> {
                Log.w(TAG, clip.file + " would not play: " + what + " " + extra);
                giveUp(clip);
                return true;
            });
            player.setOnPreparedListener(p -> {
                film.setAlpha(1);
                // A person who turned animations off gets the first frame, held still.
                if (ValueAnimator.areAnimatorsEnabled()) p.start();
                else if (!one) p.seekTo(0);
                else {
                    // Held still it would never finish, so it has had its turn.
                    state.played(clip);
                    apply();
                }
            });
            player.prepareAsync();
        } catch (IOException | RuntimeException e) {
            Log.w(TAG, clip.file + " would not load", e);
            giveUp(clip);
        }
    }

    /** A broken video is treated as a missing one, so the fallback gets its turn. */
    private void giveUp(AvatarState.Mood clip) {
        have.remove(clip.file);
        release();
        post(apply);
    }

    /** Fills the circle with the middle of a video that isn't square. */
    private void fill(int w, int h) {
        if (w <= 0 || h <= 0 || getWidth() == 0 || getHeight() == 0) return;
        float scale = Math.max(getWidth() / (float) w, getHeight() / (float) h);
        Matrix m = new Matrix();
        m.setScale(w * scale / getWidth(), h * scale / getHeight(), getWidth() / 2f, getHeight() / 2f);
        film.setTransform(m);
    }

    private void release() {
        playing = null;
        if (player == null) return;
        player.release();
        player = null;
    }

    @Override
    protected void onSizeChanged(int w, int h, int oldW, int oldH) {
        super.onSizeChanged(w, h, oldW, oldH);
        if (player != null && playing != null && player.getVideoWidth() > 0) fill(player.getVideoWidth(), player.getVideoHeight());
    }

    @Override
    public void onVisibilityAggregated(boolean visible) {
        super.onVisibilityAggregated(visible);
        if (seen == visible) return;
        seen = visible;
        apply();
    }

    @Override
    protected void onDetachedFromWindow() {
        removeCallbacks(apply);
        release();
        super.onDetachedFromWindow();
    }

    @Override
    public void onSurfaceTextureAvailable(SurfaceTexture t, int w, int h) {
        surface = new Surface(t);
        apply();
    }

    @Override
    public boolean onSurfaceTextureDestroyed(SurfaceTexture t) {
        release();
        if (surface != null) surface.release();
        surface = null;
        return true;
    }

    @Override public void onSurfaceTextureSizeChanged(SurfaceTexture t, int w, int h) {}

    @Override public void onSurfaceTextureUpdated(SurfaceTexture t) {}
}
