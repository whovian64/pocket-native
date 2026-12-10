package io.github.pocketnative;

import android.content.Context;
import android.database.Cursor;
import android.net.Uri;
import android.provider.OpenableColumns;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.io.RandomAccessFile;
import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collections;
import java.util.Enumeration;
import java.util.List;
import java.util.zip.ZipEntry;
import java.util.zip.ZipException;
import java.util.zip.ZipFile;
import org.json.JSONException;
import org.json.JSONObject;

/**
 * The Vulkan drivers a game may draw with: the device's own, the Turnip the
 * app carries, and those the player added, a folder each in drivers/ as
 * adrenotools packs them, meta.json naming the library beside it. The game
 * unpacks the Turnip it carries the first time a game starts with it.
 */
final class Drivers {
    /** the Turnip in the app, its folder in drivers/ */
    static final String BUILT_IN = "turnip";
    /** the Turnip build.sh packs, pocket-native-turnip-<version>.zip, checked against its sum */
    static final String TURNIP = "26.3.2";
    static final String TURNIP_SHA256 = "40403d78e6b3ef5dce0ab6f596ab3ae0419cc31b5ff7de65dfb630baf35418c3";
    /** the most a driver's files may take, all told */
    private static final long MOST = 256L << 20;
    /** EM_AARCH64 */
    private static final int ARM64 = 183;
    /** what a driver's folder may be called, which settings.toml takes as it is */
    private static final String NAME = "[A-Za-z0-9_][A-Za-z0-9._-]*";

    private Drivers() {
    }

    /** a file that isn't a driver, as against one that could not be read or kept. */
    static final class NotDriver extends IOException {
        NotDriver(String why) {
            super(why);
        }
    }

    static File dir(Context context) {
        return new File(context.getFilesDir(), "drivers");
    }

    /** "system", the Turnip the app carries, then the drivers added, by folder name. */
    static List<String> list(Context context) {
        List<String> added = new ArrayList<>();
        File[] folders = dir(context).listFiles();
        if (folders != null) {
            for (File folder : folders) {
                String name = folder.getName();
                if (name.matches(NAME) && !name.equals(BUILT_IN) && new File(folder, "meta.json").isFile()) {
                    added.add(name);
                }
            }
        }
        Collections.sort(added);
        added.add(0, BUILT_IN);
        added.add(0, "system");
        return added;
    }

    /**
     * a driver's name and version as its meta.json gives them, else its
     * folder's name; an added one says so, which no meta.json can make look
     * like the built-in one.
     */
    static String label(Context context, String name) {
        if (name.equals("system")) {
            return "System";
        }
        if (name.equals(BUILT_IN)) {
            return "Turnip " + TURNIP + " (built in)";
        }
        String label = name;
        try {
            JSONObject meta = new JSONObject(new String(read(new File(new File(dir(context), name), "meta.json"), 1 << 16), StandardCharsets.UTF_8));
            label = (meta.optString("name", name) + " " + meta.optString("driverVersion", "")).replaceAll("\\p{Cntrl}", " ").trim();
        } catch (IOException | JSONException ignored) {
        }
        return (label.length() > 60 ? label.substring(0, 60) : label) + " (added)";
    }

    /** the driver the next game starts with, by folder name: the one chosen, else the built-in Turnip where it draws by default. */
    static String chosen(Context context, boolean turnip) {
        return setting(context, "gpu_driver", turnip ? BUILT_IN : "system").replace("\"", "");
    }

    /** whether the next game draws with Vulkan: as chosen, else where Turnip draws and Vulkan never crashed by default. */
    static boolean vulkan(Context context, boolean turnip) {
        String renderer = setting(context, "renderer", "").replace("\"", "");
        return renderer.isEmpty() ? turnip && !crashed(context) : renderer.equals("vulkan");
    }

    /** whether OpenGL ES is the default since Vulkan crashed by default, nothing chosen. */
    static boolean crashedHere(Context context, boolean turnip) {
        return turnip && setting(context, "renderer", "").isEmpty() && crashed(context);
    }

    /** what a crash with Vulkan by default left, as settings.rs keeps it: vulkan.starting still there, or vulkan.crashed. */
    private static boolean crashed(Context context) {
        File config = settingsFile(context).getParentFile();
        return new File(config, "vulkan.starting").exists() || new File(config, "vulkan.crashed").exists();
    }

    /**
     * whether GL's name for the GPU is an Adreno of a generation Turnip
     * draws on, the 6xx, 7xx and 8xx, as settings.rs judges it.
     */
    static boolean turnipDraws(String gpu) {
        int at = gpu.indexOf("Adreno");
        if (at < 0) {
            return false;
        }
        String rest = gpu.substring(at + "Adreno".length()).trim();
        if (rest.startsWith("(TM)")) {
            rest = rest.substring(4).trim();
        }
        int digits = 0;
        while (digits < rest.length() && rest.charAt(digits) >= '0' && rest.charAt(digits) <= '9') {
            digits++;
        }
        return digits == 3 && rest.charAt(0) >= '6' && rest.charAt(0) <= '8';
    }

    /** the driver the next game starts with: "system" or a name list gives. */
    static void choose(Context context, String name) throws IOException {
        if (!name.matches(NAME)) {
            throw new IOException("no driver " + name);
        }
        putSetting(context, "gpu_driver", "\"" + name + "\"");
    }

    /** OpenGL ES or Vulkan for the next game, "gles" or "vulkan". */
    static void useRenderer(Context context, String renderer) throws IOException {
        putSetting(context, "renderer", "\"" + renderer + "\"");
    }

    /** an added driver's folder gone, the system's chosen again if it was. */
    static void delete(Context context, String name) throws IOException {
        if (name.equals("system") || !name.matches(NAME)) {
            throw new IOException("no driver " + name);
        }
        // the built-in one comes back out of the app when next chosen
        Launcher.deleteAll(new File(dir(context), name));
        if (chosen(context, false).equals(name) && !name.equals(BUILT_IN)) {
            choose(context, "system");
        }
    }

    /**
     * a driver from a zip as adrenotools packs them, meta.json and the
     * library at its root or in one folder, or from a bare libvulkan_*.so,
     * into drivers/; its folder's name. A zip with a path out of its folder,
     * or a library that isn't 64-bit ARM, is turned down.
     */
    static String install(Context context, Uri uri) throws IOException {
        InputStream in = context.getContentResolver().openInputStream(uri);
        if (in == null) {
            throw new IOException("could not open it");
        }
        try (InputStream source = in) {
            return install(dir(context), source, displayName(context, uri));
        }
    }

    static String install(File drivers, InputStream in, String fileName) throws IOException {
        File incoming = new File(drivers, ".incoming");
        File part = new File(drivers, ".incoming.part");
        Launcher.deleteAll(incoming);
        part.delete();
        drivers.mkdirs();
        try {
            copy(in, part, MOST);
            byte[] head = read(part, 4);
            JSONObject meta;
            if (head.length == 4 && head[0] == 'P' && head[1] == 'K') {
                meta = fromZip(part, incoming);
            } else if (head.length == 4 && head[0] == 0x7f && head[1] == 'E' && head[2] == 'L' && head[3] == 'F') {
                meta = fromLibrary(part, fileName, incoming);
            } else {
                throw new NotDriver("it is neither a driver zip nor a .so");
            }
            String name = folderName(meta.optString("name", ""));
            if (name.isEmpty()) {
                name = folderName(meta.getString("libraryName").replaceAll("\\.so$", ""));
            }
            if (name.isEmpty()) {
                name = "driver";
            }
            // beside the drivers already there, none replaced
            String free = name;
            for (int n = 2; free.equals("system") || free.equals(BUILT_IN) || new File(drivers, free).exists(); n++) {
                free = name + "-" + n;
            }
            if (!incoming.renameTo(new File(drivers, free))) {
                throw new IOException("could not keep it in " + free);
            }
            return free;
        } catch (JSONException error) {
            throw new NotDriver("its meta.json is not one adrenotools reads, " + error.getMessage());
        } catch (ZipException error) {
            throw new NotDriver("the zip does not read, " + error.getMessage());
        } finally {
            part.delete();
            Launcher.deleteAll(incoming);
        }
    }

    /** a name as a folder's, nothing but letters, digits, . _ and -, starting with neither . nor -. */
    private static String folderName(String name) {
        String folder = name.replaceAll("[^A-Za-z0-9._-]+", "-").replaceAll("^[-.]+|-+$", "");
        return folder.length() > 64 ? folder.substring(0, 64) : folder;
    }

    private static JSONObject fromZip(File zipped, File to) throws IOException, JSONException {
        try (ZipFile zip = new ZipFile(zipped)) {
            if (zip.size() > 1024) {
                throw new NotDriver("the zip has more files than a driver");
            }
            String folder = null;
            List<ZipEntry> entries = new ArrayList<>();
            for (Enumeration<? extends ZipEntry> all = zip.entries(); all.hasMoreElements(); ) {
                ZipEntry entry = all.nextElement();
                String path = entry.getName();
                if (path.startsWith("/") || path.contains("\\") || path.contains(":") || ("/" + path + "/").contains("/../")) {
                    throw new NotDriver("the zip has a path out of it, " + path);
                }
                entries.add(entry);
                if (path.endsWith("meta.json") && (path.equals("meta.json") || path.indexOf('/') == path.length() - "/meta.json".length())) {
                    String at = path.substring(0, path.length() - "meta.json".length());
                    if (folder == null || at.length() < folder.length()) {
                        folder = at;
                    }
                }
            }
            if (folder == null) {
                throw new NotDriver("the zip has no meta.json");
            }
            ZipEntry metaEntry = zip.getEntry(folder + "meta.json");
            byte[] metaBytes;
            try (InputStream in = zip.getInputStream(metaEntry)) {
                metaBytes = readAll(in, 1 << 16);
            }
            JSONObject meta = new JSONObject(new String(metaBytes, StandardCharsets.UTF_8));
            String library = meta.getString("libraryName");
            if (!plainLibrary(library)) {
                throw new NotDriver("its libraryName is not a library's name, " + library);
            }
            to.mkdirs();
            try (OutputStream out = new FileOutputStream(new File(to, "meta.json"))) {
                out.write(metaBytes);
            }
            long left = MOST;
            for (ZipEntry entry : entries) {
                String name = entry.getName().substring(Math.min(folder.length(), entry.getName().length()));
                if (entry.isDirectory() || !entry.getName().startsWith(folder) || !plainLibrary(name)) {
                    continue;
                }
                File file = new File(to, name);
                try (InputStream in = zip.getInputStream(entry)) {
                    left -= copy(in, file, left);
                }
                checkLibrary(file);
            }
            if (!new File(to, library).isFile()) {
                throw new NotDriver("the zip has no " + library);
            }
            // the library and the ones beside it it needs, nothing else
            List<String> kept = new ArrayList<>();
            kept.add(library);
            for (int at = 0; at < kept.size(); at++) {
                for (String needed : needed(new File(to, kept.get(at)))) {
                    if (!kept.contains(needed) && new File(to, needed).isFile()) {
                        kept.add(needed);
                    }
                }
            }
            for (String name : to.list()) {
                if (!name.equals("meta.json") && !kept.contains(name)) {
                    new File(to, name).delete();
                }
            }
            return meta;
        }
    }

    /** the libraries a 64-bit library names as needed, from its dynamic section, the first 64. */
    private static List<String> needed(File library) throws IOException {
        List<String> names = new ArrayList<>();
        try (RandomAccessFile file = new RandomAccessFile(library, "r")) {
            ByteBuffer header = at(file, 0, 64);
            long sections = header.getLong(0x28);
            int size = header.getShort(0x3a) & 0xffff;
            int count = Math.min(header.getShort(0x3c) & 0xffff, 256);
            for (int i = 0; i < count; i++) {
                ByteBuffer section = at(file, sections + (long) i * size, 64);
                if (section.getInt(4) != 6) {
                    continue;
                }
                ByteBuffer dynamic = at(file, section.getLong(0x18), (int) Math.min(section.getLong(0x20), 1 << 16));
                ByteBuffer strings = at(file, sections + (long) section.getInt(0x28) * size, 64);
                long text = strings.getLong(0x18);
                for (int entry = 0; entry + 16 <= dynamic.limit() && dynamic.getLong(entry) != 0 && names.size() < 64; entry += 16) {
                    if (dynamic.getLong(entry) == 1) {
                        ByteBuffer name = at(file, text + dynamic.getLong(entry + 8), 256);
                        StringBuilder built = new StringBuilder();
                        while (name.hasRemaining() && name.get(name.position()) != 0) {
                            built.append((char) name.get());
                        }
                        names.add(built.toString());
                    }
                }
                break;
            }
        } catch (RuntimeException error) {
            throw new NotDriver(library.getName() + " is not a library that loads");
        }
        return names;
    }

    private static ByteBuffer at(RandomAccessFile file, long offset, int size) throws IOException {
        byte[] bytes = new byte[(int) Math.max(0, Math.min(size, file.length() - offset))];
        file.seek(offset);
        file.readFully(bytes);
        return ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN);
    }

    private static JSONObject fromLibrary(File library, String name, File to) throws IOException, JSONException {
        if (name == null || !plainLibrary(name)) {
            name = "libvulkan_added.so";
        }
        checkLibrary(library);
        to.mkdirs();
        if (!library.renameTo(new File(to, name))) {
            throw new IOException("could not keep " + name);
        }
        JSONObject meta = new JSONObject();
        meta.put("schemaVersion", 1);
        meta.put("name", name.replaceAll("^lib", "").replaceAll("\\.so$", ""));
        meta.put("description", "added as a bare library");
        meta.put("author", "");
        meta.put("packageVersion", "1");
        meta.put("vendor", "");
        meta.put("driverVersion", "");
        meta.put("minApi", 28);
        meta.put("libraryName", name);
        try (OutputStream out = new FileOutputStream(new File(to, "meta.json"))) {
            out.write(meta.toString(2).getBytes(StandardCharsets.UTF_8));
        }
        return meta;
    }

    /** a file name ending in .so, with no folder in it. */
    private static boolean plainLibrary(String name) {
        return name.endsWith(".so") && name.length() > 3 && !name.startsWith(".") && !name.contains("/") && !name.contains("\\");
    }

    /** a 64-bit ARM ELF file, which a link or anything else isn't. */
    private static void checkLibrary(File file) throws IOException {
        byte[] head = read(file, 20);
        boolean elf = head.length == 20 && head[0] == 0x7f && head[1] == 'E' && head[2] == 'L' && head[3] == 'F';
        if (!elf || head[4] != 2 || ((head[18] & 0xff) | (head[19] & 0xff) << 8) != ARM64) {
            throw new NotDriver(file.getName() + " is not a 64-bit ARM library");
        }
    }

    private static String displayName(Context context, Uri uri) {
        try (Cursor cursor = context.getContentResolver().query(uri, new String[] {OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (cursor != null && cursor.moveToFirst()) {
                return new File(cursor.getString(0)).getName();
            }
        } catch (RuntimeException ignored) {
        }
        return null;
    }

    /** in to the file, at most `most` bytes; how many. */
    private static long copy(InputStream in, File to, long most) throws IOException {
        to.getParentFile().mkdirs();
        byte[] buffer = new byte[1 << 16];
        long done = 0;
        try (FileOutputStream out = new FileOutputStream(to)) {
            int read;
            while ((read = in.read(buffer)) > 0) {
                done += read;
                if (done > most) {
                    throw new NotDriver("it is bigger than a driver should be");
                }
                out.write(buffer, 0, read);
            }
        }
        return done;
    }

    private static byte[] read(File file, int most) throws IOException {
        try (InputStream in = new FileInputStream(file)) {
            return readAll(in, most);
        }
    }

    private static byte[] readAll(InputStream in, int most) throws IOException {
        byte[] bytes = new byte[most];
        int at = 0;
        while (at < most) {
            int read = in.read(bytes, at, most - at);
            if (read < 0) {
                break;
            }
            at += read;
        }
        return java.util.Arrays.copyOf(bytes, at);
    }

    private static File settingsFile(Context context) {
        return new File(new File(context.getFilesDir(), "config"), "settings.toml");
    }

    private static String setting(Context context, String key, String fallback) {
        try {
            for (String line : new String(read(settingsFile(context), 1 << 20), StandardCharsets.UTF_8).split("\n")) {
                String[] parts = line.split("=", 2);
                if (parts.length == 2 && parts[0].trim().equals(key)) {
                    return parts[1].trim();
                }
            }
        } catch (IOException ignored) {
        }
        return fallback;
    }

    /**
     * a setting into settings.toml, at the top, where no table holds it: the
     * new file beside the old, which it then replaces. A game running saves
     * the settings it started with over it as it ends.
     */
    private static void putSetting(Context context, String key, String value) throws IOException {
        File file = settingsFile(context);
        List<String> lines = new ArrayList<>();
        if (file.isFile()) {
            for (String line : new String(read(file, 1 << 20), StandardCharsets.UTF_8).split("\n")) {
                String[] parts = line.split("=", 2);
                if (!line.isEmpty() && !(parts.length == 2 && parts[0].trim().equals(key))) {
                    lines.add(line);
                }
            }
        }
        lines.add(0, key + " = " + value);
        file.getParentFile().mkdirs();
        File part = new File(file.getPath() + ".part");
        try (FileOutputStream out = new FileOutputStream(part)) {
            out.write((String.join("\n", lines) + "\n").getBytes(StandardCharsets.UTF_8));
            out.getFD().sync();
        }
        if (!part.renameTo(file)) {
            part.delete();
            throw new IOException("could not save " + file);
        }
    }
}
