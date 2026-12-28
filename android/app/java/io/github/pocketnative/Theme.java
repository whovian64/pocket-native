package io.github.pocketnative;

import android.content.Context;
import android.content.res.ColorStateList;
import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.ColorFilter;
import android.graphics.DashPathEffect;
import android.graphics.Paint;
import android.graphics.PixelFormat;
import android.graphics.RectF;
import android.graphics.Typeface;
import android.graphics.drawable.BitmapDrawable;
import android.graphics.drawable.ColorDrawable;
import android.graphics.drawable.Drawable;
import android.graphics.drawable.GradientDrawable;
import android.graphics.drawable.LayerDrawable;
import android.graphics.drawable.StateListDrawable;
import android.util.TypedValue;
import android.view.Gravity;
import android.widget.TextView;

/**
 * Graphite, the launcher's look: near-neutral greys that cheap panels can't
 * wash blue, one hairline outline for every control, a solid fill for what's
 * chosen or acts and nothing else filled, and one focus ring, the same
 * everywhere, for the one thing the D-pad is on.
 *
 * Sizes are in dp and sp, so text is the same size on a 640x480 handheld as
 * on a phone; nothing is set smaller than the floors below. A game's 48 pixel
 * icon is sized in whole multiples of its pixels, so it stays sharp.
 */
final class Theme {
    private Theme() {
    }

    // ---- colours
    /** the background. */
    static int BG = 0xFF0A0B0D;
    /** the panel beside or above the controls, and the other screen. */
    static int PANEL = 0xFF101215;
    /** rows. */
    static int SURFACE = 0xFF16181C;
    /** a tile with no icon, a progress bar's track. */
    static int CELL = 0xFF1B1E23;
    /** every control's outline. */
    static int OUTLINE = 0xFF4A515C;
    /** dividers, and boxes that hold no control. */
    static int LINE = 0xFF2C3037;
    /** text. */
    static int TEXT = 0xFFF3F5F8;
    /** quiet text: help, what's under a name, unchosen tabs. */
    static int QUIET = 0xFFAEB6C2;
    /** whatever is chosen or acts: Play, the open tab, an On. */
    static final int BLUE = 0xFF4AA8FF;
    /** the accent, the blue until another's picked; the ones after it follow it. */
    static int LIT;
    /** the accent as it reads on black, whichever launcher: on the pictures of games. */
    static int GLOW;
    /** lit, pressed. */
    static int LIT_PRESSED;
    /** lit, dimmed: a slider's bars before the lit one. */
    static int LIT_DIM;
    /** a chosen card's ground. */
    static int LIT_DEEP;
    /** text on lit. */
    static int ON_LIT = 0xFF020A14;
    /** the focus ring. */
    static int FOCUS = 0xFFFFFFFF;
    /** something needs you: an update, missing keys. Never decoration. */
    static int SIGNAL = 0xFFFF6A2B;
    /** done, works. */
    static int OK = 0xFF7FE0AE;
    /** errors. */
    static int ALERT = 0xFFFF8A80;

    // ---- type, in sp; the floors are HELP for reading and LABEL for mono capitals
    static final int TITLE = 22;
    static final int TITLE_SMALL = 18;
    static final int NAME = 16;
    static final int BODY = 15;
    static final int HELP = 14;
    static final int LABEL = 11;

    /** the room kept round a control for its focus ring, so focus never moves the layout. */
    static final float ROOM = 4;

    static {
        accent(BLUE);
    }

    /** the dark launcher's colours or the light one's, before any view is made. */
    static void light(boolean on) {
        Accent.light = on;
        BG = on ? 0xFFE8EAED : 0xFF0A0B0D;
        PANEL = on ? 0xFFF3F4F6 : 0xFF101215;
        SURFACE = on ? 0xFFFAFBFC : 0xFF16181C;
        CELL = on ? 0xFFDCDFE4 : 0xFF1B1E23;
        OUTLINE = on ? 0xFF8A929E : 0xFF4A515C;
        LINE = on ? 0xFFCBD0D8 : 0xFF2C3037;
        TEXT = on ? 0xFF14171C : 0xFFF3F5F8;
        QUIET = on ? 0xFF4A525E : 0xFFAEB6C2;
        ON_LIT = on ? 0xFFFFFFFF : 0xFF020A14;
        FOCUS = on ? 0xFF14171C : 0xFFFFFFFF;
        SIGNAL = on ? 0xFFB63E0A : 0xFFFF6A2B;
        OK = on ? 0xFF0B6E43 : 0xFF7FE0AE;
        ALERT = on ? 0xFFB3261E : 0xFFFF8A80;
    }

    static void accent(int color) {
        LIT = color;
        GLOW = Accent.readable(color, false);
        LIT_PRESSED = Accent.mix(color, BG, 0.16f);
        LIT_DIM = Accent.mix(color, BG, 0.45f);
        LIT_DEEP = Accent.mix(SURFACE, color, 0.13f);
    }

    /** parts are made in the accent of the moment, and drawn in the one there is now. */
    private static final int FIXED = 0, IN_LIT = 1, IN_PRESSED = 2, IN_DEEP = 3;

    private static int part(int color) {
        return color == LIT ? IN_LIT : color == LIT_PRESSED ? IN_PRESSED : color == LIT_DEEP ? IN_DEEP : FIXED;
    }

    private static int now(int part, int color) {
        return part == IN_LIT ? LIT : part == IN_PRESSED ? LIT_PRESSED : part == IN_DEEP ? LIT_DEEP : color;
    }

    private static Typeface body, medium, semibold, wide, wideBold, mono, monoMedium;

    /** the fonts, read once from res/font; the system's where one is missing. */
    static void load(Context context) {
        if (body != null) {
            return;
        }
        body = font(context, "launcher_sans_regular", Typeface.DEFAULT);
        medium = font(context, "launcher_sans_medium", body);
        semibold = font(context, "launcher_sans_semibold", Typeface.DEFAULT_BOLD);
        wide = font(context, "barlow_semi_condensed_semibold", semibold);
        wideBold = font(context, "barlow_semi_condensed_bold", wide);
        mono = font(context, "jetbrains_mono_regular", Typeface.MONOSPACE);
        monoMedium = font(context, "jetbrains_mono_medium", mono);
    }

    private static Typeface font(Context context, String name, Typeface fallback) {
        // the build links resources without an R class, so by name
        int id = context.getResources().getIdentifier(name, "font", context.getPackageName());
        try {
            return id == 0 ? fallback : context.getResources().getFont(id);
        } catch (RuntimeException missing) {
            return fallback;
        }
    }

    static Typeface reading() {
        return body;
    }

    static Typeface strong() {
        return semibold;
    }

    static Typeface heading() {
        return wideBold;
    }

    static Typeface data() {
        return monoMedium;
    }

    static int dp(Context context, float value) {
        return Math.round(TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, value, context.getResources().getDisplayMetrics()));
    }

    // ---- text styles

    /** reading text. */
    static <T extends TextView> T body(T view, int sp, int color) {
        view.setTypeface(body);
        view.setTextSize(TypedValue.COMPLEX_UNIT_SP, Math.max(HELP, sp));
        view.setTextColor(color);
        view.setLineSpacing(0, 1.12f);
        return view;
    }

    /** a name: a setting's, a game's in a list. */
    static <T extends TextView> T name(T view, int sp) {
        view.setTypeface(semibold);
        view.setTextSize(TypedValue.COMPLEX_UNIT_SP, Math.max(BODY, sp));
        view.setTextColor(TEXT);
        return view;
    }

    /** titles and labels on controls: condensed capitals, like lettering on equipment. */
    static <T extends TextView> T wide(T view, int sp, boolean bold) {
        view.setTypeface(bold ? wideBold : wide);
        view.setTextSize(TypedValue.COMPLEX_UNIT_SP, Math.max(LABEL + 2, sp));
        view.setAllCaps(true);
        view.setLetterSpacing(0.08f);
        return view;
    }

    /** data: title IDs, versions, file names, section labels. */
    static <T extends TextView> T mono(T view, int sp, int color, boolean caps) {
        view.setTypeface(sp <= LABEL + 1 ? monoMedium : mono);
        view.setTextSize(TypedValue.COMPLEX_UNIT_SP, Math.max(LABEL, sp));
        view.setTextColor(color);
        view.setAllCaps(caps);
        view.setLetterSpacing(caps ? 0.1f : 0.02f);
        return view;
    }

    // ---- shapes

    static GradientDrawable box(Context context, int color, float radiusDp) {
        GradientDrawable box = new GradientDrawable();
        box.setColor(color);
        box.setCornerRadius(dp(context, radiusDp));
        return box;
    }

    static GradientDrawable outline(Context context, int fill, int stroke, float widthDp, float radiusDp) {
        GradientDrawable box = box(context, fill, radiusDp);
        box.setStroke(Math.max(1, dp(context, widthDp)), stroke);
        return box;
    }

    /** no ring, one round the outside of the box, or one just inside its edge. */
    static final int NO_RING = 0, RING_OUT = 1, RING_IN = 2;

    /** a part's look in one state. */
    static Drawable shape(Context context, int fill, int stroke, int ring, float roomDp, float radiusDp) {
        return new Shape(context, fill, stroke, ring, roomDp, radiusDp, false);
    }

    /**
     * a control on its own, a button: the hairline outline, filled when it's
     * chosen or pressed, the focus ring round it, in the room kept for it.
     */
    static Drawable control(Context context) {
        StateListDrawable states = new StateListDrawable();
        states.addState(new int[] {android.R.attr.state_pressed}, shape(context, LIT_PRESSED, 0, NO_RING, ROOM, 8));
        states.addState(new int[] {android.R.attr.state_selected, android.R.attr.state_focused}, shape(context, LIT, 0, RING_OUT, ROOM, 8));
        states.addState(new int[] {android.R.attr.state_selected}, shape(context, LIT, 0, NO_RING, ROOM, 8));
        states.addState(new int[] {android.R.attr.state_focused}, shape(context, 0, OUTLINE, RING_OUT, ROOM, 8));
        states.addState(new int[] {}, shape(context, 0, OUTLINE, NO_RING, ROOM, 8));
        return states;
    }

    /** the page's main action, Play or Build: always filled. */
    static Drawable primary(Context context) {
        StateListDrawable states = new StateListDrawable();
        states.addState(new int[] {android.R.attr.state_pressed}, shape(context, LIT_PRESSED, 0, NO_RING, ROOM, 8));
        states.addState(new int[] {android.R.attr.state_focused}, shape(context, LIT, 0, RING_OUT, ROOM, 8));
        states.addState(new int[] {}, shape(context, LIT, 0, NO_RING, ROOM, 8));
        return states;
    }

    /** safety orange, for what needs you: outlined in it. */
    static Drawable signal(Context context) {
        StateListDrawable states = new StateListDrawable();
        states.addState(new int[] {android.R.attr.state_pressed}, shape(context, SIGNAL & 0xFFFFFF | 0x33000000, SIGNAL, NO_RING, ROOM, 6));
        states.addState(new int[] {android.R.attr.state_focused}, shape(context, 0, SIGNAL, RING_OUT, ROOM, 6));
        states.addState(new int[] {}, shape(context, 0, SIGNAL, NO_RING, ROOM, 6));
        return states;
    }

    /**
     * the frame of a group of cells, tabs or a choice: one outline, the cells
     * split by hairlines. Its view clips the lit cell to the rounded corners.
     */
    static Drawable group(Context context) {
        return outline(context, 0, OUTLINE, 1, 8);
    }

    /** the hairline between a group's cells. */
    static Drawable divider(Context context) {
        GradientDrawable line = new GradientDrawable();
        line.setColor(OUTLINE);
        line.setSize(Math.max(1, dp(context, 1)), 1);
        return line;
    }

    /** a cell of a group: lit when chosen or pressed, the ring just inside its edges when focused. */
    static Drawable segment(Context context) {
        StateListDrawable states = new StateListDrawable();
        states.addState(new int[] {android.R.attr.state_pressed}, shape(context, LIT_PRESSED, 0, NO_RING, 0, 0));
        states.addState(new int[] {android.R.attr.state_selected, android.R.attr.state_focused}, shape(context, LIT, 0, RING_IN, 0, 6));
        states.addState(new int[] {android.R.attr.state_selected}, shape(context, LIT, 0, NO_RING, 0, 0));
        states.addState(new int[] {android.R.attr.state_focused}, shape(context, 0, 0, RING_IN, 0, 6));
        states.addState(new int[] {}, new ColorDrawable(0));
        return states;
    }

    /** a row that opens a page: a flat strip, ringed when the pad is on it. */
    static Drawable row(Context context) {
        StateListDrawable states = new StateListDrawable();
        Drawable ringed = shape(context, SURFACE, 0, RING_OUT, ROOM, 8);
        states.addState(new int[] {android.R.attr.state_pressed}, shape(context, CELL, 0, RING_OUT, ROOM, 8));
        states.addState(new int[] {android.R.attr.state_focused}, ringed);
        states.addState(new int[] {android.R.attr.state_selected}, ringed);
        states.addState(new int[] {}, shape(context, SURFACE, 0, NO_RING, ROOM, 8));
        return states;
    }

    /** a card to tick or open: a flat surface, edged and tinted once ticked. */
    static Drawable card(Context context) {
        StateListDrawable states = new StateListDrawable();
        states.addState(new int[] {android.R.attr.state_pressed}, shape(context, CELL, LIT, NO_RING, ROOM, 10));
        states.addState(new int[] {android.R.attr.state_selected, android.R.attr.state_focused}, shape(context, LIT_DEEP, LIT, RING_OUT, ROOM, 10));
        states.addState(new int[] {android.R.attr.state_selected}, shape(context, LIT_DEEP, LIT, NO_RING, ROOM, 10));
        states.addState(new int[] {android.R.attr.state_focused}, shape(context, SURFACE, 0, RING_OUT, ROOM, 10));
        states.addState(new int[] {}, shape(context, SURFACE, 0, NO_RING, ROOM, 10));
        return states;
    }

    /** what a slider's bars stand in. */
    static Drawable track(Context context) {
        StateListDrawable states = new StateListDrawable();
        states.addState(new int[] {android.R.attr.state_focused}, shape(context, SURFACE, 0, RING_OUT, ROOM, 8));
        states.addState(new int[] {}, shape(context, SURFACE, 0, NO_RING, ROOM, 8));
        return states;
    }

    /** one of Scene's pictograms, dark on a lit control, else the colour given. */
    static Drawable pictogram(Context context, String kind, float sizeDp, int color) {
        return new Pictogram(kind, dp(context, sizeDp), color);
    }

    private static final class Pictogram extends Drawable {
        private final String kind;
        private final int size, color, part;
        private boolean dark;
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);

        Pictogram(String kind, int size, int color) {
            this.kind = kind;
            this.size = size;
            this.color = color;
            part = part(color);
        }

        @Override
        public boolean isStateful() {
            return true;
        }

        @Override
        protected boolean onStateChange(int[] state) {
            boolean to = false;
            for (int each : state) {
                if (each == android.R.attr.state_selected || each == android.R.attr.state_pressed) {
                    to = true;
                }
            }
            if (to == dark) {
                return false;
            }
            dark = to;
            invalidateSelf();
            return true;
        }

        @Override
        public int getIntrinsicWidth() {
            return size;
        }

        @Override
        public int getIntrinsicHeight() {
            return size;
        }

        @Override
        public void draw(Canvas canvas) {
            Scene.pictogram(canvas, paint, kind, getBounds().left, getBounds().top, size, dark ? ON_LIT : now(part, color));
        }

        @Override
        public void setAlpha(int alpha) {
        }

        @Override
        public void setColorFilter(ColorFilter filter) {
        }

        @Override
        public int getOpacity() {
            return PixelFormat.TRANSLUCENT;
        }
    }

    /** a grid tile's ring: shown for the chosen game and while pressed. */
    static Drawable tile(Context context, boolean chosen) {
        StateListDrawable states = new StateListDrawable();
        Drawable ring = shape(context, 0, 0, RING_OUT, ROOM, 7);
        states.addState(new int[] {android.R.attr.state_pressed}, ring);
        states.addState(new int[] {android.R.attr.state_selected}, ring);
        states.addState(new int[] {}, chosen ? ring : new ColorDrawable(0));
        return states;
    }

    /** the Add tile's dashed edge. */
    static Drawable dashed(Context context, float radiusDp) {
        return new Shape(context, 0, OUTLINE, NO_RING, 0, radiusDp, true);
    }

    /** text on a control: dark on lit, quiet when it can't be used. */
    static ColorStateList onControl() {
        return new ColorStateList(new int[][] {
            {android.R.attr.state_pressed}, {android.R.attr.state_selected}, {-android.R.attr.state_enabled}, {}},
            new int[] {ON_LIT, ON_LIT, QUIET, TEXT});
    }

    /** quiet text that turns dark on lit: unchosen tabs and choices. */
    static ColorStateList quietOnControl() {
        return new ColorStateList(new int[][] {
            {android.R.attr.state_pressed}, {android.R.attr.state_selected}, {}},
            new int[] {ON_LIT, ON_LIT, QUIET});
    }

    /**
     * a controller button's glyph: a circle for A, B, X and Y, a rounded
     * plate for L, R and Start. Filled for the main action in a hint.
     */
    static TextView glyph(Context context, String key, boolean filled, int color) {
        TextView glyph = new TextView(context);
        glyph.setTypeface(monoMedium != null ? Typeface.create(monoMedium, Typeface.BOLD) : Typeface.MONOSPACE);
        glyph.setTextSize(TypedValue.COMPLEX_UNIT_SP, LABEL);
        glyph.setIncludeFontPadding(false);
        glyph.setGravity(Gravity.CENTER);
        glyph.setText(key.toUpperCase(java.util.Locale.ROOT));
        int size = dp(context, 20);
        boolean round = key.length() == 1;
        GradientDrawable edge = new GradientDrawable();
        edge.setCornerRadius(round ? size / 2f : dp(context, 5));
        if (filled) {
            edge.setColor(color);
            glyph.setTextColor(color == TEXT || color == LIT ? ON_LIT : BG);
        } else {
            edge.setStroke(Math.max(1, dp(context, 1.5f)), color);
            glyph.setTextColor(color);
        }
        glyph.setBackground(edge);
        glyph.setMinWidth(size);
        glyph.setMinimumWidth(size);
        glyph.setHeight(size);
        glyph.setPadding(round ? 0 : dp(context, 5), 0, round ? 0 : dp(context, 5), 0);
        return glyph;
    }

    /** a view and all in it, made in the accent before, in the one there is now. */
    static void recolor(android.view.View view, int before) {
        if (view instanceof TextView && ((TextView) view).getCurrentTextColor() == before) {
            ((TextView) view).setTextColor(LIT);
        }
        if (view instanceof android.widget.CheckBox) {
            tick((android.widget.CheckBox) view);
        } else if (view instanceof android.widget.ProgressBar) {
            bar((android.widget.ProgressBar) view);
        } else if (view instanceof android.view.ViewGroup) {
            android.view.ViewGroup group = (android.view.ViewGroup) view;
            for (int i = 0; i < group.getChildCount(); i++) {
                recolor(group.getChildAt(i), before);
            }
        }
        view.invalidate();
    }

    private static void tick(android.widget.CompoundButton box) {
        box.setButtonTintList(new ColorStateList(new int[][] {{android.R.attr.state_checked}, {}}, new int[] {LIT, OUTLINE}));
    }

    /** a tick box, lit when ticked. */
    static void check(android.widget.CompoundButton box, int color, int sp) {
        box.setTypeface(body);
        box.setTextSize(TypedValue.COMPLEX_UNIT_SP, Math.max(HELP, sp));
        box.setTextColor(color);
        tick(box);
    }

    /** a progress bar: lit on a cell's grey. */
    static void bar(android.widget.ProgressBar bar) {
        bar.setProgressTintList(ColorStateList.valueOf(LIT));
        bar.setProgressBackgroundTintList(ColorStateList.valueOf(CELL));
        bar.setIndeterminateTintList(ColorStateList.valueOf(LIT));
    }

    // ---- icons

    /** a game's icon drawn pixel for pixel, for sizes that are whole multiples of it. */
    static Drawable crisp(Context context, Bitmap icon) {
        BitmapDrawable drawable = new BitmapDrawable(context.getResources(), icon);
        drawable.setFilterBitmap(false);
        return drawable;
    }

    /** the background. */
    static Drawable background() {
        return new ColorDrawable(BG);
    }

    /**
     * one state of a part: a fill, a hairline, and the focus ring outside the
     * box, in the room kept round it, or just inside its edge with a dark gap.
     */
    private static final class Shape extends Drawable {
        private final int fill, stroke, ring, fillPart, strokePart;
        private final float room, radius, line, ringWidth, gap;
        private final DashPathEffect dashes;
        private final Paint paint = new Paint(Paint.ANTI_ALIAS_FLAG);
        private final RectF rect = new RectF();

        Shape(Context context, int fill, int stroke, int ring, float roomDp, float radiusDp, boolean dashed) {
            this.fill = fill;
            this.stroke = stroke;
            fillPart = part(fill);
            strokePart = part(stroke);
            this.ring = ring;
            this.room = dp(context, roomDp);
            this.radius = dp(context, radiusDp);
            this.line = Math.max(1, dp(context, 1));
            this.ringWidth = Math.max(2, dp(context, 2));
            this.gap = Math.max(1, dp(context, 2));
            this.dashes = dashed ? new DashPathEffect(new float[] {dp(context, 5), dp(context, 4)}, 0) : null;
        }

        @Override
        public void draw(Canvas canvas) {
            rect.set(getBounds());
            rect.inset(room, room);
            if (fill != 0) {
                paint.setStyle(Paint.Style.FILL);
                paint.setColor(now(fillPart, fill));
                canvas.drawRoundRect(rect, radius, radius, paint);
            }
            paint.setStyle(Paint.Style.STROKE);
            if (stroke != 0) {
                paint.setColor(now(strokePart, stroke));
                paint.setStrokeWidth(line);
                paint.setPathEffect(dashes);
                RectF edge = new RectF(rect);
                edge.inset(line / 2, line / 2);
                canvas.drawRoundRect(edge, radius, radius, paint);
            }
            paint.setPathEffect(null);
            if (ring == RING_OUT) {
                paint.setColor(FOCUS);
                paint.setStrokeWidth(ringWidth);
                RectF out = new RectF(rect);
                float by = gap + ringWidth / 2;
                out.inset(-by, -by);
                canvas.drawRoundRect(out, radius + by, radius + by, paint);
            } else if (ring == RING_IN) {
                paint.setStrokeWidth(ringWidth);
                RectF in = new RectF(rect);
                in.inset(ringWidth / 2, ringWidth / 2);
                if (fill != 0) {
                    // a dark edge between a lit cell and the ring
                    paint.setColor(BG);
                    canvas.drawRoundRect(in, radius, radius, paint);
                    in.inset(ringWidth, ringWidth);
                }
                paint.setColor(FOCUS);
                canvas.drawRoundRect(in, radius, radius, paint);
            }
        }

        @Override
        public void setAlpha(int alpha) {
        }

        @Override
        public void setColorFilter(ColorFilter filter) {
        }

        @Override
        public int getOpacity() {
            return PixelFormat.TRANSLUCENT;
        }
    }
}
