package io.github.pocketnative;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.graphics.RectF;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;

/**
 * A setting of many steps, as rising bars lit up to the one chosen: left and
 * right on the D-pad step through them, a finger slides over them. Each step
 * is set as it's reached, so the deck shows it at once.
 */
final class Slider extends View {
    interface Picked {
        void picked(int which);
    }

    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final RectF box = new RectF();
    private final String[] labels;
    private final Picked picked;
    private int at;

    Slider(Context context, String title, String[] labels, int at, Picked picked) {
        super(context);
        this.labels = labels;
        this.at = Math.max(0, Math.min(labels.length - 1, at));
        this.picked = picked;
        setFocusable(true);
        setClickable(true);
        setContentDescription(title + ", " + labels[this.at]);
        setBackground(Theme.track(context));
    }

    /** moved from outside, telling nobody. */
    void show(int which) {
        at = Math.max(0, Math.min(labels.length - 1, which));
        invalidate();
    }

    private void set(int which) {
        which = Math.max(0, Math.min(labels.length - 1, which));
        if (which != at) {
            at = which;
            invalidate();
            picked.picked(at);
        }
    }

    @Override
    public boolean onKeyDown(int code, KeyEvent event) {
        if (isEnabled() && (code == KeyEvent.KEYCODE_DPAD_LEFT || code == KeyEvent.KEYCODE_DPAD_RIGHT)) {
            set(at + (code == KeyEvent.KEYCODE_DPAD_RIGHT ? 1 : -1));
            return true;
        }
        return super.onKeyDown(code, event);
    }

    @Override
    public boolean onTouchEvent(MotionEvent event) {
        int action = event.getActionMasked();
        if (isEnabled() && (action == MotionEvent.ACTION_DOWN || action == MotionEvent.ACTION_MOVE)) {
            if (action == MotionEvent.ACTION_DOWN) {
                getParent().requestDisallowInterceptTouchEvent(true);
            }
            float in = Theme.dp(getContext(), 14), each = (getWidth() - 2 * in) / labels.length;
            set((int) Math.floor((event.getX() - in) / each));
            return true;
        }
        return super.onTouchEvent(event);
    }

    @Override
    protected void onDraw(Canvas canvas) {
        super.onDraw(canvas);
        float in = Theme.dp(getContext(), 14), gap = Theme.dp(getContext(), 4), low = getHeight() - in, high = low - in;
        float each = (getWidth() - 2 * in + gap) / labels.length;
        for (int i = 0; i < labels.length; i++) {
            float tall = high * (0.35f + 0.65f * (i + 1) / labels.length), left = in + i * each;
            paint.setColor(i == at ? Theme.LIT : i < at ? Theme.LIT_DIM : Theme.LINE);
            box.set(left, low - tall, left + each - gap, low);
            canvas.drawRoundRect(box, gap * 0.6f, gap * 0.6f, paint);
        }
    }
}
