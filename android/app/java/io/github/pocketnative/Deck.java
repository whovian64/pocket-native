package io.github.pocketnative;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.RecordingCanvas;
import android.graphics.RenderNode;
import android.os.SystemClock;
import android.view.View;

/**
 * The deck: the picture over the controls, or beside them, or on the other
 * display. It shows Scene's drawing of whatever the controls are on, moving
 * from the one before to it, and keeps a build's moving parts moving.
 *
 * Each tab has a picture of its own, and going to another tab the two slide
 * past with the controls' pages. Each is drawn once for that and then only
 * moved, for it to be as smooth as they are.
 */
final class Deck extends View {
    /** how long a change takes, in milliseconds. */
    private static final int MOVE = 240;

    private final Scene scene;
    private final float density;
    private final Scene.Model[] now = new Scene.Model[3];
    private final RenderNode[] drawn = new RenderNode[3];
    /** how far each tab's picture is from its place, in widths. */
    private final float[] off = {0, 1, 2};
    private int open;
    private boolean sliding;
    private Scene.Model before;
    private long changed;

    Deck(Context context) {
        super(context);
        Theme.load(context);
        density = context.getResources().getDisplayMetrics().density;
        scene = new Scene(Theme.reading(), Theme.strong(), Theme.heading(), Theme.data());
        setBackgroundColor(Theme.PANEL);
    }

    /** a tab's picture, moved to from the one shown when that's the tab's too. */
    void show(int tab, Scene.Model model) {
        before = tab == open && !sliding ? now[tab] : null;
        open = tab;
        now[tab] = model;
        drawn[tab] = null;
        model.density = density;
        changed = SystemClock.uptimeMillis();
        setContentDescription(model.title + (model.value.isEmpty() ? "" : ", " + model.value) + ". " + model.text);
        invalidate();
    }

    /** where the tabs' pictures are, as the pages are. */
    void place(float[] to, boolean sliding) {
        System.arraycopy(to, 0, off, 0, off.length);
        if (sliding || this.sliding) {
            before = null;
        }
        this.sliding = sliding;
        if (!sliding) {
            java.util.Arrays.fill(drawn, null);
        }
        invalidate();
    }

    @Override
    protected void onSizeChanged(int w, int h, int wasW, int wasH) {
        super.onSizeChanged(w, h, wasW, wasH);
        java.util.Arrays.fill(drawn, null);
    }

    private void paint(Canvas canvas, Scene.Model model, Scene.Model was, float mix) {
        canvas.save();
        canvas.scale(density, density);
        scene.draw(canvas, model, was, mix, getWidth() / density, getHeight() / density);
        canvas.restore();
    }

    @Override
    protected void onDraw(Canvas canvas) {
        super.onDraw(canvas);
        if (getWidth() == 0 || getHeight() == 0) {
            return;
        }
        if (sliding) {
            for (int i = 0; i < now.length; i++) {
                if (now[i] != null && Math.abs(off[i]) < 1) {
                    slide(canvas, i);
                }
            }
            return;
        }
        Scene.Model shown = now[open];
        if (shown == null) {
            return;
        }
        long time = SystemClock.uptimeMillis();
        float along = before == null ? 1 : Math.min(1, (time - changed) / (float) MOVE), mix = 1 - (1 - along) * (1 - along) * (1 - along);
        count(shown, time);
        paint(canvas, shown, before, mix);
        if (along < 1) {
            postInvalidateOnAnimation();
        } else if (shown.since > 0) {
            // four times a second: the processor is the build's
            postInvalidateDelayed(250);
        }
    }

    private static void count(Scene.Model model, long time) {
        if (model.since > 0) {
            model.seconds = (time - model.since) / 1000;
            model.phase = time % 1200 / 1200f;
        }
    }

    /** a tab's picture where it is on its way. */
    private void slide(Canvas canvas, int tab) {
        canvas.save();
        canvas.translate(off[tab] * getWidth(), 0);
        if (canvas.isHardwareAccelerated()) {
            if (drawn[tab] == null) {
                RenderNode node = new RenderNode("deck");
                node.setPosition(0, 0, getWidth(), getHeight());
                node.setUseCompositingLayer(true, null);
                count(now[tab], SystemClock.uptimeMillis());
                RecordingCanvas onto = node.beginRecording();
                try {
                    paint(onto, now[tab], null, 1);
                } finally {
                    node.endRecording();
                }
                drawn[tab] = node;
            }
            canvas.drawRenderNode(drawn[tab]);
        } else {
            canvas.clipRect(0, 0, getWidth(), getHeight());
            paint(canvas, now[tab], null, 1);
        }
        canvas.restore();
    }
}
