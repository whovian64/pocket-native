package io.github.pocketnative;

import android.content.Context;
import android.graphics.Canvas;
import android.graphics.Paint;
import android.util.TypedValue;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;

/**
 * The tabs along the foot of the controls, between L and R, under a
 * scale whose strokes rise at the open one. Where the open one's mark is, Glide says.
 */
final class TabBar extends View {
    interface Picked {
        /** a tab; one past either end for L and R there. */
        void picked(int tab);
    }

    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final String[] names;
    private final Picked picked;
    private final float density, type;
    private int open;
    private float at;

    TabBar(Context context, String[] names, Picked picked) {
        super(context);
        this.names = names;
        this.picked = picked;
        density = context.getResources().getDisplayMetrics().density;
        type = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, 12, context.getResources().getDisplayMetrics());
        setFocusable(true);
        setDefaultFocusHighlightEnabled(false);
    }

    /** the tab that's open, whether or not the mark is there yet. */
    void open(int tab) {
        open = tab;
        setContentDescription("Tabs. " + names[tab] + " is open");
    }

    void place(float at) {
        this.at = at;
        invalidate();
    }

    @Override
    public boolean onKeyDown(int code, KeyEvent event) {
        int to = open + (code == KeyEvent.KEYCODE_DPAD_RIGHT ? 1 : code == KeyEvent.KEYCODE_DPAD_LEFT ? -1 : 0);
        if (to != open) {
            if (to >= 0 && to < names.length) {
                picked.picked(to);
            }
            return true;
        }
        return super.onKeyDown(code, event);
    }

    @Override
    public boolean onTouchEvent(MotionEvent event) {
        if (event.getActionMasked() == MotionEvent.ACTION_DOWN) {
            float x = event.getX();
            float end = Scene.TAB_END * density, each = (getWidth() - 2 * end) / names.length;
            picked.picked(x < end ? open - 1 : x >= getWidth() - end ? open + 1 : (int) ((x - end) / each));
        }
        return true;
    }

    @Override
    protected void onFocusChanged(boolean gained, int direction, android.graphics.Rect from) {
        super.onFocusChanged(gained, direction, from);
        invalidate();
    }

    @Override
    protected void onDraw(Canvas canvas) {
        super.onDraw(canvas);
        Scene.tabs(canvas, paint, Theme.heading(), Theme.data(), names, at, isFocused(), getWidth(), getHeight(), density, type);
    }
}
