package io.github.pocketnative;

/**
 * The accent colour's sums: a place on the wheel to a colour that reads on
 * the launcher's near-black, both as text and under dark text. Hues too dark
 * for that, the blues and violets, are lightened until they do, on the wheel
 * itself too, so what's picked is what's got.
 */
final class Accent {
    private Accent() {
    }

    /** the launcher's own blue's place. */
    static final float HUE = 209, STRENGTH = 0.71f;
    /** paler than this and it would be taken for text. */
    static final float PALEST = 0.15f;
    /** how much lighter than the background, as WCAG counts it, for small text. */
    private static final double LEAST = 5;
    /** the light launcher: its colours darkened to read, where the dark one's are lightened. */
    static boolean light;

    private static final double[] LINEAR = new double[256];

    static {
        for (int i = 0; i < 256; i++) {
            double part = i / 255.0;
            LINEAR[i] = part <= 0.04045 ? part / 12.92 : Math.pow((part + 0.055) / 1.055, 2.4);
        }
    }

    static double light(int color) {
        return 0.2126 * LINEAR[color >> 16 & 0xFF] + 0.7152 * LINEAR[color >> 8 & 0xFF] + 0.0722 * LINEAR[color & 0xFF];
    }

    static double contrast(int one, int other) {
        double a = light(one) + 0.05, b = light(other) + 0.05;
        return a > b ? a / b : b / a;
    }

    /** a hue in degrees and how strong it is, 0 to 1. */
    static int of(float hue, float strength) {
        return readable(pure(hue, strength), light);
    }

    /** the colour, lighter or darker until it reads on that launcher's ground. */
    static int readable(int color, boolean light) {
        int out = color, ground = light ? 0xFFE8EAED : 0xFF0A0B0D, far = light ? 0xFF000000 : 0xFFFFFFFF;
        for (int step = 1; step <= 64 && contrast(out, ground) < LEAST; step++) {
            out = mix(color, far, step / 64f);
        }
        return out;
    }

    /** a grey of the dark launcher's as the light one has it: how far from the ground it is kept, the way turned. */
    static int grey(int color) {
        if (!light) {
            return color;
        }
        float[] from = {0x08, 0x12, 0x1C, 0x30, 0x61, 0x95, 0xB6, 0xF5}, to = {0xE0, 0xF2, 0xE2, 0xCC, 0x93, 0x5C, 0x48, 0x16};
        float value = ((color >> 16 & 0xFF) + (color >> 8 & 0xFF) + (color & 0xFF)) / 3f, out = value <= from[0] ? to[0] : to[to.length - 1];
        for (int i = 1; i < from.length; i++) {
            if (value > from[i - 1] && value <= from[i]) {
                out = to[i - 1] + (to[i] - to[i - 1]) * (value - from[i - 1]) / (from[i] - from[i - 1]);
            }
        }
        int g = Math.round(out);
        return color & 0xFF000000 | Math.max(0, g - 3) << 16 | g << 8 | Math.min(255, g + 5);
    }

    private static int pure(float hue, float strength) {
        int color = 0xFF;
        for (int part = 5; part >= 1; part -= 2) {
            // red, green and blue are the wheel's thirds
            float k = (part + hue / 60) % 6;
            color = color << 8 | Math.round(255 * (1 - strength * Math.max(0, Math.min(1, Math.min(k, 4 - k)))));
        }
        return color;
    }

    /** some of the way from a colour to another, solid. */
    static int mix(int from, int to, float along) {
        int out = 0xFF;
        for (int part = 16; part >= 0; part -= 8) {
            int a = from >> part & 0xFF, b = to >> part & 0xFF;
            out = out << 8 | Math.round(a + (b - a) * along);
        }
        return out;
    }
}
