package io.github.pocketnative;

import java.io.ByteArrayOutputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.ByteBuffer;
import java.nio.charset.CharacterCodingException;
import java.nio.charset.CodingErrorAction;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.ArrayList;
import java.util.List;
import java.util.Map;

/**
 * a game's cheats as the engine keeps them: Citra's and Azahar's file a
 * title, cheats/<title id>.txt in its storage's folder, "*citra_enabled" on
 * the ones that are on. the cheats.txt before, in its saves, and the
 * switches its settings kept go into it as the engine takes them in when
 * the game starts.
 */
final class Cheats {
    static final class Cheat {
        String name;
        boolean enabled;
        final List<String> notes = new ArrayList<>();
        final List<String> codes = new ArrayList<>();

        Cheat(String name) {
            this.name = name;
        }

        /** the same cheat but for being on or off. */
        boolean same(Cheat other) {
            return name.equals(other.name) && notes.equals(other.notes) && codes.equals(other.codes);
        }
    }

    /** cheats typed or pasted, off, and the lines that aren't codes, which are left out. */
    static final class Typed {
        final List<Cheat> list;
        final List<String> notCodes;

        Typed(List<Cheat> list, List<String> notCodes) {
            this.list = list;
            this.notCodes = notCodes;
        }
    }

    private static final String ENABLED = "*citra_enabled";

    final File file;
    final List<Cheat> list = new ArrayList<>();
    /** the file's bytes were not UTF-8, each kept as a character. */
    private boolean latin1;
    /** the file needs writing. */
    boolean changed;
    /** the cheats.txt taken in, which goes once the file has each of its cheats. */
    private File before;
    private List<Cheat> taken;

    private Cheats(File file) {
        this.file = file;
    }

    /** a game's cheats as its next start takes them, its cheats.txt and the switches in. */
    static Cheats read(File game, Map<String, Boolean> switched) throws IOException {
        File root = Folders.root(game);
        String id = game.getName();
        Cheats cheats = new Cheats(Folders.cheats(root, id));
        if (cheats.file.exists()) {
            cheats.load();
        }
        cheats.before = new File(Folders.saves(root, id), "cheats.txt");
        try {
            List<Cheat> list = parse(Files.readAllBytes(cheats.before.toPath()));
            if (!list.isEmpty()) {
                if (!cheats.file.exists()) {
                    cheats.list.addAll(list);
                    cheats.changed = true;
                } else {
                    cheats.changed |= merge(cheats.list, list) > 0;
                }
                cheats.taken = list;
            }
        } catch (IOException error) {
            // none, as the engine finds it
        }
        for (Cheat cheat : cheats.list) {
            Boolean on = switched.get(cheat.name);
            if (on != null) {
                cheats.changed |= cheat.enabled != on;
                cheat.enabled = on;
            }
        }
        return cheats;
    }

    /** the file's cheats read in. */
    private void load() throws IOException {
        byte[] bytes;
        try {
            bytes = Files.readAllBytes(file.toPath());
        } catch (IOException error) {
            throw new IOException("Could not read " + file.getName());
        }
        latin1 = utf8(bytes) == null;
        list.addAll(parse(bytes));
    }

    /** the cheats of one file whose names another lacks added to it, as Import cheats adds them, written whole: how many. */
    static int mergeFile(File from, File into) throws IOException {
        Cheats cheats = new Cheats(into);
        cheats.load();
        int added = merge(cheats.list, parse(Files.readAllBytes(from.toPath())));
        cheats.changed = added > 0;
        cheats.save();
        return added;
    }

    /** the file written whole or not at all where it changed, and the cheats.txt it has each of gone. */
    void save() throws IOException {
        if (changed) {
            File dir = file.getParentFile();
            String name = file.getName();
            File part = new File(dir, name.substring(0, name.lastIndexOf('.')) + ".new");
            try {
                if (!dir.isDirectory() && !dir.mkdirs()) {
                    throw new IOException();
                }
                try (FileOutputStream out = new FileOutputStream(part)) {
                    out.write(bytes(file(list), latin1));
                    out.getFD().sync();
                }
                if (!part.renameTo(file)) {
                    throw new IOException();
                }
            } catch (IOException error) {
                part.delete();
                throw new IOException("Save failed");
            }
            changed = false;
        }
        if (taken != null && file.exists() && taken.stream().allMatch(cheat -> list.stream().anyMatch(have -> have.same(cheat)))) {
            before.delete();
        }
    }

    /** a file's cheats, each byte a character where it isn't UTF-8. */
    static List<Cheat> parse(byte[] bytes) {
        String text = utf8(bytes);
        return parse(text != null ? text : new String(bytes, StandardCharsets.ISO_8859_1));
    }

    /**
     * the cheats in a file, read as the engine reads them: "[name]", then
     * "*citra_enabled" for one that is on, "*" and a note, and a code a line.
     * a cheat with no lines is left out.
     */
    static List<Cheat> parse(String text) {
        List<Cheat> found = new ArrayList<>();
        Cheat cheat = new Cheat("");
        for (String line : lines(text)) {
            if (line.length() >= 2 && line.startsWith("[")) {
                String name = line.substring(1);
                if (!cheat.codes.isEmpty()) {
                    found.add(cheat);
                }
                cheat = new Cheat(trim(name.endsWith("]") ? name.substring(0, name.length() - 1) : name));
            } else if (line.equals(ENABLED)) {
                cheat.enabled = true;
            } else if (line.startsWith("*")) {
                cheat.notes.add(line.substring(1));
            } else if (!line.isEmpty()) {
                cheat.codes.add(line);
            }
        }
        if (!cheat.codes.isEmpty()) {
            found.add(cheat);
        }
        return found;
    }

    /** a text's lines, trimmed, any byte order mark before them and nulls gone. */
    private static List<String> lines(String text) {
        int at = 0;
        while (text.startsWith("\uFEFF", at)) {
            at++;
        }
        List<String> lines = new ArrayList<>();
        for (String line : text.substring(at).split("\n")) {
            lines.add(trim(line.replace("\0", "")));
        }
        return lines;
    }

    /** the file of the cheats, as Azahar writes one. */
    static String file(List<Cheat> cheats) {
        StringBuilder text = new StringBuilder();
        for (Cheat cheat : cheats) {
            text.append('[').append(cheat.name).append("]\n");
            if (cheat.enabled) {
                text.append(ENABLED).append('\n');
            }
            for (String note : cheat.notes) {
                text.append('*').append(note).append('\n');
            }
            for (String code : cheat.codes) {
                text.append(code).append('\n');
            }
            text.append('\n');
        }
        return text.toString();
    }

    /** adds the cheats whose names the list doesn't have, and gives how many. */
    static int merge(List<Cheat> into, List<Cheat> from) {
        int before = into.size();
        for (Cheat cheat : from) {
            if (into.stream().noneMatch(have -> have.name.equals(cheat.name))) {
                into.add(cheat);
            }
        }
        return into.size() - before;
    }

    /**
     * cheats typed or pasted: a cheat file's text, or codes alone, which get
     * the name given, else Cheat N. each comes off, and a line that isn't a
     * name, a note or a code is given back rather than kept.
     */
    Typed typed(String text, String name) {
        StringBuilder kept = new StringBuilder();
        List<String> notCodes = new ArrayList<>();
        for (String line : lines(text)) {
            if (line.isEmpty() || line.startsWith("*") || line.length() >= 2 && line.startsWith("[")) {
                kept.append(line);
            } else if (code(line) != null) {
                kept.append(code(line));
            } else {
                notCodes.add(line);
                continue;
            }
            kept.append('\n');
        }
        Typed typed = new Typed(parse(kept.toString()), notCodes);
        String given = trim(name);
        for (Cheat cheat : typed.list) {
            cheat.enabled = false;
            if (cheat.name.isEmpty()) {
                cheat.name = given.isEmpty() ? freeName(typed) : given;
                given = "";
            }
        }
        return typed;
    }

    /** a line typed as a code, two words of eight hex digits, upper case a space apart; null where it isn't one. */
    private static String code(String line) {
        List<String> words = new ArrayList<>();
        int at = 0;
        while (at < line.length()) {
            int end = at;
            while (end < line.length() && !whitespace(line.charAt(end))) {
                end++;
            }
            if (end > at) {
                words.add(line.substring(at, end));
            }
            at = end + 1;
        }
        return words.size() == 2 && words.get(0).matches("[0-9A-Fa-f]{8}") && words.get(1).matches("[0-9A-Fa-f]{8}")
                ? words.get(0).toUpperCase(java.util.Locale.ROOT) + " " + words.get(1).toUpperCase(java.util.Locale.ROOT) : null;
    }

    /** Cheat 1, or the first number no cheat here or typed has. */
    private String freeName(Typed typed) {
        for (int number = 1;; number++) {
            String name = "Cheat " + number;
            if (list.stream().noneMatch(cheat -> cheat.name.equals(name)) && typed.list.stream().noneMatch(cheat -> cheat.name.equals(name))) {
                return name;
            }
        }
    }

    /** whether a cheat typed goes in: not when one here, or one typed before it, has its name. */
    boolean goesIn(Typed typed, int index) {
        Cheat cheat = typed.list.get(index);
        return list.stream().noneMatch(have -> have.name.equals(cheat.name))
                && typed.list.subList(0, index).stream().noneMatch(have -> have.name.equals(cheat.name));
    }

    /** what adding them does, "2 cheats, 7 lines, 1 invalid line". */
    String summary(Typed typed) {
        int going = 0, lines = 0;
        for (int index = 0; index < typed.list.size(); index++) {
            if (goesIn(typed, index)) {
                going++;
                lines += typed.list.get(index).codes.size();
            }
        }
        List<String> said = new ArrayList<>();
        if (going == 0) {
            said.add("No new cheats");
        } else {
            said.add(count(going, "cheat", "cheats"));
            said.add(count(lines, "line", "lines"));
        }
        if (typed.list.size() > going) {
            said.add(count(typed.list.size() - going, "duplicate", "duplicates"));
        }
        if (!typed.notCodes.isEmpty()) {
            said.add(count(typed.notCodes.size(), "invalid line", "invalid lines"));
        }
        return String.join(", ", said);
    }

    /** the cheats typed added after the others, off: how many went in. */
    int add(Typed typed) {
        int added = merge(list, typed.list);
        changed |= added > 0;
        return added;
    }

    private static String count(int count, String one, String more) {
        return count + " " + (count == 1 ? one : more);
    }

    /** bytes as UTF-8, null where they aren't. */
    private static String utf8(byte[] bytes) {
        try {
            return StandardCharsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT)
                    .onUnmappableCharacter(CodingErrorAction.REPORT).decode(ByteBuffer.wrap(bytes)).toString();
        } catch (CharacterCodingException error) {
            return null;
        }
    }

    /** text as a file's bytes: where its bytes weren't UTF-8, a character a byte as they were. */
    private static byte[] bytes(String text, boolean latin1) {
        if (!latin1) {
            return text.getBytes(StandardCharsets.UTF_8);
        }
        ByteArrayOutputStream bytes = new ByteArrayOutputStream(text.length());
        text.codePoints().forEach(c -> {
            if (c <= 0xFF) {
                bytes.write(c);
            } else {
                byte[] utf8 = new String(Character.toChars(c)).getBytes(StandardCharsets.UTF_8);
                bytes.write(utf8, 0, utf8.length);
            }
        });
        return bytes.toByteArray();
    }

    /** text with what Rust takes for whitespace gone from its ends, as the engine trims a line. */
    private static String trim(String text) {
        int start = 0, end = text.length();
        while (start < end && whitespace(text.charAt(start))) {
            start++;
        }
        while (end > start && whitespace(text.charAt(end - 1))) {
            end--;
        }
        return text.substring(start, end);
    }

    private static boolean whitespace(char c) {
        return c >= 0x9 && c <= 0xD || c == ' ' || c == 0x85 || c == 0xA0 || c == 0x1680 || c >= 0x2000 && c <= 0x200A
                || c == 0x2028 || c == 0x2029 || c == 0x202F || c == 0x205F || c == 0x3000;
    }
}
