package io.github.pocketnative;

import android.view.Choreographer;

/**
 * The going from one tab to another, as one motion for all that moves with it:
 * the mark on the tab bar, the pages, the deck. A spring that doesn't swing:
 * it sets off gently, slows as it arrives, and sent elsewhere on the way it
 * turns from where it is at the speed it has. A frame that comes late moves it
 * no further than one in time, so a slow one is a pause and not a jump.
 */
final class Glide implements Choreographer.FrameCallback {
    interface Moved {
        /** where it is, in tabs from the first, and whether it's still going. */
        void at(float at, boolean going);
    }

    /** how stiff: most of the way in a quarter of a second. */
    private static final float PULL = 15;
    private static final float LONGEST = 0.034f;
    /**
     * whether things move, the app's own setting: Android's animations are off
     * out of the box on some handhelds, and while the battery saver is on.
     */
    static boolean motion = true;

    private final Moved moved;
    private float at, speed;
    private int to;
    private long last;
    private boolean going;

    Glide(int at, Moved moved) {
        this.at = to = at;
        this.moved = moved;
    }

    float at() {
        return at;
    }

    boolean going() {
        return going;
    }

    void go(int to, boolean smoothly) {
        this.to = to;
        if (!smoothly || !motion) {
            at = to;
            speed = 0;
            going = false;
            Choreographer.getInstance().removeFrameCallback(this);
            moved.at(at, false);
        } else if (!going && at != to) {
            going = true;
            // the first frame lays the page out and doesn't count
            last = 0;
            Choreographer.getInstance().postFrameCallback(this);
        }
    }

    @Override
    public void doFrame(long time) {
        if (!going) {
            return;
        }
        float passed = last == 0 ? 0 : Math.min(LONGEST, (time - last) / 1e9f);
        last = time;
        step(passed);
        if (Math.abs(at - to) < 0.0012f && Math.abs(speed) < 0.03f) {
            at = to;
            speed = 0;
            going = false;
        } else {
            Choreographer.getInstance().postFrameCallback(this);
        }
        moved.at(at, going);
    }

    private static final java.util.WeakHashMap<android.view.View, Object> COMING = new java.util.WeakHashMap<>();

    /** a view in from so many pixels to a side, fading up, slowing as it arrives. */
    static void in(android.view.View view, float from) {
        if (!motion) {
            return;
        }
        Object mine = new Object();
        COMING.put(view, mine);
        view.setTranslationX(from);
        view.setAlpha(0);
        view.setLayerType(android.view.View.LAYER_TYPE_HARDWARE, null);
        Choreographer.getInstance().postFrameCallback(new Choreographer.FrameCallback() {
            private long last;
            private float gone;

            @Override
            public void doFrame(long time) {
                if (COMING.get(view) != mine) {
                    return;
                }
                gone += last == 0 ? 0 : Math.min(LONGEST, (time - last) / 1e9f) / 0.28f;
                last = time;
                float left = 1 - Math.min(1, gone);
                view.setTranslationX(from * left * left * left);
                view.setAlpha(1 - left * left);
                if (left > 0) {
                    Choreographer.getInstance().postFrameCallback(this);
                } else {
                    COMING.remove(view);
                    view.setLayerType(android.view.View.LAYER_TYPE_NONE, null);
                }
            }
        });
    }

    /** the spring worked out for so many seconds on. */
    private void step(float passed) {
        float off = at - to, push = speed + PULL * off, fade = (float) Math.exp(-PULL * passed);
        at = to + (off + push * passed) * fade;
        speed = (push - PULL * (off + push * passed)) * fade;
    }
}
