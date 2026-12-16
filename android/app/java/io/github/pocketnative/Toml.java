package io.github.pocketnative;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.ByteBuffer;
import java.nio.charset.CharacterCodingException;
import java.nio.charset.CodingErrorAction;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.List;

/**
 * a settings file as the engine's toml reads it, kept line for line: a value
 * found and changed by its table and key, every other line left as it was.
 * one with anything this can't be sure of, a value over more than a line, a
 * dotted key, a key or a table twice, isn't read at all, and stays as the
 * engine left it.
 */
final class Toml {
    /** a table: its name, null for the top, and its keys in their order. */
    static final class Table {
        final String name;
        final boolean array;
        final int header;
        final List<Entry> entries = new ArrayList<>();

        Table(String name, boolean array, int header) {
            this.name = name;
            this.array = array;
            this.header = header;
        }

        Entry entry(String key) {
            for (Entry entry : entries) {
                if (entry.key.equals(key)) {
                    return entry;
                }
            }
            return null;
        }
    }

    /** a key and its value as written, where in its line the value is, a string's text, or each of an array's. */
    static final class Entry {
        String key;
        String raw;
        String text;
        List<Entry> items;
        int line;
        int from;
        int to;
    }

    private final List<String> lines = new ArrayList<>();
    private final List<Table> tables = new ArrayList<>();
    /** arrays of tables too, as a profile's [[option]]. */
    private final boolean arrays;

    private Toml(boolean arrays) {
        this.arrays = arrays;
    }

    /** a file's settings, none when it isn't there, null when it can't be read for sure. */
    static Toml read(File file, boolean arrays) {
        if (!file.exists()) {
            return parse("", arrays);
        }
        try (FileInputStream in = new FileInputStream(file)) {
            byte[] bytes = new byte[(int) file.length()];
            int at = 0;
            while (at < bytes.length) {
                int read = in.read(bytes, at, bytes.length - at);
                if (read < 0) {
                    break;
                }
                at += read;
            }
            String text = StandardCharsets.UTF_8.newDecoder().onMalformedInput(CodingErrorAction.REPORT)
                    .onUnmappableCharacter(CodingErrorAction.REPORT).decode(ByteBuffer.wrap(bytes, 0, at)).toString();
            return parse(text, arrays);
        } catch (CharacterCodingException error) {
            return null;
        } catch (IOException error) {
            return null;
        }
    }

    static Toml parse(String text, boolean arrays) {
        Toml toml = new Toml(arrays);
        if (text.startsWith("\uFEFF")) {
            return null;
        }
        String[] split = text.split("\n", -1);
        for (int i = 0; i < split.length; i++) {
            // the empty one after the last newline
            if (i < split.length - 1 || !split[i].isEmpty()) {
                toml.lines.add(split[i]);
            }
        }
        return toml.index() ? toml : null;
    }

    /** the tables and keys found again from the lines, false when one isn't sure. */
    private boolean index() {
        tables.clear();
        Table table = new Table(null, false, -1);
        tables.add(table);
        try {
            for (int i = 0; i < lines.size(); i++) {
                String line = lines.get(i);
                if (line.endsWith("\r")) {
                    line = line.substring(0, line.length() - 1);
                }
                Reader reader = new Reader(line);
                reader.space();
                if (reader.done() || reader.peek() == '#') {
                    continue;
                }
                if (reader.peek() == '[') {
                    boolean array = reader.line.startsWith("[[", reader.at);
                    reader.at += array ? 2 : 1;
                    reader.space();
                    String name = reader.key();
                    reader.space();
                    reader.expect(array ? "]]" : "]");
                    reader.end();
                    if (array && !arrays || !array && named(name) != null || table(null).entry(name) != null) {
                        return false;
                    }
                    for (Table other : tables) {
                        if (name.equals(other.name) && other.array != array) {
                            return false;
                        }
                    }
                    table = new Table(name, array, i);
                    tables.add(table);
                    continue;
                }
                Entry entry = new Entry();
                entry.key = reader.key();
                reader.space();
                reader.expect("=");
                reader.space();
                entry.from = reader.at;
                reader.value(entry);
                entry.to = reader.at;
                entry.raw = line.substring(entry.from, entry.to);
                reader.end();
                entry.line = i;
                if (table.entry(entry.key) != null || table.name == null && named(entry.key) != null) {
                    return false;
                }
                table.entries.add(entry);
            }
        } catch (IllegalArgumentException unsure) {
            return false;
        }
        return true;
    }

    /** the one table by that name, null for the top, or null when there's none. */
    Table table(String name) {
        return name == null ? tables.get(0) : named(name);
    }

    private Table named(String name) {
        for (Table table : tables) {
            if (name.equals(table.name) && !table.array) {
                return table;
            }
        }
        return null;
    }

    /** each of an array of tables, as a profile's options. */
    List<Table> all(String name) {
        List<Table> found = new ArrayList<>();
        for (Table table : tables) {
            if (name.equals(table.name) && table.array) {
                found.add(table);
            }
        }
        return found;
    }

    Entry get(String table, String key) {
        Table found = table(table);
        return found == null ? null : found.entry(key);
    }

    /** a key's value in a table, the table made at the end when it isn't there. */
    void set(String table, String key, String raw) {
        Table found = table(table);
        if (found == null) {
            addTable(table);
            found = table(table);
        }
        Entry entry = found.entry(key);
        if (entry != null) {
            // the key, its indent, a comment after and the line's end kept as they were
            String line = lines.get(entry.line);
            lines.set(entry.line, line.substring(0, entry.from) + raw + line.substring(entry.to));
        } else {
            int at = found.entries.isEmpty() ? found.header + 1 : found.entries.get(found.entries.size() - 1).line + 1;
            lines.add(at, key(key) + " = " + raw + end());
        }
        reindex();
    }

    void remove(String table, String key) {
        Entry entry = get(table, key);
        if (entry != null) {
            lines.remove(entry.line);
            reindex();
        }
    }

    /** an empty table at the end. */
    void addTable(String table) {
        if (table(table) != null) {
            return;
        }
        if (!lines.isEmpty() && !lines.get(lines.size() - 1).trim().isEmpty()) {
            lines.add(end());
        }
        lines.add("[" + key(table) + "]" + end());
        reindex();
    }

    /** a table gone, its header and all to the next. */
    void removeTable(String table) {
        Table found = table(table);
        if (found == null || found.name == null) {
            return;
        }
        int end = lines.size();
        for (Table other : tables) {
            if (other.header > found.header) {
                end = Math.min(end, other.header);
            }
        }
        lines.subList(found.header, end).clear();
        reindex();
    }

    /** a new line's end as the file's first has it, \r\n or \n. */
    private String end() {
        return !lines.isEmpty() && lines.get(0).endsWith("\r") ? "\r" : "";
    }

    /** what toml takes as a word or number: a boolean, an integer, a float. */
    private static final String DECIMAL = "[+-]?(0|[1-9](_?[0-9])*)";
    private static final java.util.regex.Pattern PLAIN = java.util.regex.Pattern.compile("true|false"
            + "|" + DECIMAL + "|0x[0-9A-Fa-f](_?[0-9A-Fa-f])*|0o[0-7](_?[0-7])*|0b[01](_?[01])*"
            + "|" + DECIMAL + "(\\.[0-9](_?[0-9])*([eE][+-]?[0-9](_?[0-9])*)?|[eE][+-]?[0-9](_?[0-9])*)"
            + "|[+-]?(inf|nan)");

    private void reindex() {
        if (!index()) {
            throw new IllegalStateException("the settings came out unreadable");
        }
    }

    String text() {
        StringBuilder text = new StringBuilder();
        for (String line : lines) {
            text.append(line).append('\n');
        }
        return text.toString();
    }

    /** the file written whole or not at all, beside it first, as the engine writes it. */
    void write(File file) throws IOException {
        File dir = file.getParentFile();
        if (dir != null && !dir.isDirectory() && !dir.mkdirs()) {
            throw new IOException("could not make " + dir);
        }
        File part = new File(dir, file.getName() + ".part");
        try (FileOutputStream out = new FileOutputStream(part)) {
            out.write(text().getBytes(StandardCharsets.UTF_8));
            out.getFD().sync();
        }
        if (!part.renameTo(file)) {
            part.delete();
            throw new IOException("could not replace " + file.getName());
        }
    }

    /** a key as toml writes it: bare where it can be, else in quotes. */
    static String key(String name) {
        return name.matches("[A-Za-z0-9_-]+") ? name : string(name);
    }

    static String string(String value) {
        StringBuilder out = new StringBuilder("\"");
        for (int i = 0; i < value.length(); i++) {
            char c = value.charAt(i);
            if (c == '"' || c == '\\') {
                out.append('\\').append(c);
            } else if (c == '\t') {
                out.append("\\t");
            } else if (c == '\n') {
                out.append("\\n");
            } else if (c == '\r') {
                out.append("\\r");
            } else if (c < 0x20 || c == 0x7F) {
                out.append(String.format("\\u%04X", (int) c));
            } else {
                out.append(c);
            }
        }
        return out.append('"').toString();
    }

    /** one line read from left to right, IllegalArgumentException where it isn't plain toml. */
    private static final class Reader {
        final String line;
        int at;

        Reader(String line) {
            this.line = line;
        }

        boolean done() {
            return at >= line.length();
        }

        char peek() {
            return line.charAt(at);
        }

        void space() {
            while (!done() && (peek() == ' ' || peek() == '\t')) {
                at++;
            }
        }

        void expect(String what) {
            if (!line.startsWith(what, at)) {
                throw new IllegalArgumentException();
            }
            at += what.length();
        }

        /** nothing but a comment left. */
        void end() {
            space();
            if (!done() && peek() != '#') {
                throw new IllegalArgumentException();
            }
        }

        /** a key, not dotted. */
        String key() {
            String key;
            if (done()) {
                throw new IllegalArgumentException();
            } else if (peek() == '"') {
                key = basic();
            } else if (peek() == '\'') {
                key = literal();
            } else {
                int start = at;
                while (!done() && (Character.isLetterOrDigit(peek()) && peek() < 0x80 || peek() == '_' || peek() == '-')) {
                    at++;
                }
                if (at == start) {
                    throw new IllegalArgumentException();
                }
                key = line.substring(start, at);
            }
            int after = at;
            space();
            if (!done() && peek() == '.') {
                throw new IllegalArgumentException();
            }
            at = after;
            return key;
        }

        String basic() {
            if (line.startsWith("\"\"\"", at)) {
                throw new IllegalArgumentException();
            }
            at++;
            StringBuilder text = new StringBuilder();
            while (true) {
                if (done()) {
                    throw new IllegalArgumentException();
                }
                char c = line.charAt(at++);
                if (c == '"') {
                    return text.toString();
                } else if (c == '\\') {
                    if (done()) {
                        throw new IllegalArgumentException();
                    }
                    char escape = line.charAt(at++);
                    switch (escape) {
                        case 'b': text.append('\b'); break;
                        case 't': text.append('\t'); break;
                        case 'n': text.append('\n'); break;
                        case 'f': text.append('\f'); break;
                        case 'r': text.append('\r'); break;
                        case 'e': text.append('\u001B'); break;
                        case '"': text.append('"'); break;
                        case '\\': text.append('\\'); break;
                        case 'x': text.appendCodePoint(hex(2)); break;
                        case 'u': text.appendCodePoint(hex(4)); break;
                        case 'U': text.appendCodePoint(hex(8)); break;
                        default: throw new IllegalArgumentException();
                    }
                } else if (c < 0x20 && c != '\t' || c == 0x7F) {
                    throw new IllegalArgumentException();
                } else {
                    text.append(c);
                }
            }
        }

        private int hex(int digits) {
            if (at + digits > line.length()) {
                throw new IllegalArgumentException();
            }
            int value;
            try {
                value = Integer.parseUnsignedInt(line.substring(at, at + digits), 16);
            } catch (NumberFormatException error) {
                throw new IllegalArgumentException();
            }
            if (value > 0x10FFFF || value >= 0xD800 && value <= 0xDFFF || line.substring(at, at + digits).matches(".*[^0-9A-Fa-f].*")) {
                throw new IllegalArgumentException();
            }
            at += digits;
            return value;
        }

        String literal() {
            if (line.startsWith("'''", at)) {
                throw new IllegalArgumentException();
            }
            int end = line.indexOf('\'', at + 1);
            if (end < 0) {
                throw new IllegalArgumentException();
            }
            String text = line.substring(at + 1, end);
            for (int i = 0; i < text.length(); i++) {
                if (text.charAt(i) < 0x20 && text.charAt(i) != '\t' || text.charAt(i) == 0x7F) {
                    throw new IllegalArgumentException();
                }
            }
            at = end + 1;
            return text;
        }

        /** a value on this line: a string, a word or number, or an array or inline table closed here. */
        void value(Entry entry) {
            if (done()) {
                throw new IllegalArgumentException();
            }
            char c = peek();
            if (c == '"') {
                entry.text = basic();
            } else if (c == '\'') {
                entry.text = literal();
            } else if (c == '[') {
                at++;
                entry.items = new ArrayList<>();
                space();
                while (!done() && peek() != ']') {
                    Entry item = new Entry();
                    int start = at;
                    value(item);
                    item.raw = line.substring(start, at);
                    entry.items.add(item);
                    space();
                    if (!done() && peek() == ',') {
                        at++;
                        space();
                    } else {
                        break;
                    }
                }
                expect("]");
            } else if (c == '{') {
                at++;
                space();
                List<String> keys = new ArrayList<>();
                while (!done() && peek() != '}') {
                    String key = key();
                    if (keys.contains(key)) {
                        throw new IllegalArgumentException();
                    }
                    keys.add(key);
                    space();
                    expect("=");
                    space();
                    value(new Entry());
                    space();
                    if (!done() && peek() == ',') {
                        at++;
                        space();
                    } else {
                        break;
                    }
                }
                expect("}");
            } else {
                // dates and times too are left to the menu in game
                int start = at;
                while (!done() && (Character.isLetterOrDigit(peek()) && peek() < 0x80 || "_+-.".indexOf(peek()) >= 0)) {
                    at++;
                }
                if (!PLAIN.matcher(line.substring(start, at)).matches()) {
                    throw new IllegalArgumentException();
                }
            }
        }
    }
}
