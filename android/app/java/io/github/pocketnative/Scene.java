package io.github.pocketnative;

import android.graphics.Bitmap;
import android.graphics.Canvas;
import android.graphics.LinearGradient;
import android.graphics.Paint;
import android.graphics.Path;
import android.graphics.RectF;
import android.graphics.Shader;
import android.graphics.Typeface;
import java.util.ArrayList;
import java.util.List;

/**
 * The deck's pictures: what a setting does shown on a drawing of this very
 * device, a build as it goes, the games on a shelf. Drawn in dp on a plain
 * Canvas, from a Model alone, so that a picture can be made of any state.
 *
 * Where the screens go is worked out as frontend/src/layout.rs does it, so the
 * picture is what a game will look like, bars and all.
 */
final class Scene {
    /** one screen, a display for each, or both displays as one tall window. */
    static final int ONE = 0, TWO = 1, STACKED = 2;

    /** the build's steps as Builder tells them. */
    static final String[] STEPS = {"Copy in", "Recompile", "Shaders", "Finish"};

    static final class Model {
        /** which picture: games, game, orientation, aspect, resolution, smooth, screens, filters, touch, keyboard, api, storage, folder, logs, about, settings, shelf, rom, source, keys, precache, building, built. */
        String kind = "";
        String kicker = "", title = "", value = "", text = "";
        /** the choice the D-pad is on isn't the one set: a preview. */
        boolean preview;
        String[] hints = {};
        float density = 1;

        // the device
        int mode = ONE, mainW = 640, mainH = 480, secondW = 640, secondH = 480;
        boolean oneScreen;

        // the settings, as the picture has them
        int orientation;
        String aspect = "Original", layout = "BigTop", widescreen = "Auto", stretched = "Off";
        boolean swapped, smooth = true, touch = true, vulkan;
        float resolution = 1;
        int solid = 20;

        // Overlay's small screen, and Hybrid's third as places() leaves it
        String corner = "BottomRight";
        int smallSize = 35, smallSolid = 75;
        float[] again;

        // the filter, and what's over the picture while it plays
        String filter = "";
        boolean fps, clock = true, shaders = true, saving = true;
        /** the part of the picture the setting is about. */
        String mark = "";
        /** pictures a second, 0 for as many as there are; filled in between; times as fast. */
        int cap = 60, fast = 2;
        boolean between;
        /** what a stick, a button or a driver is set to, and how far, in percent. */
        String role = "", api = "", driver = "", gpu = "";
        int percent;
        boolean trial;

        // games: their icons, null where one has none, and the one chosen
        final List<Bitmap> icons = new ArrayList<>();
        final List<String> names = new ArrayList<>();
        /** for each: 0 plain, 1 ticked or waiting, 2 done, 3 failed, 4 being built. */
        final List<Integer> marks = new ArrayList<>();
        int at = -1;
        Bitmap icon;
        String line = "";
        final List<String[]> stats = new ArrayList<>();

        // storage: names, and bytes used and in all
        final List<String> disks = new ArrayList<>();
        final List<long[]> room = new ArrayList<>();
        int disk;

        // building
        long size, needs;
        int found, ticked, step, permille = -1;
        long seconds;
        /** when the build began, by the uptime clock, for the seconds to be counted from; 0 for as they are. */
        long since;
        boolean on;
        String failed = "", queue = "";
        /** 0 to 1 and round again, while something moves. */
        float phase;
    }

    private final Paint p = new Paint(Paint.ANTI_ALIAS_FLAG);
    private final Typeface reading, strong, wide, mono;
    private Canvas c;
    private Model m, was;
    /** how far from the picture before to this one, 0 to 1. */
    private float mix = 1;

    Scene(Typeface reading, Typeface strong, Typeface wide, Typeface mono) {
        this.reading = reading;
        this.strong = strong;
        this.wide = wide;
        this.mono = mono;
    }

    // ---- the whole

    /** the deck, w by h dp, the canvas scaled so that a unit is a dp. */
    void draw(Canvas canvas, Model model, Model before, float mix, float w, float h) {
        c = canvas;
        m = model;
        was = before != null && before.kind.equals(model.kind) ? before : model;
        this.mix = mix;
        backdrop(w, h);
        boolean low = h < 300, big = !low && w >= 480;
        float pad = big ? 20 : 14, top = low ? 10 : 14, bottom = h - (low ? 10 : 14);
        if (!low) {
            header(pad, top, w - pad);
            top += 30;
        }
        if (!low && m.hints.length > 0 && h >= 380) {
            hints(pad, bottom - 20, w - pad);
            bottom -= 34;
        }
        boolean whole = "building".equals(m.kind) || "built".equals(m.kind);
        if (whole) {
            // a build tells its own story, all over the deck
            stage(new RectF(pad, top, w - pad, bottom));
        } else if (low) {
            // the picture on the left, the words beside it
            float half = Math.min(w * 0.5f, (h - 20) * 1.5f);
            stage(new RectF(pad, top, pad + half - 8, bottom));
            words(pad + half + 6, top, w - pad, bottom, false);
        } else if (big) {
            float words = "games".equals(m.kind) || "game".equals(m.kind) ? 122 : 68;
            stage(new RectF(pad, top, w - pad, bottom - words - 10));
            words(pad, bottom - words, w - pad, bottom, true);
        } else {
            float high = Math.min((bottom - top) * 0.6f, (w - 2 * pad) * 0.95f);
            stage(new RectF(pad, top, w - pad, top + high));
            words(pad, top + high + 12, w - pad, bottom, false);
        }
    }

    private void backdrop(float w, float h) {
        fill(Theme.PANEL);
        c.drawRect(0, 0, w, h, p);
        Bitmap lit = "games".equals(m.kind) || "game".equals(m.kind) || "rom".equals(m.kind) || "building".equals(m.kind) ? m.icon : null;
        if (lit != null) {
            // the icon squeezed to a few pixels and stretched: its colours alone
            Bitmap wash = Bitmap.createScaledBitmap(lit, 4, 4, true);
            p.setAlpha(82);
            p.setFilterBitmap(true);
            c.drawBitmap(wash, null, new RectF(-w * 0.1f, -h * 0.2f, w * 1.1f, h * 1.1f), p);
            p.setAlpha(255);
        } else {
            gradient(0, 0, 0, h * 0.8f, Accent.grey(0xFF1A1F27), Theme.PANEL);
            c.drawRect(0, 0, w, h, p);
        }
        gradient(0, h * 0.35f, 0, h, Theme.PANEL & 0xFFFFFF, Theme.PANEL & 0xFFFFFF | 0xF0000000);
        c.drawRect(0, h * 0.35f, w, h, p);
        p.setShader(null);
    }

    private void header(float left, float top, float right) {
        type(mono, 11, Theme.QUIET, 0.12f);
        if (!m.preview || right - left > 360) {
            c.drawText(m.kicker.toUpperCase(java.util.Locale.ROOT), left, top + 13, p);
        }
        if (m.preview) {
            // a choice looked at, not set yet
            String tag = "PREVIEW  A TO SET";
            float wide = p.measureText(tag) + 18;
            stroke(Theme.LIT, 1);
            c.drawRoundRect(new RectF(right - wide, top - 1, right, top + 20), 6, 6, p);
            type(mono, 11, Theme.LIT, 0.12f);
            c.drawText(tag, right - wide + 9, top + 13.5f, p);
        }
    }

    private void hints(float left, float top, float right) {
        float x = left;
        for (String hint : m.hints) {
            String[] parts = hint.split("=", 2);
            boolean main = parts[0].startsWith("*");
            float need = 0;
            type(reading, 14, Theme.QUIET, 0);
            need += p.measureText(parts[1]) + 8;
            for (String key : parts[0].replace("*", "").split(" ")) {
                need += key.length() > 1 ? 12 + key.length() * 7 : 25;
            }
            if (x + need > right) {
                break;
            }
            for (String key : parts[0].replace("*", "").split(" ")) {
                x += glyph(key, x, top, main ? Theme.TEXT : Theme.QUIET, main) + 5;
            }
            type(reading, 14, Theme.QUIET, 0);
            c.drawText(parts[1], x + 1, top + 15, p);
            x += p.measureText(parts[1]) + 18;
        }
    }

    /** a controller key, 20 high; how wide it came out. */
    private float glyph(String key, float x, float y, int color, boolean filled) {
        float wide = key.length() > 1 ? 10 + key.length() * 7 : 20;
        RectF box = new RectF(x + 0.75f, y + 0.75f, x + wide - 0.75f, y + 19.25f);
        float round = key.length() > 1 || "L".equals(key) || "R".equals(key) ? 5 : 10;
        if (filled) {
            fill(color);
        } else {
            stroke(color, 1.5f);
        }
        c.drawRoundRect(box, round, round, p);
        type(mono, 11, filled ? Theme.ON_LIT : color, 0);
        center(key, x + wide / 2, y + 14);
        return wide;
    }

    /** the title, its value, and a line or two on it. */
    private void words(float left, float top, float right, float bottom, boolean big) {
        boolean game = "games".equals(m.kind) || "game".equals(m.kind);
        float size = big ? 26 : right - left < 210 ? 19 : 22, y = top;
        if (game) {
            // on one line, smaller, before it's cut
            while (big && size > 17 && measure(m.title.toUpperCase(java.util.Locale.ROOT), wide, size, 0.03f) > right - left) {
                size--;
            }
            y = lines(m.title, wide, size, Theme.TEXT, left, y, right, big ? 1 : 3, big);
            if (!m.line.isEmpty()) {
                type(mono, 11, Accent.grey(0xFF8F98A6), 0.02f);
                // broken between its parts where it doesn't fit, not cut
                String rest = m.line;
                while (!rest.isEmpty()) {
                    String here = rest;
                    int at = rest.length();
                    while (p.measureText(here) > right - left && (at = here.lastIndexOf("  \u00B7  ")) > 0) {
                        here = here.substring(0, at);
                    }
                    rest = here.length() < rest.length() ? rest.substring(here.length() + 5) : "";
                    here = cut(here, right - left);
                    if (big) {
                        center(here, (left + right) / 2, y + 13);
                    } else {
                        c.drawText(here, left, y + 13, p);
                    }
                    y += 15;
                }
                y += 7;
            }
            if (!m.stats.isEmpty() && bottom - y > 34) {
                stats(left, y + 6, right, bottom, big);
            } else if (!m.text.isEmpty()) {
                lines(m.text, reading, 14, Theme.QUIET, left, y + 4, right, Math.max(1, (int) ((bottom - y - 4) / 19)), big);
            }
            return;
        }
        float room = right - left;
        float name = measure(m.title.toUpperCase(java.util.Locale.ROOT), wide, size, 0.03f);
        float set = m.value.isEmpty() ? 0 : measure(m.value.toUpperCase(java.util.Locale.ROOT), wide, size, 0.03f) + 14;
        type(wide, size, Theme.TEXT, 0.03f);
        if (name + set <= room) {
            c.drawText(m.title.toUpperCase(java.util.Locale.ROOT), left, y + size * 0.86f, p);
            type(wide, size, Theme.LIT, 0.03f);
            c.drawText(m.value.toUpperCase(java.util.Locale.ROOT), left + name + 14, y + size * 0.86f, p);
            y += size + 6;
        } else {
            y = lines(m.title, wide, size, Theme.TEXT, left, y, right, 2, false);
            if (!m.value.isEmpty()) {
                y = lines(m.value, wide, size - 3, Theme.LIT, left, y, right, 1, false);
            }
        }
        int fit = (int) ((bottom - y) / 19);
        if (fit > 0 && !m.text.isEmpty()) {
            lines(m.text, reading, 14, Theme.QUIET, left, y, right, Math.min(fit, big ? 2 : 7), false);
        }
    }

    /** a game's figures, in a row or in twos. */
    private void stats(float left, float top, float right, float bottom, boolean row) {
        int across = row ? m.stats.size() : 2;
        float each = (right - left - 8 * (across - 1)) / across;
        for (int i = 0; i < m.stats.size(); i++) {
            float x = left + (i % across) * (each + 8), y = top + (i / across) * 50;
            if (y + 42 > bottom + 1) {
                break;
            }
            fill(Accent.light ? 0x0F000000 : 0x33000000);
            RectF box = new RectF(x, y, x + each, y + 42);
            c.drawRoundRect(box, 8, 8, p);
            type(mono, 10, Theme.QUIET, 0.1f);
            c.drawText(cut(m.stats.get(i)[0].toUpperCase(java.util.Locale.ROOT), each - 18), x + 10, y + 15, p);
            type(wide, 17, m.stats.get(i).length > 2 ? Integer.parseInt(m.stats.get(i)[2]) : Theme.TEXT, 0.02f);
            c.drawText(cut(m.stats.get(i)[1], each - 18), x + 10, y + 34, p);
        }
    }

    private void stage(RectF at) {
        switch (m.kind) {
            case "games":
            case "game":
                shelf(at);
                break;
            case "orientation":
                orientation(at);
                break;
            case "aspect":
            case "settings":
                device(at, true, false);
                break;
            case "overlay":
                overlay(at);
                break;
            case "cap":
            case "between":
            case "fast":
                frames(at);
                break;
            case "stick":
                stick(at);
                break;
            case "dead":
                dead(at);
                break;
            case "accent":
                accent(at);
                break;
            case "letters":
                faceButtons(at);
                break;
            case "cursor":
                cursor(at);
                break;
            case "driver":
                driver(at);
                break;
            case "layout":
            case "screens":
                device(at, false, false);
                break;
            case "touch":
                device(at, false, true);
                break;
            case "resolution":
                resolution(at);
                break;
            case "smooth":
                smooth(at);
                break;
            case "filters":
                filters(at);
                break;
            case "keyboard":
                keyboard(at);
                break;
            case "api":
                api(at);
                break;
            case "storage":
                storage(at);
                break;
            case "folder":
            case "source":
                folder(at);
                break;
            case "logs":
                logs(at);
                break;
            case "shelf":
                shelfOfFound(at);
                break;
            case "rom":
                rom(at);
                break;
            case "keys":
                key(at);
                break;
            case "precache":
                precache(at);
                break;
            case "building":
            case "built":
                building(at);
                break;
            default:
                mark(at);
        }
    }

    // ---- where the screens go, as frontend/src/layout.rs has it

    /** the top screen's width over its height for the aspect set, on a display this size. */
    private static float ratio(Model m, float w, float h) {
        switch (m.aspect) {
            case "FourThree":
            case "Crop":
                return 4 / 3f;
            case "SixteenTen":
                return 1.6f;
            case "SixteenNine":
                return 16 / 9f;
            case "Stretch":
                return 5 / 3f;
            default:
                // widescreen makes it wider where the display is
                boolean on = "On".equals(m.widescreen) || "Auto".equals(m.widescreen) && w * 3 > h * 5;
                return !on ? 5 / 3f : w >= h && w * 3 < h * 5 ? 4 / 3f : 16 / 9f;
        }
    }

    /**
     * the top and the bottom screen's places: the display each is on, then
     * left, top, width and height on it, in its pixels.
     */
    static float[][] places(Model m) {
        boolean upright = m.orientation == 2;
        m.again = null;
        float w = upright ? Math.min(m.mainW, m.mainH) : m.mainW, h = upright ? Math.max(m.mainW, m.mainH) : m.mainH;
        if (m.mode == STACKED || m.mode == TWO && !m.oneScreen) {
            float[][] displays = {{w, h}, {upright ? m.secondH : m.secondW, upright ? m.secondW : m.secondH}};
            boolean both = "Stretch".equals(m.aspect) || "Both".equals(m.stretched);
            float[][] out = new float[2][];
            for (int screen = 0; screen < 2; screen++) {
                int on = m.swapped ? 1 - screen : screen;
                float dw = displays[on][0], dh = displays[on][1];
                boolean fills = both || (screen == 0 ? "Top" : "Bottom").equals(m.stretched);
                // on a display each, the screens keep the 3DS's own shapes
                float sw = screen == 1 ? 320 : m.mode == TWO ? 400 : 240 * ratio(m, dw, dh);
                float scale = Math.min(dw / sw, dh / 240);
                if (m.mode == STACKED && "Integer".equals(m.aspect) && scale >= 1) {
                    scale = (float) Math.floor(scale);
                }
                float a = fills ? dw : Math.round(sw * scale), b = fills ? dh : Math.round(240 * scale);
                out[screen] = new float[] {on, (dw - a) / 2, (dh - b) / 2, a, b};
            }
            return out;
        }
        // upright with touch controls: the screens over them
        boolean over = upright && m.touch;
        float room = over ? h * 11 / 20 : h;
        float[] top = {240 * ratio(m, w, room), 240}, bottom = {320, 240};
        float[] first = m.swapped ? bottom : top, second = m.swapped ? top : bottom;
        float[] a, b;
        switch (m.layout) {
            case "Overlay": {
                float s = snap(m, Math.min(w / first[0], room / first[1])), big = first[0] * s, tall = 240 * s;
                float high = tall * m.smallSize / 100, wide = high * second[0] / second[1];
                boolean right = m.corner.endsWith("Right"), low = m.corner.startsWith("Bottom");
                a = new float[] {right ? 0 : w - big, low ? 0 : room - tall, big, tall};
                b = new float[] {right ? w - wide : 0, low ? room - high : 0, wide, high};
                break;
            }
            case "Hybrid": {
                float beside = Math.max(top[0], bottom[0]) / 2, s = snap(m, Math.min(w / (first[0] + beside), room / 240));
                float left = (w - (first[0] + beside) * s) / 2, high = (room - 240 * s) / 2, x = left + first[0] * s;
                a = new float[] {left, high, first[0] * s, 240 * s};
                float[] upper = {x, high, top[0] * s / 2, 120 * s}, lower = {x, high + 120 * s, bottom[0] * s / 2, 120 * s};
                b = m.swapped ? upper : lower;
                m.again = m.swapped ? lower : upper;
                break;
            }
            case "TopOnly": {
                float s = snap(m, Math.min(w / first[0], room / first[1]));
                a = new float[] {(w - first[0] * s) / 2, (room - 240 * s) / 2, first[0] * s, 240 * s};
                b = null;
                break;
            }
            case "SideBySide": {
                float s = snap(m, Math.min(w / (first[0] + second[0]), room / 240)), left = (w - (first[0] + second[0]) * s) / 2;
                a = new float[] {left, (room - 240 * s) / 2, first[0] * s, 240 * s};
                b = new float[] {left + first[0] * s, (room - 240 * s) / 2, second[0] * s, 240 * s};
                break;
            }
            case "BigBeside": {
                float fit = Math.min(w / (first[0] + second[0] / 2), room / 240), s = snap(m, fit), t = snap(m, fit / 2);
                float left = (w - first[0] * s - second[0] * t) / 2, high = (room - 240 * s) / 2;
                a = new float[] {left, high, first[0] * s, 240 * s};
                b = new float[] {left + first[0] * s, high, second[0] * t, 240 * t};
                break;
            }
            default: {
                float big = "Original".equals(m.layout) ? 1 : 1.3f, small = "Original".equals(m.layout) ? 1 : 0.7f;
                float across = Math.max(first[0] * big, second[0] * small), down = 240 * (big + small);
                float fit = Math.min(w / across, room / down), s = snap(m, big * fit);
                float grown = small * fit;
                if (w / across < room / down) {
                    grown = Math.max(small * fit, Math.min(Math.min(big * fit, (room - 240 * s) / 240), w / second[0]));
                }
                grown = snap(m, grown);
                float y = (room - 240 * (s + grown)) / 2;
                a = new float[] {(w - first[0] * s) / 2, y, first[0] * s, 240 * s};
                b = new float[] {(w - second[0] * grown) / 2, y + 240 * s, second[0] * grown, 240 * grown};
            }
        }
        if ("Stretch".equals(m.aspect)) {
            // the two pulled out over all the room there is
            float l = Math.min(a[0], b == null ? a[0] : b[0]), t = Math.min(a[1], b == null ? a[1] : b[1]);
            float r = Math.max(a[0] + a[2], b == null ? 0 : b[0] + b[2]), d = Math.max(a[1] + a[3], b == null ? 0 : b[1] + b[3]);
            boolean beside = b != null && Math.abs(b[0] - a[0] - a[2]) < 1;
            float fx = w / (r - l), fy = room / (d - t);
            for (float[] each : b == null ? new float[][] {a} : new float[][] {a, b}) {
                each[1] = (each[1] - t) * fy;
                each[3] *= fy;
                each[0] = beside ? (each[0] - l) * fx : 0;
                each[2] = beside ? each[2] * fx : w;
            }
        }
        if (over) {
            float lift = Math.min(a[1], b == null ? a[1] : b[1]);
            a[1] -= lift;
            if (b != null) {
                b[1] -= lift;
            }
        }
        float[] one = {0, a[0], a[1], a[2], a[3]}, two = b == null ? null : new float[] {0, b[0], b[1], b[2], b[3]};
        return m.swapped ? new float[][] {two, one} : new float[][] {one, two};
    }

    private static float snap(Model m, float scale) {
        return "Integer".equals(m.aspect) && scale >= 1 ? (float) Math.floor(scale) : scale;
    }

    // ---- this device, with a game on it

    /** the device front on, its displays in their real shapes, the game's screens where they'll be. */
    private void device(RectF at, boolean sizes, boolean controls) {
        // both screens on one of two displays: that one alone, as big as fits
        boolean two = m.mode == STACKED || m.mode == TWO && !m.oneScreen;
        boolean upright = m.orientation == 2;
        float w = upright ? Math.min(m.mainW, m.mainH) : m.mainW, h = upright ? Math.max(m.mainW, m.mainH) : m.mainH;
        float w2 = upright ? m.secondH : m.secondW, h2 = upright ? m.secondW : m.secondH;
        float frame = 9, gap = two ? 12 : 0;
        // the smaller display drawn at the other's scale, as they're near the same size in the hand
        float wide = two ? Math.max(w, w2 * h / h2) : w;
        // side by side where there's width for it and not height, one over the other as they are otherwise
        boolean flat = two && ("orientation".equals(m.kind) ? upright : at.width() > at.height() * 1.25f);
        float across = flat ? w + w2 * h / h2 : wide, down = flat ? h : two ? h * 2 : h;
        float label = sizes && at.height() > 130 ? 20 : 0;
        float scale = Math.min((at.width() - (flat ? 4 : 2) * frame - (flat ? gap : 0)) / across, (at.height() - label - (two && !flat ? 4 : 2) * frame - (flat ? 0 : gap)) / down);
        float aw = w * scale, ah = h * scale, bw = two ? w2 * h / h2 * scale : 0, bh = ah;
        float all = flat ? aw + bw + gap + 4 * frame : Math.max(aw, bw) + 2 * frame;
        float tall = flat ? ah + 2 * frame : two ? ah + bh + gap + 4 * frame : ah + 2 * frame;
        float x = at.centerX() - all / 2, y = at.top + (at.height() - label - tall) / 2;
        RectF[] glass = new RectF[two ? 2 : 1];
        glass[0] = new RectF(x + frame + (flat ? 0 : (all - 2 * frame - aw) / 2), y + frame, 0, 0);
        glass[0].right = glass[0].left + aw;
        glass[0].bottom = glass[0].top + ah;
        if (two) {
            float bx = flat ? glass[0].right + 2 * frame + gap : x + (all - bw) / 2, by = flat ? y + frame : glass[0].bottom + 2 * frame + gap;
            glass[1] = new RectF(bx, by, bx + bw, by + bh);
        }
        for (RectF each : glass) {
            shell(each, frame);
        }
        float[][] now = places(m), then = places(was);
        String[] names = {"top", "bottom"};
        // the small screen over the big one, where one's over the other
        for (int turn = 0; turn < 2; turn++) {
            int screen = m.swapped ? 1 - turn : turn;
            if (now[screen] == null) {
                continue;
            }
            float[] to = now[screen], from = then[screen] == null || then[screen][0] != to[0] ? to : then[screen];
            RectF on = glass[(int) to[0]];
            float sx = on.width() / (to[0] == 0 ? w : w2), sy = on.height() / (to[0] == 0 ? h : h2);
            RectF place = new RectF(on.left + mid(from[1], to[1]) * sx, on.top + mid(from[2], to[2]) * sy, 0, 0);
            place.right = place.left + mid(from[3], to[3]) * sx;
            place.bottom = place.top + mid(from[4], to[4]) * sy;
            c.save();
            c.clipRect(on);
            game(screen, place, turn == 1 && "Overlay".equals(m.layout) && !(two && !m.oneScreen) ? m.smallSolid * 255 / 100 : 255);
            if (turn == 1 && m.again != null) {
                float[] third = m.again;
                game(m.swapped ? 1 : 0, new RectF(on.left + third[0] * sx, on.top + third[1] * sy, on.left + (third[0] + third[2]) * sx, on.top + (third[1] + third[3]) * sy), 255);
            }
            c.restore();
            if (("screens".equals(m.kind) || "layout".equals(m.kind)) && place.width() > 44) {
                tag(place.width() > 110 ? names[screen] + " screen" : names[screen], place.left + 4, place.top + 4);
            }
        }
        if (controls && m.touch) {
            controls(glass[0], mid(was.touch ? was.solid : 0, m.solid) / 100f);
        }
        if (label > 0) {
            float used = 0, all2 = 0;
            for (int i = 0; i < 2; i++) {
                used += now[i] == null ? 0 : now[i][3] * now[i][4];
            }
            all2 = w * h + (two ? w2 * h2 : 0);
            String said = Math.round(now[0] == null ? 0 : now[0][3]) + " \u00D7 " + Math.round(now[0] == null ? 0 : now[0][4]) + " top"
                    + (now[1] == null ? "" : "   " + Math.round(now[1][3]) + " \u00D7 " + Math.round(now[1][4]) + " bottom");
            String share = Math.round(used * 100 / all2) + "% of the glass";
            type(mono, at.width() < 330 ? 11 : 12, Theme.QUIET, 0);
            if (p.measureText(said + "   " + share) <= at.width()) {
                said += "   " + share;
            } else if (p.measureText(said) > at.width()) {
                said = share;
            }
            center(cut(said, at.width()), at.centerX(), at.bottom - 3);
        }
    }

    /** a display's glass in its shell. */
    private void shell(RectF glass, float frame) {
        RectF body = new RectF(glass.left - frame, glass.top - frame, glass.right + frame, glass.bottom + frame);
        fill(Accent.grey(0xFF23272E));
        c.drawRoundRect(body, 13, 13, p);
        stroke(Accent.grey(0xFF59616D), 1);
        c.drawRoundRect(body, 13, 13, p);
        fill(0xFF000000);
        c.drawRoundRect(new RectF(glass.left - 2, glass.top - 2, glass.right + 2, glass.bottom + 2), 4, 4, p);
    }

    private void tag(String words, float x, float y) {
        type(mono, 10, 0xFFF3F5F8, 0.08f);
        String said = words.toUpperCase(java.util.Locale.ROOT);
        float wide = p.measureText(said) + 12;
        fill(0xCC0A0B0D);
        c.drawRoundRect(new RectF(x, y, x + wide, y + 18), 5, 5, p);
        type(mono, 10, 0xFFF3F5F8, 0.08f);
        c.drawText(said, x + 6, y + 12.5f, p);
    }

    private void orientation(RectF at) {
        if (m.orientation != 0) {
            device(at, false, false);
            return;
        }
        // both ways at once, an arrow turning between them
        int set = m.orientation;
        boolean stacked = at.width() < 340;
        RectF left = stacked ? new RectF(at.left, at.top, at.right, at.top + at.height() * 0.44f) : new RectF(at.left, at.top, at.left + at.width() * 0.52f, at.bottom);
        RectF right = stacked ? new RectF(at.left, at.top + at.height() * 0.5f, at.right, at.bottom) : new RectF(at.left + at.width() * 0.64f, at.top, at.right, at.bottom);
        Model now = was;
        was = m;
        m.orientation = 1;
        device(left, false, false);
        m.orientation = 2;
        device(right, false, false);
        m.orientation = set;
        was = now;
        if (!stacked) {
            float x = at.left + at.width() * 0.585f, y = at.centerY(), r = 17;
            stroke(Theme.LIT, 2.5f);
            c.drawArc(new RectF(x - r, y - r, x + r, y + r), 200, 220, false, p);
            fill(Theme.LIT);
            float ex = x + r * (float) Math.cos(Math.toRadians(60)), ey = y + r * (float) Math.sin(Math.toRadians(60));
            Path head = new Path();
            head.moveTo(ex - 10, ey + 1);
            head.lineTo(ex + 3, ey - 7);
            head.lineTo(ex + 3, ey + 8);
            head.close();
            c.drawPath(head, p);
        }
    }

    /** the touch controls as they lie over a game. */
    private void controls(RectF on, float solid) {
        float u = Math.min(on.width(), on.height()) / 100;
        int ink = Math.round(255 * Math.max(0.1f, solid)) << 24 | 0xFFFFFF;
        float low = on.bottom - 25 * u;
        fill(ink);
        // the circle pad, the d-pad, the buttons, the shoulders
        c.drawCircle(on.left + 19 * u, low - 14 * u, 11 * u, p);
        RectF bar = new RectF(on.left + 10 * u, low + 11 * u, on.left + 28 * u, low + 17 * u);
        c.drawRoundRect(bar, 1.5f * u, 1.5f * u, p);
        c.drawRoundRect(new RectF(on.left + 16 * u, low + 5 * u, on.left + 22 * u, low + 23 * u), 1.5f * u, 1.5f * u, p);
        float bx = on.right - 21 * u, by = low - 8 * u;
        float[][] spots = {{11, 0}, {0, 11}, {0, -11}, {-11, 0}};
        for (float[] spot : spots) {
            c.drawCircle(bx + spot[0] * u, by + spot[1] * u, 6.4f * u, p);
        }
        c.drawRoundRect(new RectF(on.left + 5 * u, on.top + 5 * u, on.left + 29 * u, on.top + 14 * u), 3 * u, 3 * u, p);
        c.drawRoundRect(new RectF(on.right - 29 * u, on.top + 5 * u, on.right - 5 * u, on.top + 14 * u), 3 * u, 3 * u, p);
        c.drawRoundRect(new RectF(on.right - 30 * u, low + 15 * u, on.right - 18 * u, low + 20 * u), 2 * u, 2 * u, p);
        c.drawRoundRect(new RectF(on.right - 15 * u, low + 15 * u, on.right - 3 * u, low + 20 * u), 2 * u, 2 * u, p);
        String[] letters = {"A", "B", "X", "Y"};
        for (int i = 0; i < 4; i++) {
            type(mono, 7 * u, (ink & 0xFF000000) | 0x10131A, 0);
            center(letters[i], bx + spots[i][0] * u, by + spots[i][1] * u + 2.6f * u);
        }
    }

    // ---- the picture on the screens: a harbour, drawn, so any resolution can be shown

    private Bitmap[] shots = new Bitmap[2];

    private void game(int screen, RectF at) {
        game(screen, at, 255);
    }

    private void game(int screen, RectF at, int solid) {
        if (shots[screen] == null) {
            shots[screen] = shot(screen, 2, 0, 0, screen == 0 ? 400 : 320, 240, true);
        }
        p.setShader(null);
        p.setAlpha(solid);
        p.setFilterBitmap(true);
        c.drawBitmap(shots[screen], null, at, p);
        p.setAlpha(255);
    }

    /** part of a screen's picture drawn at so many times the 3DS's pixels. */
    private Bitmap shot(int screen, float times, float left, float top, float w, float h, boolean soft) {
        Bitmap out = Bitmap.createBitmap(Math.max(1, Math.round(w * times)), Math.max(1, Math.round(h * times)), Bitmap.Config.ARGB_8888);
        Canvas onto = new Canvas(out);
        onto.scale(out.getWidth() / w, out.getHeight() / h);
        onto.translate(-left, -top);
        Paint ink = new Paint();
        ink.setAntiAlias(soft);
        if (screen == 0) {
            harbour(onto, ink);
        } else {
            chart(onto, ink);
        }
        return out;
    }

    private static void harbour(Canvas c, Paint p) {
        p.setStyle(Paint.Style.FILL);
        p.setShader(new LinearGradient(0, 0, 0, 150, 0xFF5FB4E8, 0xFFF6DDB0, Shader.TileMode.CLAMP));
        c.drawRect(0, 0, 400, 150, p);
        p.setShader(null);
        // clouds
        p.setColor(0xFFFDF6E8);
        for (float[] at : new float[][] {{70, 42, 15}, {90, 36, 20}, {112, 44, 14}, {292, 28, 11}, {308, 24, 15}, {326, 30, 10}}) {
            c.drawCircle(at[0], at[1], at[2], p);
        }
        c.drawRect(62, 44, 120, 57, p);
        c.drawRect(286, 28, 332, 39, p);
        // hills, the far ones pale
        shape(c, p, 0xFF9CBFA8, 0, 150, 0, 118, 60, 92, 118, 120, 170, 98, 236, 128, 290, 104, 400, 132, 400, 150);
        shape(c, p, 0xFF4E9A63, 0, 150, 0, 128, 44, 112, 96, 138, 150, 150);
        shape(c, p, 0xFF3F8456, 250, 150, 300, 122, 352, 112, 400, 126, 400, 150);
        // the sea
        p.setShader(new LinearGradient(0, 150, 0, 240, 0xFF2E8FC0, 0xFF14527F, Shader.TileMode.CLAMP));
        c.drawRect(0, 150, 400, 240, p);
        p.setShader(null);
        p.setColor(0xFF7CC4E0);
        for (float[] wave : new float[][] {{30, 170, 44}, {150, 164, 30}, {250, 176, 52}, {90, 196, 60}, {330, 200, 46}, {210, 214, 70}, {20, 222, 52}}) {
            c.drawRect(wave[0], wave[1], wave[0] + wave[2], wave[1] + 2, p);
        }
        // the headland and its lighthouse
        shape(c, p, 0xFF6B4F3C, 268, 240, 286, 186, 316, 164, 400, 156, 400, 240);
        shape(c, p, 0xFF59A35C, 286, 184, 316, 162, 400, 153, 400, 172, 330, 176);
        shape(c, p, 0xFFF4EFE6, 334, 164, 340, 84, 362, 84, 368, 164);
        shape(c, p, 0xFFD8473B, 335.5f, 144, 337.4f, 118, 364.6f, 118, 366.5f, 144);
        shape(c, p, 0xFFD8473B, 339, 98, 340, 84, 362, 84, 363, 98);
        p.setColor(0xFF2B3440);
        c.drawRect(335, 78, 367, 84, p);
        p.setColor(0xFFFFD766);
        c.drawRect(342, 62, 360, 78, p);
        shape(c, p, 0xFFB8362D, 337, 62, 351, 48, 365, 62);
        p.setColor(0xFF2B3440);
        c.drawRect(347, 148, 355, 164, p);
        // a boat
        shape(c, p, 0xFFFAF4E6, 160, 112, 160, 182, 108, 182);
        shape(c, p, 0xFFF2B33D, 166, 122, 166, 182, 196, 182);
        p.setColor(0xFF3A2A20);
        c.drawRect(161, 104, 165, 190, p);
        shape(c, p, 0xFF8A3B2E, 100, 188, 206, 188, 190, 208, 116, 208);
        p.setColor(0xFFF4EFE6);
        c.drawRect(104, 191, 203, 194, p);
        // a pine
        shape(c, p, 0xFF23553A, 384, 158, 372, 158, 384, 112, 396, 158);
        p.setColor(0xFF4A3326);
        c.drawRect(381, 158, 387, 166, p);
    }

    /** the bottom screen: the harbour's chart and what's in the bag. */
    private static void chart(Canvas c, Paint p) {
        p.setStyle(Paint.Style.FILL);
        p.setColor(0xFFEFE2C2);
        c.drawRect(0, 0, 320, 240, p);
        p.setColor(0xFF9CCFDD);
        c.drawRoundRect(new RectF(12, 12, 212, 228), 8, 8, p);
        shape(c, p, 0xFF8DBE74, 12, 70, 60, 58, 92, 90, 70, 128, 26, 134, 12, 122);
        shape(c, p, 0xFF8DBE74, 130, 228, 150, 170, 190, 148, 212, 156, 212, 228);
        shape(c, p, 0xFFD9C388, 60, 58, 92, 90, 84, 104, 58, 74);
        p.setColor(0xFFB5503F);
        for (int i = 0; i < 6; i++) {
            c.drawRect(96 + i * 13, 100 + i * 9, 103 + i * 13, 104 + i * 9, p);
        }
        p.setColor(0xFFD8473B);
        c.drawCircle(178, 162, 7, p);
        p.setColor(0xFFFDF6E8);
        c.drawCircle(178, 162, 3, p);
        for (int i = 0; i < 4; i++) {
            p.setColor(i == 0 ? 0xFFF2B33D : 0xFFD9C9A2);
            c.drawRoundRect(new RectF(226, 12 + i * 55, 308, 59 + i * 55), 8, 8, p);
            p.setColor(new int[] {0xFFFDF6E8, 0xFF59A35C, 0xFFD8473B, 0xFF2E8FC0}[i]);
            c.drawCircle(248, 35.5f + i * 55, 12, p);
            p.setColor(0xFF6B4F3C);
            c.drawRect(268, 29 + i * 55, 298, 33 + i * 55, p);
            c.drawRect(268, 39 + i * 55, 288, 43 + i * 55, p);
        }
    }

    private static void shape(Canvas c, Paint p, int color, float... at) {
        Path path = new Path();
        path.moveTo(at[0], at[1]);
        for (int i = 2; i < at.length; i += 2) {
            path.lineTo(at[i], at[i + 1]);
        }
        path.close();
        p.setColor(color);
        c.drawPath(path, p);
    }

    // ---- sharpness

    /** the lighthouse at the resolution set, close enough to count its pixels, and what it costs. */
    private void resolution(RectF at) {
        boolean flat = at.width() > 380;
        float times = m.resolution;
        RectF view = flat ? new RectF(at.left, at.top, at.left + Math.min(at.width() * 0.62f, at.height() * 5 / 3), at.bottom)
                : new RectF(at.left, at.top, at.right, at.top + Math.min(at.height() - 46, at.width() * 0.62f));
        // the part of the picture with the lighthouse and the boat's sail, as wide as the view
        float h = 96, w = h * view.width() / view.height(), left = Math.min(400 - w, 372 - w * 0.62f);
        Bitmap drawn = shot(0, Math.min(times, view.width() * m.density / w), left, 46, w, h, false);
        c.save();
        Path round = new Path();
        round.addRoundRect(view, 10, 10, Path.Direction.CW);
        c.clipPath(round);
        p.setAlpha(255);
        p.setShader(null);
        p.setFilterBitmap(false);
        c.drawBitmap(drawn, null, view, p);
        c.restore();
        stroke(Accent.grey(0xFF59616D), 1);
        c.drawRoundRect(view, 10, 10, p);
        tag("4\u00D7 closer", view.left + 8, view.top + 8);
        // the figures: the picture's size, and the pixels to fill against the 3DS's own
        float x = flat ? view.right + 20 : at.left, y = flat ? at.top + 4 : view.bottom + 10;
        String size = Math.round(400 * times) + " \u00D7 " + Math.round(240 * times);
        if (!flat) {
            type(wide, 20, Theme.TEXT, 0.02f);
            c.drawText(size, x, y + 16, p);
            meter(x, y + 26, at.right, times);
            return;
        }
        type(mono, 11, Theme.QUIET, 0.1f);
        c.drawText("TOP SCREEN", x, y + 10, p);
        type(wide, 28, Theme.TEXT, 0.02f);
        c.drawText(cut(size, at.right - x), x, y + 40, p);
        type(mono, 11, Theme.QUIET, 0.1f);
        c.drawText("PIXELS TO DRAW", x, y + 72, p);
        float cost = times * times;
        type(wide, 28, cost > 16 ? Theme.SIGNAL : Theme.LIT, 0.02f);
        c.drawText((cost < 1 ? String.format(java.util.Locale.ROOT, "%.2f", cost) : String.valueOf(Math.round(cost))) + "\u00D7", x, y + 102, p);
        meter(x, y + 116, at.right, times);
        if (at.height() > 200) {
            // one of the 3DS's pixels, cut into as many as are drawn for it
            float side = Math.min(at.right - x, at.bottom - y - 150);
            if (side > 40) {
                side = Math.min(side, 96);
                float ty = at.bottom - side;
                int cells = Math.max(1, Math.round(times));
                fill(0xFF1D3A56);
                c.drawRoundRect(new RectF(x, ty, x + side, ty + side), 4, 4, p);
                stroke(Theme.GLOW, cells > 6 ? 0.7f : 1.2f);
                c.drawRoundRect(new RectF(x, ty, x + side, ty + side), 4, 4, p);
                for (int i = 1; i < cells; i++) {
                    c.drawLine(x + side * i / cells, ty, x + side * i / cells, ty + side, p);
                    c.drawLine(x, ty + side * i / cells, x + side, ty + side * i / cells, p);
                }
                type(mono, 11, Theme.QUIET, 0.02f);
                if (at.right - x - side > 60) {
                    c.drawText("one 3DS", x + side + 10, ty + side / 2 - 3, p);
                    c.drawText("pixel", x + side + 10, ty + side / 2 + 12, p);
                }
            }
        }
    }

    /** how hard the GPU has it, twelve notches, lit to the resolution's. */
    private void meter(float left, float top, float right, float times) {
        float[] steps = {0.5f, 0.75f, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10};
        float each = (right - left - 11 * 3) / 12;
        for (int i = 0; i < 12; i++) {
            fill(steps[i] > times + 0.01f ? Accent.grey(0xFF2C3037) : i < 5 ? Theme.OK : i < 7 ? 0xFFF6CE48 : Theme.SIGNAL);
            c.drawRoundRect(new RectF(left + i * (each + 3), top, left + i * (each + 3) + each, top + 10), 2, 2, p);
        }
    }

    /** the same few pixels scaled to this display both ways, close up. */
    private void smooth(RectF at) {
        boolean flat = at.width() > at.height() * 1.2f;
        float gap = 16;
        float[] place = places(m)[0];
        float scale = place == null ? 1.6f : place[3] / 400;
        for (int i = 0; i < 2; i++) {
            RectF box = flat ? new RectF(at.left + i * (at.width() + gap) / 2, at.top, at.left + i * (at.width() + gap) / 2 + (at.width() - gap) / 2, at.bottom - 24)
                    : new RectF(at.left, at.top + i * (at.height() + 6) / 2, at.right, at.top + i * (at.height() + 6) / 2 + (at.height() - 6) / 2);
            boolean soft = i == 0, chosen = soft == m.smooth;
            // the 3DS's pixels first, then these stretched to the display's
            int wide = flat ? 34 : 44, high = Math.max(8, Math.round(wide * box.height() / box.width()));
            Bitmap own = shot(0, 1, 332, 52, wide, high, false);
            Bitmap shown = Bitmap.createScaledBitmap(own, Math.max(1, Math.round(wide * scale)), Math.max(1, Math.round(high * scale)), soft);
            c.save();
            Path round = new Path();
            round.addRoundRect(box, 10, 10, Path.Direction.CW);
            c.clipPath(round);
            p.setShader(null);
            p.setAlpha(chosen ? 255 : 190);
            p.setFilterBitmap(false);
            c.drawBitmap(shown, null, box, p);
            p.setAlpha(255);
            c.restore();
            stroke(chosen ? Theme.LIT : Accent.grey(0xFF454C57), chosen ? 2.5f : 1);
            c.drawRoundRect(box, 10, 10, p);
            if (flat) {
                type(wide(), 16, chosen ? Theme.LIT : Theme.QUIET, 0.06f);
                center(soft ? "ON" : "OFF", box.centerX(), at.bottom - 4);
            } else {
                tag(soft ? "On" : "Off", box.left + 8, box.top + 8);
            }
        }
    }

    private Typeface wide() {
        return wide;
    }

    /** the picture without a filter and with it, close enough to see what it does to each of the 3DS's pixels. */
    private void filters(RectF at) {
        boolean both = at.width() > 380 && !m.filter.isEmpty();
        float gap = 16, wide = both ? (at.width() - gap) / 2 : at.width();
        for (int i = both ? 0 : 1; i < 2; i++) {
            RectF box = new RectF(at.left + (both ? i * (wide + gap) : 0), at.top, 0, at.bottom);
            box.right = box.left + wide;
            Bitmap drawn = filtered(i == 0 ? "" : m.filter, box);
            c.save();
            Path round = new Path();
            round.addRoundRect(box, 10, 10, Path.Direction.CW);
            c.clipPath(round);
            p.setShader(null);
            p.setAlpha(255);
            p.setFilterBitmap(false);
            c.drawBitmap(drawn, null, box, p);
            c.restore();
            boolean on = i == 1 && !m.filter.isEmpty();
            stroke(on ? Theme.LIT : Accent.grey(0xFF59616D), on ? 2.5f : 1);
            c.drawRoundRect(box, 10, 10, p);
            tag(i == 0 || m.filter.isEmpty() ? "Off" : m.filter, box.left + 8, box.top + 8);
        }
    }

    /** what frontend/src/filters does, worked out for each of this display's pixels as their shaders do, some of them, four times as large. */
    private Bitmap filtered(String filter, RectF box) {
        int across = Math.max(1, Math.round(box.width() * m.density / 4)), down = Math.max(1, Math.round(box.height() * m.density / 4));
        float[] place = places(m)[0];
        // the display's pixels to each of the 3DS's
        float scale = Math.max(1, (place == null ? m.mainW : place[3]) / 400);
        float wide = across / scale, high = down / scale, left = Math.max(0, Math.min(400 - wide, 351 - wide / 2)), top = Math.max(0, Math.min(240 - high, 84 - high / 2));
        Bitmap own = shot(0, 1, left, top, (float) Math.ceil(wide) + 1, (float) Math.ceil(high) + 1, true);
        int ow = own.getWidth(), oh = own.getHeight();
        int[] from = new int[ow * oh], to = new int[across * down];
        own.getPixels(from, 0, ow, 0, 0, ow, oh);
        boolean grid = "LCD grid".equals(filter), lines = "Scanlines".equals(filter);
        for (int y = 0; y < down; y++) {
            float v = (y + 0.5f) / scale;
            for (int x = 0; x < across; x++) {
                float u = (x + 0.5f) / scale;
                int color = from[Math.min(oh - 1, (int) v) * ow + Math.min(ow - 1, (int) u)];
                float lit = 1;
                if (grid) {
                    float w = 1 / scale, a = Math.abs(u % 1 - 0.5f * w), b = Math.abs(v % 1 - 0.5f * w);
                    float open = Math.min(Math.min(a, 1 - a) / w, 1) * Math.min(Math.min(b, 1 - b) / w, 1);
                    lit = (1 - 0.35f * (1 - open)) * (1 + 0.35f * 0.35f);
                } else if (lines) {
                    float wave = 0.5f - 0.5f * (float) Math.cos(2 * Math.PI * v), light = Math.max(color >> 16 & 255, Math.max(color >> 8 & 255, color & 255)) / 255f;
                    float dark = 1 - 0.4f * (1 - 0.5f * light);
                    lit = (dark + (1 - dark) * wave) * (1 + 0.4f * 0.35f);
                }
                int out = 0xFF000000;
                for (int part = 0; part < 24; part += 8) {
                    out |= Math.min(255, Math.round((color >> part & 255) * lit)) << part;
                }
                to[y * across + x] = out;
            }
        }
        return Bitmap.createBitmap(to, across, down, Bitmap.Config.ARGB_8888);
    }

    // ---- the other settings

    /** the main display with what's told over a game in its corners, the one the setting is about in blue. */
    private void overlay(RectF at) {
        RectF glass = fit(new RectF(at.left + 9, at.top + 9, at.right - 9, at.bottom - 9), m.mainW, m.mainH);
        shell(glass, 9);
        float[] top = places(m)[0];
        c.save();
        c.clipRect(glass);
        if (top != null) {
            float s = glass.width() / m.mainW;
            game(0, new RectF(glass.left + top[1] * s, glass.top + top[2] * s, glass.left + (top[1] + top[3]) * s, glass.top + (top[2] + top[4]) * s));
        }
        c.restore();
        told("fps", "60 fps  48\u00B0", glass.right - 6, glass.bottom - 24, false, m.fps);
        told("clock", "87%  20:44", glass.left + 6, glass.bottom - 24, true, m.clock);
        told("shaders", "Shaders 12", glass.left + 6, glass.top + 6, true, m.shaders);
        told("saving", "Saving", glass.right - 6, glass.top + 6, false, m.saving);
    }

    private void told(String which, String words, float x, float y, boolean fromLeft, boolean on) {
        boolean about = which.equals(m.mark);
        if (!on && !about) {
            return;
        }
        type(mono, 11, about ? on ? 0xFF020A14 : Theme.GLOW : 0xFFF3F5F8, 0);
        float wide = p.measureText(words) + 14;
        RectF box = new RectF(fromLeft ? x : x - wide, y, fromLeft ? x + wide : x, y + 19);
        fill(about && on ? Theme.GLOW : 0xCC0A0B0D);
        c.drawRoundRect(box, 5, 5, p);
        if (about && !on) {
            stroke(Theme.GLOW, 1.2f);
            c.drawRoundRect(box, 5, 5, p);
        }
        type(mono, 11, about ? on ? 0xFF020A14 : Theme.GLOW : 0xFFF3F5F8, 0);
        c.drawText(words, box.left + 7, y + 13.5f, p);
    }

    /** a boat, small, its middle at x and its water line at y. */
    private void boat(float x, float y, float u, int alpha, boolean made) {
        int hull = alpha << 24 | (made ? 0x4AA8FF : 0xD8473B), sail = alpha << 24 | (made ? 0x9AD0FF : 0xFAF4E6);
        shape(c, p, sail, x - 1 * u, y - 16 * u, x - 1 * u, y - 3 * u, x - 9 * u, y - 3 * u);
        shape(c, p, sail, x + 1 * u, y - 13 * u, x + 1 * u, y - 3 * u, x + 7 * u, y - 3 * u);
        shape(c, p, hull, x - 10 * u, y - 2 * u, x + 10 * u, y - 2 * u, x + 7 * u, y + 3 * u, x - 7 * u, y + 3 * u);
    }

    /** a boat going by, once for every picture shown of it; or how far it gets at the speed set. */
    private void frames(RectF at) {
        boolean fast = "fast".equals(m.kind);
        int rows = fast ? 2 : 1;
        for (int row = 0; row < rows; row++) {
            float high = (at.height() - (rows - 1) * 12) / rows;
            RectF sea = new RectF(at.left, at.top + row * (high + 12), at.right, at.top + row * (high + 12) + high);
            c.save();
            Path round = new Path();
            round.addRoundRect(sea, 10, 10, Path.Direction.CW);
            c.clipPath(round);
            gradient(0, sea.top, 0, sea.bottom, 0xFF17324A, 0xFF10202F);
            c.drawRect(sea, p);
            p.setShader(null);
            float line = sea.top + sea.height() * (fast ? 0.68f : 0.62f), u = Math.min(high / 34, at.width() / 150);
            fill(0xFF1D5578);
            c.drawRect(sea.left, line, sea.right, sea.bottom, p);
            float from = sea.left + 14 * u, to = sea.right - 14 * u;
            if (fast) {
                int times = row == 0 ? 1 : m.fast == 0 ? 5 : m.fast;
                float gone = from + (to - from) * times / 5f;
                for (int i = times * 4; i >= 0; i--) {
                    boat(from + (gone - from) * i / (times * 4), line, u, i == times * 4 ? 255 : 26 + 60 * i / (times * 4), false);
                }
                c.restore();
                type(wide, 18, row == 0 ? 0xFFAEB6C2 : Theme.GLOW, 0.04f);
                c.drawText(row == 0 ? "1x" : m.fast == 0 ? "As fast as it goes" : m.fast + "x", sea.left + 12, sea.top + 24, p);
            } else {
                // the pictures shown in a tenth of a second or so
                int shown = Math.max(2, Math.round((m.cap == 0 ? 120 : m.cap) / 6f)), own = m.between ? Math.max(2, Math.min(shown, 5)) : shown;
                int all = m.between ? (own - 1) * Math.max(2, Math.round((shown - 1f) / (own - 1))) : shown - 1;
                for (int i = 0; i <= all; i++) {
                    boolean made = m.between && i % (all / (own - 1)) != 0;
                    boat(from + (to - from) * i / all, line - (float) Math.sin(i * Math.PI / all) * 9 * u, u, i == all ? 255 : made ? 190 : 150, made);
                }
                c.restore();
                type(mono, 11, 0xFFAEB6C2, 0);
                boolean room = at.width() > 380;
                c.drawText(m.between ? room ? "red: the game's own pictures   blue: added between" : "blue: added between" : room ? "every picture shown in a sixth of a second" : "in a sixth of a second", sea.left + 12, sea.bottom - 10, p);
            }
            stroke(Accent.grey(0xFF59616D), 1);
            c.drawRoundRect(sea, 10, 10, p);
        }
    }

    /** a stick, and what it does. */
    private void stick(RectF at) {
        boolean flat = at.width() > at.height() * 1.25f;
        float r = flat ? Math.min(at.height() * 0.42f, at.width() * 0.2f) : Math.min(at.height() * 0.3f, at.width() * 0.3f);
        float x = flat ? at.left + at.width() * 0.25f : at.centerX(), y = flat ? at.centerY() : at.top + r + 6;
        boolean pad = "D-pad".equals(m.mark), off = "Off".equals(m.role);
        fill(Accent.grey(0xFF1B1E23));
        c.drawCircle(x, y, r, p);
        stroke(Accent.grey(0xFF59616D), 1.5f);
        c.drawCircle(x, y, r, p);
        if (pad) {
            fill(Accent.grey(0xFF3A404A));
            c.drawRoundRect(new RectF(x - r * 0.62f, y - r * 0.2f, x + r * 0.62f, y + r * 0.2f), 5, 5, p);
            c.drawRoundRect(new RectF(x - r * 0.2f, y - r * 0.62f, x + r * 0.2f, y + r * 0.62f), 5, 5, p);
            fill(off ? Accent.grey(0xFF59616D) : Theme.LIT);
            c.drawRoundRect(new RectF(x + r * 0.24f, y - r * 0.2f, x + r * 0.62f, y + r * 0.2f), 5, 5, p);
        } else {
            fill(Accent.grey(0xFF2C3037));
            c.drawCircle(x, y, r * 0.72f, p);
            fill(off ? Accent.grey(0xFF59616D) : Theme.LIT);
            c.drawCircle(x + (off ? 0 : r * 0.3f), y - (off ? 0 : r * 0.2f), r * 0.44f, p);
        }
        // what comes of it, on the screen it's for
        RectF view = flat ? fit(new RectF(at.left + at.width() * 0.5f, at.top, at.right, at.bottom), 320, 240) : fit(new RectF(at.left, y + r + 14, at.right, at.bottom), 320, 240);
        boolean pointer = m.role.startsWith("Touch");
        c.save();
        c.clipRect(view);
        if (pointer) {
            game(1, view);
        } else {
            fill(Accent.grey(0xFF12161C));
            c.drawRect(view, p);
        }
        c.restore();
        stroke(off ? Accent.grey(0xFF353B44) : Theme.LIT, 2);
        c.drawRoundRect(view, 6, 6, p);
        if (pointer) {
            pointer(view.left + view.width() * 0.55f, view.top + view.height() * 0.62f, view.height() / 130);
        } else {
            type(wide, Math.min(26, view.width() / 7), off ? Theme.QUIET : Theme.TEXT, 0.04f);
            center(m.role.toUpperCase(java.util.Locale.ROOT), view.centerX(), view.centerY() + 9);
        }
    }

    private void pointer(float x, float y, float u) {
        Path arrow = new Path();
        arrow.moveTo(x, y);
        arrow.lineTo(x, y + 26 * u);
        arrow.lineTo(x + 7 * u, y + 20 * u);
        arrow.lineTo(x + 18 * u, y + 19 * u);
        arrow.close();
        fill(0xFFFFFFFF);
        c.drawPath(arrow, p);
        stroke(0xFF0A0B0D, 1.6f * u);
        c.drawPath(arrow, p);
    }

    /** a stick's travel, the middle of it that doesn't count, and how far it's drifted here. */
    private void dead(RectF at) {
        float r = Math.min(at.width(), at.height()) * 0.47f, x = at.centerX(), y = at.centerY(), share = mid(was.percent, m.percent) / 100f;
        fill(Accent.grey(0xFF14202E));
        c.drawCircle(x, y, r, p);
        stroke(Theme.LIT, 2);
        c.drawCircle(x, y, r, p);
        stroke(Accent.grey(0xFF2C3037), 1);
        c.drawLine(x - r, y, x + r, y, p);
        c.drawLine(x, y - r, x, y + r, p);
        fill(Theme.SIGNAL & 0xFFFFFF | 0x55000000);
        c.drawCircle(x, y, r * share, p);
        stroke(Theme.SIGNAL, 1.6f);
        c.drawCircle(x, y, r * share, p);
        // a stick let go of, not quite in the middle
        boolean still = share > 0.075f;
        fill(still ? Theme.TEXT : Theme.LIT);
        c.drawCircle(x + r * 0.055f, y - r * 0.045f, Math.max(4, r * 0.035f), p);
        type(mono, 12, still ? Theme.QUIET : Theme.SIGNAL, 0);
        String said = still ? "stands still" : "drifts";
        if (at.width() - 2 * r > 330) {
            c.drawText(said, x + r + 18, y + 4, p);
        } else {
            center(said, x, y + r * 0.6f);
        }
    }

    /** the four buttons with the letters they have. */
    /** what the accent is on: the launcher's own parts, in it. */
    private void accent(RectF at) {
        float gap = 12, w = Math.min(at.width(), 460), left = at.centerX() - w / 2, right = left + w;
        float high = Math.min(74, (at.height() - 3 * gap) / 4.2f), y = at.top + Math.max(0, (at.height() - 4.2f * high - 3 * gap) / 2);
        // a button and the one beside it
        float split = left + (w - gap) * 0.42f;
        RectF quiet = new RectF(left, y, split, y + high), play = new RectF(split + gap, y, right, y + high);
        stroke(Theme.OUTLINE, 1);
        c.drawRoundRect(quiet, 8, 8, p);
        fill(Theme.LIT);
        c.drawRoundRect(play, 8, 8, p);
        float size = Math.min(Math.min(20, high * 0.5f), w / 13);
        type(wide, size, Theme.TEXT, 0.08f);
        center("OPTIONS", quiet.centerX(), quiet.centerY() + size * 0.36f);
        type(wide, size, Theme.ON_LIT, 0.08f);
        center("PLAY", play.centerX(), play.centerY() + size * 0.36f);
        // a choice
        y += high + gap;
        String[] three = {"4:3", "16:10", "16:9"};
        RectF cell = new RectF(left + w / 3, y, left + 2 * w / 3, y + high);
        fill(Theme.LIT);
        c.drawRect(cell, p);
        stroke(Theme.OUTLINE, 1);
        c.drawRoundRect(new RectF(left, y, right, y + high), 8, 8, p);
        for (int i = 0; i < 3; i++) {
            type(wide, size, i == 1 ? Theme.ON_LIT : Theme.QUIET, 0.05f);
            center(three[i], left + (i + 0.5f) * w / 3, y + high / 2 + size * 0.36f);
        }
        // a slider
        y += high + gap;
        float each = (w + 5) / 12;
        for (int i = 0; i < 12; i++) {
            fill(i == 7 ? Theme.LIT : i < 7 ? Theme.LIT_DIM : Theme.LINE);
            c.drawRoundRect(new RectF(left + i * each, y + high * (0.6f - 0.05f * i), left + (i + 1) * each - 5, y + high), 3, 3, p);
        }
        // the tabs
        y += high + gap;
        c.save();
        c.translate(left, y);
        tabs(c, p, wide, mono, new String[] {"Games", "Build", "Settings"}, 2, false, w, high * 1.2f, Math.min(1, w / 330), w < 260 ? 10 : 12);
        c.restore();
    }

    private void faceButtons(RectF at) {
        String[] names = m.role.startsWith("I") ? new String[] {"Y", "X", "B", "A"} : new String[] {"X", "Y", "A", "B"};
        float r = Math.min(at.width(), at.height()) * 0.17f, off = r * 1.62f;
        float[][] spots = {{0, -1}, {-1, 0}, {1, 0}, {0, 1}};
        for (int i = 0; i < 4; i++) {
            float x = at.centerX() + spots[i][0] * off, y = at.centerY() + spots[i][1] * off;
            boolean main = "A".equals(names[i]);
            fill(main ? Theme.LIT : Accent.grey(0xFF20242B));
            c.drawCircle(x, y, r, p);
            stroke(main ? Theme.LIT : Accent.grey(0xFF59616D), 1.5f);
            c.drawCircle(x, y, r, p);
            type(wide, r * 1.05f, main ? Theme.ON_LIT : Theme.TEXT, 0);
            center(names[i], x, y + r * 0.38f);
        }
    }

    /** the touch cursor over the bottom screen, and how far it goes in the same time. */
    private void cursor(RectF at) {
        RectF view = fit(at, 320, 240);
        c.save();
        Path round = new Path();
        round.addRoundRect(view, 10, 10, Path.Direction.CW);
        c.clipPath(round);
        game(1, view);
        c.restore();
        stroke(Accent.grey(0xFF59616D), 1);
        c.drawRoundRect(view, 10, 10, p);
        if ("Hidden".equals(m.role)) {
            return;
        }
        float reach = "Slow".equals(m.role) ? 0.2f : "Fast".equals(m.role) ? 0.66f : 0.42f, u = view.height() / 130, x = view.left + view.width() * 0.16f, y = view.top + view.height() * 0.66f;
        for (int i = 0; i < 5; i++) {
            fill((40 + i * 36) << 24 | 0x0047EF);
            c.drawCircle(x + view.width() * reach * i / 5, y - view.height() * reach * 0.5f * i / 5, 2.6f * u, p);
        }
        pointer(x + view.width() * reach, y - view.height() * reach * 0.5f, u);
    }

    /** what a picture goes through to the GPU, the driver lit. */
    private void driver(RectF at) {
        boolean flat = at.width() > 420;
        String[] over = {"Game", "Draws with", "Driver", "GPU"}, names = {"3DS game", m.trial && at.width() < 270 ? m.api + ", trial" : m.api, m.driver, m.gpu};
        float gap = flat ? 22 : 12, w = flat ? (at.width() - 3 * gap) / 4 : at.width(), h = flat ? Math.min(at.height(), 128) : (at.height() - 3 * gap) / 4;
        for (int i = 0; i < 4; i++) {
            RectF box = flat ? new RectF(at.left + i * (w + gap), at.centerY() - h / 2, at.left + i * (w + gap) + w, at.centerY() + h / 2)
                    : new RectF(at.left, at.top + i * (h + gap), at.right, at.top + i * (h + gap) + h);
            boolean lit = i == 2;
            if (i > 0) {
                stroke(Theme.LIT, 2.5f);
                if (flat) {
                    c.drawLine(box.left - gap, box.centerY(), box.left, box.centerY(), p);
                } else {
                    c.drawLine(box.centerX(), box.top - gap, box.centerX(), box.top, p);
                }
            }
            fill(lit ? Theme.LIT : Accent.grey(0xFF1B1E23));
            c.drawRoundRect(box, 10, 10, p);
            stroke(lit ? Theme.LIT : Accent.grey(0xFF59616D), 1);
            c.drawRoundRect(box, 10, 10, p);
            type(mono, 10, lit ? Accent.mix(Theme.ON_LIT, Theme.LIT, 0.3f) : Theme.QUIET, 0.08f);
            c.drawText(over[i].toUpperCase(java.util.Locale.ROOT), box.left + 12, flat ? box.top + 18 : box.centerY() + 4, p);
            if (flat) {
                lines(names[i], wide, 18, lit ? Theme.ON_LIT : Theme.TEXT, box.left + 12, box.top + 30, box.right - 8, 4, false);
            } else {
                type(wide, 17, lit ? Theme.ON_LIT : Theme.TEXT, 0.02f);
                float from = box.left + 86;
                if (p.measureText(names[i]) <= box.right - 8 - from) {
                    c.drawText(names[i], from, box.centerY() + 6, p);
                } else {
                    lines(names[i], wide, 13, lit ? Theme.ON_LIT : Theme.TEXT, from, box.centerY() - 17, box.right - 6, 2, false);
                }
            }
        }
        if (m.trial && at.width() >= 270) {
            type(mono, 11, Theme.SIGNAL, 0.12f);
            String said = "EXPERIMENTAL";
            float x = flat ? at.left + 2 * (w + gap) : at.right - p.measureText(said) - 26, y = flat ? at.centerY() + h / 2 + 10 : at.top + h + gap + (h - 18) / 2, tall = flat ? 20 : 18;
            float long_ = p.measureText(said) + 16;
            fill(Theme.PANEL);
            c.drawRoundRect(new RectF(x, y, x + long_, y + tall), 5, 5, p);
            stroke(Theme.SIGNAL, 1);
            c.drawRoundRect(new RectF(x, y, x + long_, y + tall), 5, 5, p);
            type(mono, 11, Theme.SIGNAL, 0.12f);
            c.drawText(said, x + 8, y + tall - 5.5f, p);
        }
    }

    private void keyboard(RectF at) {
        String[] rows = {"1234567890", "QWERTYUIOP", "ASDFGHJKL", "ZXCVBNM"};
        String lit = "ASZXQW12MN";
        float key = Math.min(at.width() / 10.6f, (at.height() - 14) / 4.6f), gap = key * 0.1f;
        float x0 = at.centerX() - 5 * key, y = at.centerY() - 2 * key;
        for (int r = 0; r < 4; r++) {
            for (int i = 0; i < rows[r].length(); i++) {
                String letter = rows[r].substring(i, i + 1);
                float x = x0 + (i + (r == 2 ? 0.35f : r == 3 ? 0.8f : 0)) * key;
                RectF cap = new RectF(x + gap / 2, y + gap / 2, x + key - gap / 2, y + key - gap / 2);
                boolean on = lit.contains(letter);
                fill(on ? Theme.LIT : Accent.grey(0xFF20242B));
                c.drawRoundRect(cap, key * 0.16f, key * 0.16f, p);
                type(mono, key * 0.36f, on ? Theme.ON_LIT : Accent.grey(0xFF7C8593), 0);
                center(letter, cap.centerX(), cap.centerY() + key * 0.13f);
            }
            y += key;
        }
    }

    /** a frame's way from the game to the display, through one API or the other. */
    private void api(RectF at) {
        boolean down = at.width() < 340;
        String[] ends = {"Game", "GPU"};
        float bw = down ? Math.min(92, at.width() * 0.4f) : 104, bh = down ? 40 : 74;
        RectF game = down ? new RectF(at.centerX() - bw / 2, at.top, at.centerX() + bw / 2, at.top + bh) : new RectF(at.left, at.centerY() - bh / 2, at.left + bw, at.centerY() + bh / 2);
        RectF gpu = down ? new RectF(at.centerX() - bw / 2, at.bottom - bh, at.centerX() + bw / 2, at.bottom) : new RectF(at.right - bw, at.centerY() - bh / 2, at.right, at.centerY() + bh / 2);
        String[] names = {"OpenGL ES", "Vulkan"};
        for (int pass = 0; pass < 2; pass++) {
            for (int i = 0; i < 2; i++) {
                boolean on = (i == 1) == m.vulkan;
                if (on != (pass == 1)) {
                    continue;
                }
                float mw = down ? at.width() * 0.46f : at.width() * 0.3f, mh = down ? 44 : 60;
                float mx = down ? (i == 0 ? at.left + mw / 2 : at.right - mw / 2) : at.centerX(), my = down ? at.centerY() : at.centerY() + (i == 0 ? -1 : 1) * Math.min(at.height() * 0.27f, 80);
                Path way = new Path();
                if (down) {
                    way.moveTo(game.centerX(), game.bottom);
                    way.cubicTo(game.centerX(), (game.bottom + my) / 2, mx, (game.bottom + my) / 2 - 10, mx, my - mh / 2);
                    way.moveTo(mx, my + mh / 2);
                    way.cubicTo(mx, (gpu.top + my) / 2 + 10, gpu.centerX(), (gpu.top + my) / 2, gpu.centerX(), gpu.top);
                } else {
                    way.moveTo(game.right, at.centerY());
                    way.cubicTo(game.right + 40, at.centerY(), mx - mw / 2 - 40, my, mx - mw / 2, my);
                    way.moveTo(mx + mw / 2, my);
                    way.cubicTo(mx + mw / 2 + 40, my, gpu.left - 40, at.centerY(), gpu.left, at.centerY());
                }
                stroke(on ? Theme.LIT : Accent.grey(0xFF3A404A), on ? 3 : 1.5f);
                c.drawPath(way, p);
                RectF box = new RectF(mx - mw / 2, my - mh / 2, mx + mw / 2, my + mh / 2);
                fill(on ? Theme.LIT : Accent.grey(0xFF171A1F));
                c.drawRoundRect(box, 10, 10, p);
                if (!on) {
                    stroke(Accent.grey(0xFF454C57), 1);
                    c.drawRoundRect(box, 10, 10, p);
                }
                type(wide, down ? 16 : 20, on ? Theme.ON_LIT : Theme.QUIET, 0.05f);
                center(names[i].toUpperCase(java.util.Locale.ROOT), mx, my + 7);
            }
        }
        for (int i = 0; i < 2; i++) {
            RectF box = i == 0 ? game : gpu;
            if (i == 1 && !down) {
                stroke(Accent.grey(0xFF7C8593), 3);
                for (int leg = 0; leg < 5; leg++) {
                    float x = box.left + (leg + 0.5f) * box.width() / 5;
                    c.drawLine(x, box.top - 8, x, box.bottom + 8, p);
                }
            }
            fill(Accent.grey(0xFF23272E));
            c.drawRoundRect(box, 10, 10, p);
            stroke(Accent.grey(0xFF7C8593), 1.2f);
            c.drawRoundRect(box, 10, 10, p);
            type(wide, 18, Theme.TEXT, 0.06f);
            center(ends[i].toUpperCase(java.util.Locale.ROOT), box.centerX(), box.centerY() + 6);
        }
    }

    /** each storage as a card, full as far as it is, the one new games go on lit. */
    private void storage(RectF at) {
        int count = Math.max(1, m.disks.size());
        boolean flat = at.width() > 340;
        float gap = 18, each = flat ? Math.min(210, (at.width() - gap * (count - 1)) / count) : at.width();
        float high = flat ? Math.min(at.height(), 220) : Math.min(100, (at.height() - 10 * (count - 1)) / count);
        float x = flat ? at.centerX() - (each * count + gap * (count - 1)) / 2 : at.left, y = at.centerY() - (flat ? high / 2 : (high * count + 10 * (count - 1)) / 2);
        for (int i = 0; i < m.disks.size(); i++) {
            RectF box = new RectF(x, y, x + each, y + high);
            boolean on = i == m.disk;
            // an SD card's cut corner, a plain card for what's built in
            float cut = i == 0 ? 0 : Math.min(26, high * 0.24f);
            Path card = new Path();
            card.moveTo(box.left + 10, box.top);
            card.lineTo(box.right - Math.max(10, cut), box.top);
            card.lineTo(box.right, box.top + Math.max(10, cut));
            card.lineTo(box.right, box.bottom - 10);
            card.quadTo(box.right, box.bottom, box.right - 10, box.bottom);
            card.lineTo(box.left + 10, box.bottom);
            card.quadTo(box.left, box.bottom, box.left, box.bottom - 10);
            card.lineTo(box.left, box.top + 10);
            card.quadTo(box.left, box.top, box.left + 10, box.top);
            card.close();
            long[] room = m.room.get(i);
            float full = room[1] <= 0 ? 0 : Math.min(1, (float) room[0] / room[1]);
            fill(Accent.grey(0xFF171A1F));
            c.drawPath(card, p);
            c.save();
            c.clipPath(card);
            fill(on ? Theme.LIT & 0xFFFFFF | 0x55000000 : Theme.QUIET & 0xFFFFFF | 0x33000000);
            c.drawRect(box.left, box.bottom - box.height() * full, box.right, box.bottom, p);
            c.restore();
            stroke(on ? Theme.LIT : Accent.grey(0xFF59616D), on ? 2.5f : 1);
            c.drawPath(card, p);
            type(wide, 17, Theme.TEXT, 0.03f);
            c.drawText(cut(m.disks.get(i), each - 28 - cut), box.left + 14, box.top + 27, p);
            type(wide, high > 130 ? 34 : 22, on ? Theme.LIT : Theme.TEXT, 0.01f);
            if (high > 130) {
                c.drawText(gb(room[1] - room[0]), box.left + 14, box.bottom - 30, p);
            } else {
                String free = gb(room[1] - room[0]);
                c.drawText(free, box.right - 14 - p.measureText(free), box.bottom - 13, p);
            }
            type(mono, 12, Theme.QUIET, 0);
            if (each > 230 || high > 130) {
                c.drawText("free of " + gb(room[1]), box.left + 14, box.bottom - 13, p);
            } else {
                c.drawText("free", box.left + 14, box.bottom - 13, p);
            }
            if (flat) {
                x += each + gap;
            } else {
                y += high + 10;
            }
        }
    }

    /** a folder with the games it holds looking out of it. */
    private void folder(RectF at) {
        float w = Math.min(at.width() * 0.8f, at.height() * 1.3f), h = w * 0.66f;
        if (h > at.height() * 0.86f) {
            h = at.height() * 0.86f;
            w = h / 0.66f;
        }
        float x = at.centerX() - w / 2, y = at.bottom - h - 2;
        fill(Theme.LIT_DIM);
        c.drawRoundRect(new RectF(x, y + h * 0.05f, x + w * 0.42f, y + h * 0.4f), 9, 9, p);
        c.drawRoundRect(new RectF(x, y + h * 0.15f, x + w, y + h), 9, 9, p);
        int shown = Math.min(4, m.icons.size());
        float side = Math.min(icon(w * 0.21f), w * 0.24f);
        for (int i = 0; i < shown; i++) {
            float ix = at.centerX() + (i - (shown - 1) / 2f) * side * 1.12f - side / 2, iy = y + h * 0.36f - side * (i % 2 == 0 ? 0.92f : 0.72f);
            cover(m.icons.get(i), m.names.get(i), ix, iy, side, 255);
        }
        fill(m.found > 0 || !"source".equals(m.kind) ? Theme.LIT : Accent.mix(Theme.LIT, Theme.BG, 0.33f));
        c.drawRoundRect(new RectF(x, y + h * 0.36f, x + w, y + h), 9, 9, p);
        if ("source".equals(m.kind)) {
            type(wide, h * 0.27f, Theme.ON_LIT, 0.01f);
            center(m.found > 0 ? String.valueOf(m.found) : "?", at.centerX(), y + h * 0.7f);
            type(wide, Math.max(13, h * 0.1f), Theme.ON_LIT, 0.08f);
            center(m.found == 0 ? "PICK A FOLDER" : m.found == 1 ? "GAME FOUND" : "GAMES FOUND", at.centerX(), y + h * 0.86f);
        } else {
            type(mono, Math.max(12, h * 0.1f), Theme.ON_LIT, 0);
            center("PocketNative/", at.centerX(), y + h * 0.72f);
        }
    }

    private void logs(RectF at) {
        float h = at.height(), w = Math.min(at.width(), h * 1.25f), x = at.centerX() - w / 2;
        fill(Theme.BG);
        c.drawRoundRect(new RectF(x, at.top, x + w, at.bottom), 10, 10, p);
        stroke(Accent.grey(0xFF59616D), 1);
        c.drawRoundRect(new RectF(x, at.top, x + w, at.bottom), 10, 10, p);
        float[] lengths = {0.7f, 0.45f, 0.82f, 0.3f, 0.64f, 0.5f, 0.76f, 0.38f, 0.58f, 0.7f};
        float step = Math.max(12, h / 11);
        for (int i = 0; i < lengths.length && at.top + 18 + i * step < at.bottom - 14; i++) {
            fill(i == 3 ? Theme.SIGNAL : i % 3 == 0 ? Theme.LIT : Accent.grey(0xFF4A515C));
            c.drawRoundRect(new RectF(x + 16, at.top + 16 + i * step, x + 16 + (w - 32) * lengths[i], at.top + 21 + i * step), 2.5f, 2.5f, p);
        }
    }

    /** the logo's mark and the version. */
    private void mark(RectF at) {
        float side = Math.min(at.height() * 0.62f, at.width() * 0.5f);
        if (m.icon != null) {
            p.setAlpha(255);
            p.setShader(null);
            p.setFilterBitmap(true);
            c.drawBitmap(m.icon, null, new RectF(at.centerX() - side / 2, at.top + 4, at.centerX() + side / 2, at.top + 4 + side), p);
        }
        type(wide, Math.min(40, at.height() * 0.17f), Theme.TEXT, 0.02f);
        center(m.line, at.centerX(), at.top + side + at.height() * 0.23f);
    }

    // ---- games

    /** the largest whole multiple of a 48 pixel icon in so many dp, in dp. */
    private float icon(float space) {
        return Math.max(1, (float) Math.floor(space * m.density / 48 + 0.02f)) * 48 / m.density;
    }

    /** an icon, sharp, its corners a little round; the name's letters where there's none. */
    private void cover(Bitmap art, String name, float x, float y, float side, int alpha) {
        x = Math.round(x * m.density) / m.density;
        y = Math.round(y * m.density) / m.density;
        RectF box = new RectF(x, y, x + side, y + side);
        float round = Math.max(3, side * 0.07f);
        c.save();
        Path edge = new Path();
        edge.addRoundRect(box, round, round, Path.Direction.CW);
        c.clipPath(edge);
        if (art != null) {
            p.setShader(null);
            p.setAlpha(alpha);
            // sharp in whole pixels, smooth when made smaller than it is
            float times = side * m.density / 48;
            p.setFilterBitmap(times < 1 || Math.abs(times - Math.round(times)) > 0.03f);
            c.drawBitmap(art, null, box, p);
            p.setAlpha(255);
        } else {
            fill(alpha << 24 | 0x2A303A);
            c.drawRect(box, p);
            type(wide, side * 0.36f, alpha << 24 | 0xC4CCD8, 0.02f);
            center(letters(name), box.centerX(), box.centerY() + side * 0.13f);
        }
        c.restore();
    }

    static String letters(String name) {
        StringBuilder out = new StringBuilder();
        for (String word : name.split("[^\\p{L}\\p{N}]+")) {
            if (!word.isEmpty() && out.length() < 2) {
                out.append(Character.toUpperCase(word.charAt(0)));
            }
        }
        return out.length() == 0 ? "?" : out.toString();
    }

    /** the chosen game big in the middle, the ones beside it on the grid beside it, a floor under them. */
    private void shelf(RectF at) {
        float side = icon(Math.min(at.height() * 0.94f, at.width() * 0.62f));
        float slide = "games".equals(m.kind) && was != m && was.at >= 0 ? (m.at - was.at) * (1 - mix) : 0;
        slide = Math.max(-1, Math.min(1, slide));
        float x = at.centerX() - side / 2, y = at.top + (at.height() - side) / 2;
        boolean near = "games".equals(m.kind) && at.width() > side * 1.5f;
        c.save();
        c.clipRect(0, 0, at.right + (at.width() > 250 || at.height() > 220 ? 40 : 4), at.bottom + 20);
        if (near) {
            for (int far = 3; far >= 1; far--) {
                for (int way = -1; way <= 1; way += 2) {
                    int index = m.at + way * far;
                    if (m.at < 0 || index < 0 || index >= m.icons.size()) {
                        continue;
                    }
                    float small = icon(side * (far == 1 ? 0.62f : 0.42f)), off = far == 1 ? side * 0.5f + 26 + small / 2 : side * 0.5f + 26 + icon(side * 0.62f) + 20 + small / 2 + (far - 2) * (small + 16);
                    float cx = at.centerX() + way * off + slide * side * 0.6f;
                    cover(m.icons.get(index), m.names.get(index), cx - small / 2, y + side - small, small, far == 1 ? 150 : far == 2 ? 80 : 40);
                }
            }
        }
        // its shadow, then itself
        fill(0x40000000);
        c.drawRoundRect(new RectF(x + 5 + slide * side * 0.6f, y + 8, x + side + 5 + slide * side * 0.6f, y + side + 8), side * 0.08f, side * 0.08f, p);
        cover(m.icon, m.title, x + slide * side * 0.6f, y, side, 255);
        c.restore();
    }

    // ---- building

    /** the games found, a wall of them, the ticked ones lit. */
    private void shelfOfFound(RectF at) {
        int count = m.icons.size();
        if (count == 0) {
            m.kind = "source";
            folder(at);
            m.kind = "shelf";
            return;
        }
        float bar = m.room.isEmpty() ? 0 : 44;
        RectF wall = new RectF(at.left, at.top, at.right, at.bottom - bar);
        // the biggest covers that all fit, in whole pixels
        float side = 48 / m.density * 0.5f, gap = 10;
        int across = 1;
        for (int halves = 12; halves >= 2; halves--) {
            float s = 24 * halves / m.density;
            int columns = (int) ((wall.width() + gap) / (s + gap));
            if (columns > 0 && ((count + columns - 1) / columns) * (s + gap) - gap <= wall.height()) {
                side = s;
                across = Math.min(columns, count);
                break;
            }
            if (halves == 2) {
                side = s;
                across = Math.max(1, columns);
            }
        }
        // rows as even as they come
        int rows = (count + across - 1) / across;
        across = (count + rows - 1) / rows;
        int fits = Math.max(1, (int) ((wall.height() + gap) / (side + gap)));
        rows = Math.min(rows, fits);
        float y = wall.centerY() - (rows * (side + gap) - gap) / 2;
        for (int r = 0; r < rows; r++) {
            int here = Math.min(across, count - r * across);
            float x = wall.centerX() - (here * (side + gap) - gap) / 2;
            for (int i = 0; i < here; i++) {
                int index = r * across + i;
                boolean lit = m.marks.get(index) == 1;
                cover(m.icons.get(index), m.names.get(index), x, y, side, lit || m.ticked == 0 ? 255 : 95);
                if (lit) {
                    stroke(Theme.LIT, 2.5f);
                    c.drawRoundRect(new RectF(x - 2, y - 2, x + side + 2, y + side + 2), side * 0.1f, side * 0.1f, p);
                    badge(2, x + side - 3, y + 3, Math.max(8, side * 0.13f));
                }
                x += side + gap;
            }
            y += side + gap;
        }
        if (bar > 0) {
            space(at.left, at.bottom - 34, at.right);
        }
    }

    /** the storage games are built on: what's used, what the ticked ones need, what's left. */
    private void space(float left, float top, float right) {
        long[] room = m.room.get(Math.min(m.disk, m.room.size() - 1));
        float all = Math.max(1, room[1]), used = room[0] / all, need = m.needs / all;
        boolean over = room[0] + m.needs > room[1];
        RectF track = new RectF(left, top, right, top + 12);
        c.save();
        Path round = new Path();
        round.addRoundRect(track, 6, 6, Path.Direction.CW);
        c.clipPath(round);
        fill(Accent.grey(0xFF2C3037));
        c.drawRect(track, p);
        fill(Accent.grey(0xFF6C7583));
        c.drawRect(left, top, left + (right - left) * used, top + 12, p);
        fill(over ? Theme.SIGNAL : Theme.LIT);
        c.drawRect(left + (right - left) * used, top, Math.min(right, left + (right - left) * (used + need)), top + 12, p);
        c.restore();
        type(mono, 12, m.needs == 0 ? Theme.QUIET : over ? Theme.SIGNAL : Theme.LIT, 0);
        String need2 = m.needs == 0 ? "" : over ? "needs " + gb(m.needs) + ", too little free" : "needs " + gb(m.needs) + " while building";
        c.drawText(need2, left, top + 30, p);
        String free = gb(room[1] - room[0]) + " free" + (m.disks.isEmpty() ? "" : ", " + m.disks.get(Math.min(m.disk, m.disks.size() - 1)));
        type(mono, 12, Theme.QUIET, 0);
        float w = p.measureText(free);
        if (measure(need2, mono, 12, 0) + w + 14 < right - left) {
            type(mono, 12, Theme.QUIET, 0);
            c.drawText(free, need2.isEmpty() ? left : right - w, top + 30, p);
        }
    }

    /** one game to build: its cover, going through the steps, and the room it needs. */
    private void rom(RectF at) {
        boolean flat = at.width() > 380;
        float bar = m.room.isEmpty() ? 0 : 46;
        float side = icon(Math.min((at.height() - bar - 6) * (flat ? 1 : 0.7f), at.width() * (flat ? 0.42f : 0.7f)));
        float x = flat ? at.left : at.centerX() - side / 2, y = flat ? at.top + (at.height() - bar - side) / 2 : at.top;
        cover(m.icon, m.title, x, y, side, 255);
        if (m.on) {
            stroke(Theme.LIT, 3);
            c.drawRoundRect(new RectF(x - 3, y - 3, x + side + 3, y + side + 3), side * 0.08f, side * 0.08f, p);
            badge(2, x + side - 6, y + 6, Math.max(11, side * 0.07f));
        }
        if (flat) {
            // the way it goes from here
            float sx = x + side + 34, each = (at.height() - bar) / STEPS.length;
            for (int i = 0; i < STEPS.length; i++) {
                float sy = at.top + (i + 0.5f) * each;
                if (i < STEPS.length - 1) {
                    stroke(Accent.grey(0xFF454C57), 2);
                    c.drawLine(sx + 14, sy + 16, sx + 14, sy + each - 16, p);
                }
                step(i, sx + 14, sy, 14, m.on ? Theme.LIT : Accent.grey(0xFF7C8593));
                type(wide, 18, m.on ? Theme.TEXT : Theme.QUIET, 0.05f);
                c.drawText(STEPS[i].toUpperCase(java.util.Locale.ROOT), sx + 42, sy + 6, p);
            }
        }
        if (bar > 0) {
            space(at.left, at.bottom - 34, at.right);
        }
    }

    /** a step's own little drawing, in a circle. */
    private void step(int step, float x, float y, float r, int color) {
        stroke(color, Math.max(1.5f, r * 0.12f));
        c.drawCircle(x, y, r, p);
        float u = r * 0.45f;
        if (step == 0) {
            c.drawLine(x, y - u, x, y + u, p);
            c.drawLine(x - u * 0.8f, y + u * 0.2f, x, y + u, p);
            c.drawLine(x + u * 0.8f, y + u * 0.2f, x, y + u, p);
        } else if (step == 1) {
            c.drawLine(x - u * 0.4f, y - u, x - u * 1.2f, y, p);
            c.drawLine(x - u * 1.2f, y, x - u * 0.4f, y + u, p);
            c.drawLine(x + u * 0.4f, y - u, x + u * 1.2f, y, p);
            c.drawLine(x + u * 1.2f, y, x + u * 0.4f, y + u, p);
        } else if (step == 2) {
            Path cube = new Path();
            cube.moveTo(x, y - u * 1.1f);
            cube.lineTo(x + u, y - u * 0.5f);
            cube.lineTo(x + u, y + u * 0.6f);
            cube.lineTo(x, y + u * 1.2f);
            cube.lineTo(x - u, y + u * 0.6f);
            cube.lineTo(x - u, y - u * 0.5f);
            cube.close();
            cube.moveTo(x - u, y - u * 0.5f);
            cube.lineTo(x, y + u * 0.1f);
            cube.lineTo(x + u, y - u * 0.5f);
            cube.moveTo(x, y + u * 0.1f);
            cube.lineTo(x, y + u * 1.2f);
            c.drawPath(cube, p);
        } else {
            c.drawLine(x - u, y, x - u * 0.2f, y + u * 0.8f, p);
            c.drawLine(x - u * 0.2f, y + u * 0.8f, x + u, y - u * 0.7f, p);
        }
    }

    /** a tick or a cross on a dot. */
    private void badge(int mark, float x, float y, float r) {
        fill(mark == 3 ? Theme.ALERT : mark == 2 && !"shelf".equals(m.kind) && !"rom".equals(m.kind) ? Theme.OK : Theme.LIT);
        c.drawCircle(x, y, r, p);
        stroke(Theme.ON_LIT, Math.max(1.6f, r * 0.22f));
        float u = r * 0.45f;
        if (mark == 3) {
            c.drawLine(x - u, y - u, x + u, y + u, p);
            c.drawLine(x + u, y - u, x - u, y + u, p);
        } else {
            c.drawLine(x - u, y, x - u * 0.2f, y + u * 0.8f, p);
            c.drawLine(x - u * 0.2f, y + u * 0.8f, x + u, y - u * 0.7f, p);
        }
    }

    private void key(RectF at) {
        int color = m.on ? Theme.OK : Accent.grey(0xFF7C8593);
        float u = Math.min(at.height() / 7, at.width() / 13), x = at.centerX() - 5 * u, y = at.centerY();
        stroke(color, u * 0.8f);
        c.drawCircle(x + 2 * u, y, 1.7f * u, p);
        c.drawLine(x + 3.8f * u, y, x + 10.6f * u, y, p);
        c.drawLine(x + 10.2f * u, y, x + 10.2f * u, y + 1.9f * u, p);
        c.drawLine(x + 8.2f * u, y, x + 8.2f * u, y + 1.5f * u, p);
    }

    /** a minute of play as the time each frame takes: stutters as shaders build, or none after a longer start. */
    private void precache(RectF at) {
        boolean flat = at.width() > 340;
        for (int i = 0; i < 2; i++) {
            boolean on = i == 1, chosen = on == m.on;
            float each = (at.height() - 14) / 2, top = at.top + i * (each + 14), bottom = top + each;
            RectF box = new RectF(at.left, top, at.right, bottom);
            fill(chosen ? Accent.grey(0xFF14202E) : Accent.grey(0xFF14161A));
            c.drawRoundRect(box, 10, 10, p);
            stroke(chosen ? Theme.LIT : Accent.grey(0xFF353B44), chosen ? 2 : 1);
            c.drawRoundRect(box, 10, 10, p);
            type(wide, 16, chosen ? Theme.LIT : Theme.QUIET, 0.06f);
            c.drawText(on ? "ON" : "OFF", box.left + 14, box.top + 24, p);
            float left = box.left + (flat ? 62 : 14), right = box.right - 14, base = bottom - (flat ? 26 : 12), high = base - top - (flat ? 14 : 34);
            float start = left + (right - left) * (on ? 0.3f : 0.1f);
            fill(chosen ? Theme.LIT_DIM : Accent.grey(0xFF2C3037));
            c.drawRoundRect(new RectF(left, base - high * 0.55f, start - 4, base), 4, 4, p);
            int bars = flat ? 44 : 22;
            float width = (right - start) / bars;
            for (int b = 0; b < bars; b++) {
                boolean stutter = !on && (b == 3 || b == 4 || b == 11 || b == 19 || b == 20 || b == 31 || b == 38) && b < bars;
                float tall = stutter ? 0.7f + 0.3f * ((b * 7) % 5) / 5 : 0.2f + 0.05f * ((b * 13) % 4) / 4;
                fill(stutter ? chosen ? Theme.SIGNAL : 0xFF8A4A2E : chosen ? Theme.OK : 0xFF46604F);
                c.drawRect(start + b * width, base - high * tall, start + (b + 0.72f) * width, base, p);
            }
            if (flat) {
                type(mono, 11, Theme.QUIET, 0);
                c.drawText("first start", left, base + 16, p);
                c.drawText(on ? "smooth play" : "stutters while playing", Math.max(start, left + 96), base + 16, p);
            }
        }
    }

    /** the build going on: the game, how far, the four steps, and the ones waiting; or how it all came out. */
    private void building(RectF at) {
        boolean done = "built".equals(m.kind), flat = at.width() > 460, low = at.height() < 240;
        int count = m.icons.size();
        float queue = count > 1 && !low ? done ? 84 : 66 : 0, steps = done ? 0 : flat ? 52 : 46;
        float free = at.height() - queue - steps;
        boolean beside = flat || low;
        float side = icon(beside ? Math.min(free * 0.8f, at.width() * 0.32f) : Math.min(free - 128, at.width() * 0.6f));
        float x = at.left, y = at.top + (beside ? Math.max(0, (free - side) / 2 - 4) : 0);
        cover(m.icon, m.title, x, y, side, 255);
        float tx = beside ? x + side + (low ? 14 : 28) : x, ty = beside ? Math.max(at.top, y + side / 2 - (low ? 50 : 72)) : y + side + 12;
        type(mono, 11, done ? m.failed.isEmpty() ? Theme.OK : Theme.SIGNAL : Theme.LIT, 0.12f);
        c.drawText(cut(m.queue.toUpperCase(java.util.Locale.ROOT), at.right - tx), tx, ty + 11, p);
        // the title on as many lines as leave room for what's under it
        float under = at.bottom - queue - steps - ty - 18 - (done ? 44 : flat ? 58 : 40);
        ty = lines(m.title, wide, flat ? 26 : 19, Theme.TEXT, tx, ty + 18, at.right, Math.max(1, Math.min(3, (int) (under / (flat ? 28.1f : 20.6f)))), false);
        if (!done) {
            // the figure: a percentage where the step has one, else how long it has all gone on
            String big = m.permille >= 0 ? m.permille / 10 + "%" : clock(m.seconds);
            float size = flat ? 58 : 34;
            type(wide, size, Theme.TEXT, 0);
            c.drawText(big, tx, ty + size * 0.86f, p);
            float after = tx + p.measureText(big) + 12;
            type(mono, 12, Theme.QUIET, 0);
            c.drawText(cut(m.text, at.right - after), after, ty + size * 0.86f - 17, p);
            c.drawText(cut(m.permille >= 0 ? clock(m.seconds) + " so far" : "so far", at.right - after), after, ty + size * 0.86f - 1, p);
        } else {
            lines(m.failed.isEmpty() ? m.text : m.failed, reading, 14, m.failed.isEmpty() ? Theme.QUIET : Theme.ALERT, tx, ty + 2, at.right, beside ? low ? 3 : 4 : 3, false);
            row(at, 72);
            return;
        }
        // the steps, each a length of the bar
        float by = at.bottom - queue - (flat ? 48 : 42), gap = 5;
        float[] share = {0.2f, 0.4f, 0.24f, 0.16f};
        float bx = at.left, whole = at.width() - gap * 3;
        for (int i = 0; i < 4; i++) {
            float w = whole * (flat ? share[i] : 0.25f);
            boolean past = done || i < m.step, now = !done && i == m.step;
            RectF part = new RectF(bx, by, bx + w, by + 12);
            Path round = new Path();
            round.addRoundRect(part, 4, 4, Path.Direction.CW);
            c.save();
            c.clipPath(round);
            fill(past ? Theme.OK : Accent.grey(0xFF2C3037));
            c.drawRect(part, p);
            if (now && m.permille >= 0) {
                fill(Theme.LIT);
                c.drawRect(bx, by, bx + w * m.permille / 1000, by + 12, p);
            } else if (now) {
                // no figure from this step: stripes on the move, not a made-up length
                fill(Theme.LIT_DIM);
                c.drawRect(part, p);
                fill(Theme.LIT);
                for (float s = bx - 24 + m.phase * 24; s < bx + w + 12; s += 24) {
                    Path stripe = new Path();
                    stripe.moveTo(s, by + 12);
                    stripe.lineTo(s + 12, by + 12);
                    stripe.lineTo(s + 19, by);
                    stripe.lineTo(s + 7, by);
                    stripe.close();
                    c.drawPath(stripe, p);
                }
            }
            c.restore();
            int ink = past ? Theme.OK : now ? Theme.LIT : Accent.grey(0xFF7C8593);
            if (flat) {
                step(i, bx + 11, by + 32, 10, ink);
                type(wide, 15, now ? Theme.TEXT : ink, 0.05f);
                c.drawText(STEPS[i].toUpperCase(java.util.Locale.ROOT), bx + 28, by + 37, p);
            } else {
                step(i, bx + w / 2, by + 29, 10, ink);
            }
            bx += w + gap;
        }
        if (queue > 0) {
            row(at, 48);
        }
    }

    /** the games of this build along the foot, each with how it stands. */
    private void row(RectF at, float space) {
        int count = m.icons.size();
        if (count < 2 || at.height() < 240) {
            return;
        }
        float s = Math.min(space, Math.max(32, icon(space))), x = at.left + 2, y = at.bottom - s - 2;
        for (int i = 0; i < count && x + s <= at.right; i++) {
            int mark = m.marks.get(i);
            cover(m.icons.get(i), m.names.get(i), x, y, s, mark == 1 ? 110 : 255);
            if (mark == 4) {
                stroke(Theme.LIT, 2.5f);
                c.drawRoundRect(new RectF(x - 2, y - 2, x + s + 2, y + s + 2), 6, 6, p);
            } else if (mark == 2 || mark == 3) {
                badge(mark, x + s - 4, y + 4, 8);
            }
            x += s + 12;
        }
    }

    // ---- the tabs

    /** the room L and R have at the tab bar's ends, in dp. */
    static final float TAB_END = 42;
    /**
     * the tabs: a scale ruled along the bar, its strokes rising where the open
     * one is, like a needle going by. at is where between them it's got to.
     */
    static void tabs(Canvas c, Paint p, Typeface face, Typeface keys, String[] names, float at, boolean focused, float w, float h, float u, float type) {
        p.setAntiAlias(true);
        p.setShader(null);
        p.setStyle(Paint.Style.FILL);
        p.setColor(Theme.BG);
        c.drawRect(0, 0, w, h, p);
        float end = TAB_END * u, each = (w - 2 * end) / names.length, open = end + (at + 0.5f) * each, step = 7 * u;
        int strokes = (int) Math.floor((w - 2 * end) / step);
        float first = w / 2 - strokes / 2 * step;
        for (int i = 0; i <= strokes; i++) {
            float x = first + i * step, far = Math.abs(x - open) / (each * 0.5f), rise = far >= 1 ? 0 : (float) (0.5 + 0.5 * Math.cos(Math.PI * far));
            p.setColor(blend(Accent.grey(0xFF343A44), Theme.LIT, rise));
            c.drawRect(x - 0.6f * u, 0, x + 0.6f * u, (3.5f + 6.5f * rise) * u, p);
        }
        p.setColor(Theme.TEXT);
        c.drawRect(open - u, 0, open + u, 13 * u, p);
        p.setTypeface(face);
        p.setTextSize(type);
        p.setLetterSpacing(0.1f);
        float word = 0;
        for (int i = 0; i < names.length; i++) {
            float near = Math.max(0, 1 - Math.abs(at - i));
            String said = names[i].toUpperCase(java.util.Locale.ROOT);
            float wide = p.measureText(said) - 0.1f * type;
            word += wide * near;
            p.setColor(blend(Accent.grey(0xFF8A94A3), Theme.TEXT, near));
            c.drawText(said, end + (i + 0.5f) * each - wide / 2, h - 8.5f * u, p);
        }
        if (focused) {
            p.setStyle(Paint.Style.STROKE);
            p.setColor(Theme.FOCUS);
            p.setStrokeWidth(2 * u);
            c.drawRoundRect(new RectF(open - word / 2 - 11 * u, 14.5f * u, open + word / 2 + 11 * u, h - 1.5f * u), 5 * u, 5 * u, p);
        }
        // L and R
        p.setLetterSpacing(0);
        p.setTypeface(keys);
        for (int i = 0; i < 2; i++) {
            float x = i == 0 ? 11 * u : w - 29 * u, y = h / 2 - 8.5f * u;
            p.setStyle(Paint.Style.STROKE);
            p.setStrokeWidth(1.4f * u);
            p.setColor(Accent.grey(0xFF8A94A3));
            c.drawRoundRect(new RectF(x, y, x + 18 * u, y + 17 * u), 5 * u, 5 * u, p);
            p.setStyle(Paint.Style.FILL);
            p.setTextSize(10.5f * u);
            String key = i == 0 ? "L" : "R";
            c.drawText(key, x + 9 * u - p.measureText(key) / 2, y + 12.3f * u, p);
        }
    }

    private static int blend(int from, int to, float along) {
        int out = 0;
        for (int part = 0; part < 32; part += 8) {
            int a = from >>> part & 0xFF, b = to >>> part & 0xFF;
            out |= Math.round(a + (b - a) * along) << part;
        }
        return out;
    }

    // ---- pictograms, for the controls

    /** a small drawing of what a control is about, in a square; "4:3" and the like as that shape. */
    static void pictogram(Canvas c, Paint p, String kind, float x, float y, float size, int color) {
        p.setAntiAlias(true);
        p.setShader(null);
        p.setColor(color);
        p.setStyle(Paint.Style.STROKE);
        p.setStrokeCap(Paint.Cap.ROUND);
        p.setStrokeJoin(Paint.Join.ROUND);
        float u = size / 24;
        p.setStrokeWidth(1.7f * u);
        c.save();
        c.translate(x, y);
        switch (kind) {
            case "display":
                c.drawRoundRect(new RectF(2 * u, 2 * u, 22 * u, 12 * u), 2 * u, 2 * u, p);
                c.drawRoundRect(new RectF(5 * u, 14.5f * u, 19 * u, 22 * u), 2 * u, 2 * u, p);
                break;
            case "device":
                c.drawRoundRect(new RectF(1.5f * u, 6 * u, 22.5f * u, 18 * u), 5 * u, 5 * u, p);
                c.drawLine(7 * u, 9.6f * u, 7 * u, 14.4f * u, p);
                c.drawLine(4.6f * u, 12 * u, 9.4f * u, 12 * u, p);
                p.setStyle(Paint.Style.FILL);
                c.drawCircle(15.6f * u, 13.6f * u, 1.5f * u, p);
                c.drawCircle(18.6f * u, 10.6f * u, 1.5f * u, p);
                break;
            case "storage": {
                Path card = new Path();
                card.moveTo(5 * u, 2 * u);
                card.lineTo(14 * u, 2 * u);
                card.lineTo(19 * u, 7 * u);
                card.lineTo(19 * u, 22 * u);
                card.lineTo(5 * u, 22 * u);
                card.close();
                c.drawPath(card, p);
                for (int i = 0; i < 3; i++) {
                    c.drawLine((8.4f + i * 2.8f) * u, 5.4f * u, (8.4f + i * 2.8f) * u, 8.6f * u, p);
                }
                break;
            }
            case "about":
                c.drawCircle(12 * u, 12 * u, 10 * u, p);
                c.drawLine(12 * u, 11 * u, 12 * u, 17 * u, p);
                p.setStyle(Paint.Style.FILL);
                c.drawCircle(12 * u, 7.2f * u, 1.3f * u, p);
                break;
            case "games":
                for (int i = 0; i < 4; i++) {
                    float left = (i % 2 == 0 ? 2.5f : 13.5f) * u, top = (i < 2 ? 2.5f : 13.5f) * u;
                    c.drawRoundRect(new RectF(left, top, left + 8 * u, top + 8 * u), 2 * u, 2 * u, p);
                }
                break;
            case "build": {
                Path head = new Path();
                head.moveTo(8.5f * u, 6.5f * u);
                head.lineTo(12.5f * u, 2.5f * u);
                head.lineTo(21.5f * u, 11.5f * u);
                head.lineTo(17.5f * u, 15.5f * u);
                head.close();
                c.drawPath(head, p);
                p.setStrokeWidth(3.4f * u);
                c.drawLine(11.6f * u, 12.4f * u, 3.6f * u, 20.4f * u, p);
                break;
            }
            case "settings":
                for (int i = 0; i < 3; i++) {
                    float line = (5 + i * 7) * u, knob = (i == 1 ? 8 : 16) * u;
                    c.drawLine(2 * u, line, knob - 2.6f * u, line, p);
                    c.drawLine(knob + 2.6f * u, line, 22 * u, line, p);
                    c.drawCircle(knob, line, 2.6f * u, p);
                }
                break;
            case "palette":
                c.drawCircle(12 * u, 12 * u, 10 * u, p);
                c.drawCircle(12 * u, 12 * u, 3.4f * u, p);
                for (int i = 0; i < 6; i++) {
                    double turn = Math.PI * i / 3;
                    float sin = (float) Math.sin(turn), cos = (float) Math.cos(turn);
                    c.drawLine((12 + 3.4f * sin) * u, (12 + 3.4f * cos) * u, (12 + 10 * sin) * u, (12 + 10 * cos) * u, p);
                }
                break;
            case "speed":
                c.drawArc(new RectF(2 * u, 4 * u, 22 * u, 24 * u), 180, 180, false, p);
                c.drawLine(12 * u, 14 * u, 17 * u, 8.5f * u, p);
                c.drawLine(2 * u, 19 * u, 22 * u, 19 * u, p);
                break;
            case "overlay":
                c.drawRoundRect(new RectF(2 * u, 4 * u, 22 * u, 20 * u), 2 * u, 2 * u, p);
                c.drawLine(5.5f * u, 16.5f * u, 9.5f * u, 16.5f * u, p);
                c.drawLine(15 * u, 16.5f * u, 18.5f * u, 16.5f * u, p);
                c.drawLine(15 * u, 7.5f * u, 18.5f * u, 7.5f * u, p);
                break;
            case "chip":
                c.drawRoundRect(new RectF(5 * u, 5 * u, 19 * u, 19 * u), 2 * u, 2 * u, p);
                c.drawRect(9.5f * u, 9.5f * u, 14.5f * u, 14.5f * u, p);
                for (int i = 0; i < 3; i++) {
                    float leg = (8 + i * 4) * u;
                    c.drawLine(leg, 2 * u, leg, 5 * u, p);
                    c.drawLine(leg, 19 * u, leg, 22 * u, p);
                    c.drawLine(2 * u, leg, 5 * u, leg, p);
                    c.drawLine(19 * u, leg, 22 * u, leg, p);
                }
                break;
            case "folder": {
                Path folder = new Path();
                folder.moveTo(2 * u, 20 * u);
                folder.lineTo(2 * u, 4.5f * u);
                folder.lineTo(9 * u, 4.5f * u);
                folder.lineTo(11.4f * u, 7.4f * u);
                folder.lineTo(22 * u, 7.4f * u);
                folder.lineTo(22 * u, 20 * u);
                folder.close();
                c.drawPath(folder, p);
                break;
            }
            case "key":
                c.drawCircle(6.5f * u, 12 * u, 4.2f * u, p);
                c.drawLine(10.7f * u, 12 * u, 22 * u, 12 * u, p);
                c.drawLine(21 * u, 12 * u, 21 * u, 16 * u, p);
                c.drawLine(16.8f * u, 12 * u, 16.8f * u, 15 * u, p);
                break;
            case "auto":
                c.drawArc(new RectF(4 * u, 4 * u, 20 * u, 20 * u), 200, 220, false, p);
                c.drawArc(new RectF(4 * u, 4 * u, 20 * u, 20 * u), 80, 60, false, p);
                break;
            case "two":
                c.drawRoundRect(new RectF(4 * u, 1.5f * u, 20 * u, 11 * u), 2 * u, 2 * u, p);
                c.drawRoundRect(new RectF(4 * u, 13 * u, 20 * u, 22.5f * u), 2 * u, 2 * u, p);
                break;
            case "one":
                c.drawRoundRect(new RectF(1.5f * u, 3 * u, 22.5f * u, 21 * u), 2 * u, 2 * u, p);
                p.setStyle(Paint.Style.FILL);
                c.drawRect(6 * u, 6 * u, 18 * u, 12.4f * u, p);
                c.drawRect(8.6f * u, 13.6f * u, 15.4f * u, 18 * u, p);
                break;
            case "stretch":
                c.drawRoundRect(new RectF(1.5f * u, 5 * u, 22.5f * u, 19 * u), 2 * u, 2 * u, p);
                c.drawLine(5.5f * u, 12 * u, 18.5f * u, 12 * u, p);
                c.drawLine(8 * u, 9.5f * u, 5.5f * u, 12 * u, p);
                c.drawLine(8 * u, 14.5f * u, 5.5f * u, 12 * u, p);
                c.drawLine(16 * u, 9.5f * u, 18.5f * u, 12 * u, p);
                c.drawLine(16 * u, 14.5f * u, 18.5f * u, 12 * u, p);
                break;
            case "integer":
                c.drawRoundRect(new RectF(2 * u, 5 * u, 22 * u, 19 * u), u, u, p);
                p.setStrokeWidth(u);
                c.drawLine(8.6f * u, 5 * u, 8.6f * u, 19 * u, p);
                c.drawLine(15.3f * u, 5 * u, 15.3f * u, 19 * u, p);
                c.drawLine(2 * u, 12 * u, 22 * u, 12 * u, p);
                break;
            default: {
                // a shape, width to height
                String[] sides = kind.split(":");
                float across = Float.parseFloat(sides[0]), down = Float.parseFloat(sides[1]), fit = Math.min(21 / across, 17 / down) * u;
                c.drawRoundRect(new RectF(12 * u - across * fit / 2, 12 * u - down * fit / 2, 12 * u + across * fit / 2, 12 * u + down * fit / 2), 2 * u, 2 * u, p);
            }
        }
        c.restore();
    }

    // ---- small things

    static String clock(long seconds) {
        return seconds >= 3600 ? String.format(java.util.Locale.ROOT, "%d:%02d:%02d", seconds / 3600, seconds / 60 % 60, seconds % 60)
                : String.format(java.util.Locale.ROOT, "%d:%02d", seconds / 60, seconds % 60);
    }

    static String gb(long bytes) {
        double gb = Math.max(0, bytes) / 1e9;
        return gb >= 100 ? Math.round(gb) + " GB" : String.format(java.util.Locale.ROOT, "%.1f GB", gb);
    }

    private float mid(float from, float to) {
        return from + (to - from) * mix;
    }

    private static RectF fit(RectF at, float w, float h) {
        float s = Math.min(at.width() / w, at.height() / h);
        return new RectF(at.centerX() - w * s / 2, at.centerY() - h * s / 2, at.centerX() + w * s / 2, at.centerY() + h * s / 2);
    }

    private void fill(int color) {
        p.setShader(null);
        p.setStyle(Paint.Style.FILL);
        p.setColor(color);
    }

    private void stroke(int color, float width) {
        p.setShader(null);
        p.setStyle(Paint.Style.STROKE);
        p.setStrokeCap(Paint.Cap.ROUND);
        p.setStrokeJoin(Paint.Join.ROUND);
        p.setColor(color);
        p.setStrokeWidth(width);
    }

    private void gradient(float x0, float y0, float x1, float y1, int from, int to) {
        p.setStyle(Paint.Style.FILL);
        p.setColor(0xFFFFFFFF);
        p.setShader(new LinearGradient(x0, y0, x1, y1, from, to, Shader.TileMode.CLAMP));
    }

    private void type(Typeface face, float size, int color, float spacing) {
        fill(color);
        p.setTypeface(face);
        p.setTextSize(size);
        p.setLetterSpacing(spacing);
    }

    private float measure(String words, Typeface face, float size, float spacing) {
        type(face, size, Theme.TEXT, spacing);
        return p.measureText(words);
    }

    private void center(String words, float x, float y) {
        c.drawText(words, x - p.measureText(words) / 2, y, p);
    }

    /** as much of the words as fits, in the type set. */
    private String cut(String words, float width) {
        if (p.measureText(words) <= width) {
            return words;
        }
        int end = words.length();
        while (end > 1 && p.measureText(words.substring(0, end).trim() + "\u2026") > width) {
            end--;
        }
        return words.substring(0, end).trim() + "\u2026";
    }

    /** words over some lines, cut on the last; where the next thing goes. */
    private float lines(String words, Typeface face, float size, int color, float left, float top, float right, int most, boolean middle) {
        boolean caps = face == wide;
        type(face, size, color, caps ? 0.03f : 0);
        String rest = caps ? words.toUpperCase(java.util.Locale.ROOT) : words;
        float y = top, step = caps ? size * 1.08f : size * 1.36f;
        for (int line = 0; line < most && !rest.isEmpty(); line++) {
            int end = rest.length();
            while (end > 0 && p.measureText(rest.substring(0, end)) > right - left) {
                int space = rest.lastIndexOf(' ', end - 1);
                end = space <= 0 ? 0 : space;
            }
            String here = line == most - 1 || end == 0 ? cut(rest, right - left) : rest.substring(0, end);
            rest = line == most - 1 || end == 0 ? "" : rest.substring(end).trim();
            c.drawText(here, middle ? (left + right - p.measureText(here)) / 2 : left, y + size * (caps ? 0.86f : 1), p);
            y += step;
        }
        return y + (caps ? 4 : 2);
    }
}
