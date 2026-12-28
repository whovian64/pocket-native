package io.github.pocketnative;

import android.content.Context;
import android.os.SystemClock;
import android.text.Layout;
import android.text.TextUtils;
import android.widget.TextView;

/**
 * A name in as many lines as there's room for. One that's longer isn't cut:
 * it moves up a line every few seconds, back to the start after the last.
 * With Menu motion off it stands still, cut with an ellipsis.
 */
final class Crawl extends TextView {
    /** how long each line stands, and how much of that the move to the next takes, in milliseconds. */
    private static final int STAND = 2400, MOVE = 420;

    private final int lines;
    private final Runnable step = this::step;
    private boolean here;

    Crawl(Context context, int lines) {
        super(context);
        this.lines = lines;
        setMaxLines(lines);
        if (!Glide.motion) {
            setEllipsize(TextUtils.TruncateAt.END);
        }
    }

    private void step() {
        removeCallbacks(step);
        Layout layout = getLayout();
        int more = layout == null ? 0 : layout.getLineCount() - lines;
        if (!here || !Glide.motion || more <= 0) {
            if (getScrollY() != 0) {
                scrollTo(0, 0);
            }
            return;
        }
        // all of them by one clock, so a page's move together
        long time = SystemClock.uptimeMillis() % ((more + 1L) * STAND);
        int at = (int) (time / STAND), into = (int) (time % STAND), next = at == more ? 0 : at + 1;
        float along = Math.max(0, (into - (STAND - MOVE)) / (float) MOVE);
        along = along * along * (3 - 2 * along);
        int from = layout.getLineTop(at) - layout.getLineTop(0), to = layout.getLineTop(next) - layout.getLineTop(0);
        scrollTo(0, Math.round(from + (to - from) * along));
        if (into >= STAND - MOVE) {
            postOnAnimation(step);
        } else {
            postDelayed(step, STAND - MOVE - into);
        }
    }

    @Override
    protected void onLayout(boolean changed, int left, int top, int right, int bottom) {
        super.onLayout(changed, left, top, right, bottom);
        step();
    }

    /** still while it can't be seen: another tab open, a game over the app. */
    @Override
    public void onVisibilityAggregated(boolean visible) {
        super.onVisibilityAggregated(visible);
        here = visible;
        step();
    }
}
