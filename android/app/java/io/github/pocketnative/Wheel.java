package io.github.pocketnative;

import android.content.Context;
import android.graphics.Bitmap;
import android.graphics.BitmapShader;
import android.graphics.Canvas;
import android.graphics.Matrix;
import android.graphics.Paint;
import android.graphics.Shader;
import android.view.KeyEvent;
import android.view.MotionEvent;
import android.view.View;

/**
 * The accent colour's wheel: the hue round it, paler towards the middle. A
 * finger goes anywhere on it, left and right on the D-pad turn the hue.
 */
final class Wheel extends View {
    interface Picked {
        void picked(float hue, float strength);
    }

    /** pixels across it, scaled to the view: there are no edges in it to blur. */
    private static final int ACROSS = 200;

    private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG | Paint.FILTER_BITMAP_FLAG);
    private final Picked picked;
    private final BitmapShader colors;
    private final Matrix matrix = new Matrix();
    private float hue, strength;

    Wheel(Context context, float hue, float strength, Picked picked) {
        super(context);
        this.hue = hue;
        this.strength = strength;
        this.picked = picked;
        colors = new BitmapShader(Bitmap.createBitmap(pixels(ACROSS), ACROSS, ACROSS, Bitmap.Config.ARGB_8888), Shader.TileMode.CLAMP, Shader.TileMode.CLAMP);
        setFocusable(true);
        setClickable(true);
        setDefaultFocusHighlightEnabled(false);
        setContentDescription("Accent colour wheel");
    }

    /** its colours, past its edge too so the edge itself is whole. */
    static int[] pixels(int across) {
        int[] out = new int[across * across];
        float middle = (across - 1) / 2f;
        for (int y = 0; y < across; y++) {
            for (int x = 0; x < across; x++) {
                float dx = x - middle, dy = y - middle;
                out[y * across + x] = Accent.of(hueAt(dx, dy), Math.min(1, (float) Math.sqrt(dx * dx + dy * dy) / middle));
            }
        }
        return out;
    }

    /** red at the top, round with the clock. */
    static float hueAt(float dx, float dy) {
        return (float) ((Math.toDegrees(Math.atan2(dx, -dy)) + 360) % 360);
    }

    void place(float hue, float strength) {
        this.hue = hue;
        this.strength = strength;
        invalidate();
    }

    private void set(float hue, float strength) {
        place(hue, Math.max(Accent.PALEST, Math.min(1, strength)));
        picked.picked(this.hue, this.strength);
    }

    private float radius() {
        return Math.min(getWidth(), getHeight()) / 2f - Theme.dp(getContext(), 7);
    }

    @Override
    public boolean onKeyDown(int code, KeyEvent event) {
        if (code == KeyEvent.KEYCODE_DPAD_LEFT || code == KeyEvent.KEYCODE_DPAD_RIGHT) {
            set((hue + (code == KeyEvent.KEYCODE_DPAD_RIGHT ? 6 : 354)) % 360, strength);
            return true;
        }
        return super.onKeyDown(code, event);
    }

    @Override
    public boolean onTouchEvent(MotionEvent event) {
        int action = event.getActionMasked();
        if (action == MotionEvent.ACTION_DOWN || action == MotionEvent.ACTION_MOVE) {
            float dx = event.getX() - getWidth() / 2f, dy = event.getY() - getHeight() / 2f, far = (float) Math.hypot(dx, dy) / radius();
            if (action == MotionEvent.ACTION_DOWN) {
                if (far > 1.15f) {
                    // beside it: the page's, to scroll
                    return false;
                }
                getParent().requestDisallowInterceptTouchEvent(true);
            }
            set(hueAt(dx, dy), far);
            return true;
        }
        return super.onTouchEvent(event);
    }

    @Override
    protected void onDraw(Canvas canvas) {
        super.onDraw(canvas);
        float x = getWidth() / 2f, y = getHeight() / 2f, r = radius(), dp = Theme.dp(getContext(), 10) / 10f;
        matrix.setScale(2 * r / ACROSS, 2 * r / ACROSS);
        matrix.postTranslate(x - r, y - r);
        colors.setLocalMatrix(matrix);
        paint.setStyle(Paint.Style.FILL);
        paint.setColor(0xFFFFFFFF);
        paint.setShader(colors);
        canvas.drawCircle(x, y, r, paint);
        paint.setShader(null);
        paint.setStyle(Paint.Style.STROKE);
        if (isFocused()) {
            paint.setColor(Theme.FOCUS);
            paint.setStrokeWidth(2 * dp);
            canvas.drawCircle(x, y, r + 4.5f * dp, paint);
        }
        // where it's picked: its colour, ringed white and dark so it shows on any
        double turn = Math.toRadians(hue);
        float px = x + (float) Math.sin(turn) * strength * r, py = y - (float) Math.cos(turn) * strength * r;
        paint.setStyle(Paint.Style.FILL);
        paint.setColor(Theme.BG);
        canvas.drawCircle(px, py, 11 * dp, paint);
        paint.setColor(0xFFFFFFFF);
        canvas.drawCircle(px, py, 9.5f * dp, paint);
        paint.setColor(Accent.of(hue, strength));
        canvas.drawCircle(px, py, 7 * dp, paint);
    }
}
