package io.github.pocketnative;

import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.nio.charset.StandardCharsets;
import java.nio.file.Files;
import java.util.HashSet;
import java.util.Set;

/**
 * where things are in a storage's folder, the root, as
 * recompiler/abi/src/folders.rs names them: a game's build in games/<id>,
 * Download Play's children in games/download-play/<id>, the ROM in
 * roms/<id>.3ds, and what playing made in saves/, mods/, cheats/ and
 * textures/, for an update to leave alone. the code stays in the app's
 * own code/<id>.so.
 */
final class Folders {
    static final String ENGINE = "engine";
    static final String GAMES = "games";
    static final String ROMS = "roms";
    static final String SAVES = "saves";
    static final String DOWNLOAD_PLAY = "download-play";
    /** the folder the kit puts together in its output folder, a root. */
    static final String FOLDER = "Pocket Native";
    private static final String TAG = "PocketNative";

    private Folders() {
    }

    /** a title Download Play hands out. */
    static boolean isChild(String id) {
        return id.startsWith("00040001");
    }

    static File games(File root) {
        return new File(root, GAMES);
    }

    /** a game's build, a child's in Download Play's folder, and Download Play's own folder. */
    static File game(File root, String id) {
        if (DOWNLOAD_PLAY.equals(id)) {
            return new File(games(root), DOWNLOAD_PLAY);
        }
        return isChild(id) ? new File(new File(games(root), DOWNLOAD_PLAY), id) : new File(games(root), id);
    }

    /** the root a game's build folder is in, a Download Play child's a folder deeper. */
    static File root(File game) {
        File games = game.getAbsoluteFile().getParentFile();
        if (games != null && DOWNLOAD_PLAY.equals(games.getName())) {
            games = games.getParentFile();
        }
        return games == null ? null : games.getParentFile();
    }

    static File rom(File root, String id) {
        return new File(new File(root, ROMS), id + ".3ds");
    }

    /** its update, beside its ROM, which the engine lays over it. */
    static File update(File root, String id) {
        return new File(new File(root, ROMS), id + ".update.3ds");
    }

    static File saves(File root, String id) {
        return new File(new File(root, SAVES), id);
    }

    static File mods(File root, String id) {
        return new File(new File(root, "mods"), id);
    }

    static File cheats(File root, String id) {
        return new File(new File(root, "cheats"), id + ".txt");
    }

    static File textures(File root, String id) {
        return new File(new File(root, "textures"), id);
    }

    static File amiibo(File root) {
        return new File(root, "amiibo");
    }

    static File filters(File root) {
        return new File(root, "filters");
    }

    /** what playing a game made, its saves, mods, cheats and texture pack, the same order on every root. */
    static File[] played(File root, String id) {
        return new File[] {saves(root, id), mods(root, id), cheats(root, id), textures(root, id)};
    }

    // ---- the layout before 0.7.0

    /**
     * a root's games from before 0.7.0 laid out anew, renamed only: a game's
     * data/ to saves/<id>, its textures, mods, cheats and game.3ds to theirs.
     * nothing there already is replaced, what can't go stays and is noted in
     * migration.txt, so it is safe to run again and cut short.
     */
    static void migrate(File root) {
        Migration log = new Migration(root);
        File[] folders = games(root).listFiles();
        for (File folder : folders == null ? new File[0] : folders) {
            if (folder.getName().startsWith(".") || !folder.isDirectory()) {
                continue;
            }
            migrate(root, folder, folder.getName(), log);
            if (DOWNLOAD_PLAY.equals(folder.getName())) {
                File[] children = folder.listFiles();
                for (File child : children == null ? new File[0] : children) {
                    if (child.getName().matches("[0-9A-Fa-f]{16}") && child.isDirectory()) {
                        migrate(root, child, child.getName(), log);
                    }
                }
            }
        }
    }

    private static void migrate(File root, File folder, String id, Migration log) {
        File data = new File(folder, "data");
        log.place(new File(data, "textures"), textures(root, id), false);
        log.place(data, saves(root, id), false);
        log.place(new File(folder, "cheats.txt"), new File(saves(root, id), "cheats.txt"), true);
        log.place(new File(folder, "mods"), mods(root, id), false);
        File cheats = new File(folder, "cheats");
        File[] files = cheats.listFiles();
        for (File file : files == null ? new File[0] : files) {
            log.place(file, new File(new File(root, "cheats"), file.getName()), true);
        }
        if (files != null) {
            cheats.delete();
        }
        // a copy from a host whose ROM in roms was there before keeps it when the copy goes
        boolean there = rom(root, id).exists();
        log.place(new File(folder, "game.3ds"), rom(root, id), false);
        File temporary = new File(folder, ".temporary");
        if (there && temporary.isFile()) {
            try {
                Files.write(temporary.toPath(), "kept\n".getBytes(StandardCharsets.UTF_8));
            } catch (IOException ignored) {
                // the copy's mark stays as it was
            }
        }
    }

    /** the moves on one root, each said in the system log and in migration.txt once. */
    private static final class Migration {
        private final File file;
        private final Set<String> said = new HashSet<>();

        Migration(File root) {
            file = new File(root, "migration.txt");
            try {
                for (String line : new String(Files.readAllBytes(file.toPath()), StandardCharsets.UTF_8).split("\n")) {
                    said.add(line);
                }
            } catch (IOException ignored) {
                // none yet
            }
        }

        /**
         * from where to says, when nothing is there: two folders each child,
         * the emptied one gone; the same file twice the old one gone; two cheat
         * files the old one's missing cheats added to the new. anything else
         * stays where it is.
         */
        void place(File from, File to, boolean cheats) {
            if (!from.exists()) {
                return;
            }
            if (!to.exists()) {
                to.getParentFile().mkdirs();
                note(from.renameTo(to) ? "moved " + from + " to " + to : "could not move " + from + " to " + to);
            } else if (from.isDirectory() && to.isDirectory()) {
                File[] inside = from.listFiles();
                for (File child : inside == null ? new File[0] : inside) {
                    place(child, new File(to, child.getName()), cheats);
                }
                String[] left = from.list();
                if (left != null && left.length == 0) {
                    from.delete();
                }
            } else if (from.isFile() && to.isFile() && same(from, to)) {
                note(from.delete() ? "removed " + from + ", the same as " + to : "could not remove " + from + ", the same as " + to);
            } else if (cheats && from.isFile() && to.isFile()) {
                try {
                    int added = Cheats.mergeFile(from, to);
                    note("left " + from + ", " + to + " is there" + (added > 0 ? ", " + added + (added == 1 ? " cheat" : " cheats") + " it lacked added to it" : ""));
                } catch (IOException error) {
                    note("left " + from + ", " + to + " is there and could not take its cheats: " + error.getMessage());
                }
            } else {
                note("left " + from + ", " + to + " is there");
            }
        }

        private void note(String line) {
            android.util.Log.i(TAG, "layout: " + line);
            if (!said.add(line)) {
                return;
            }
            try (OutputStream out = new FileOutputStream(file, true)) {
                out.write((line + "\n").getBytes(StandardCharsets.UTF_8));
            } catch (IOException ignored) {
                // said in the system log alone
            }
        }
    }

    /** whether two files hold the same bytes. */
    static boolean same(File a, File b) {
        if (a.length() != b.length()) {
            return false;
        }
        try (InputStream one = new FileInputStream(a); InputStream two = new FileInputStream(b)) {
            byte[] x = new byte[1 << 20], y = new byte[1 << 20];
            while (true) {
                int read = readFully(one, x);
                if (read != readFully(two, y)) {
                    return false;
                }
                if (read <= 0) {
                    return true;
                }
                for (int i = 0; i < read; i++) {
                    if (x[i] != y[i]) {
                        return false;
                    }
                }
            }
        } catch (IOException error) {
            return false;
        }
    }

    private static int readFully(InputStream in, byte[] buffer) throws IOException {
        int at = 0;
        while (at < buffer.length) {
            int read = in.read(buffer, at, buffer.length - at);
            if (read < 0) {
                break;
            }
            at += read;
        }
        return at;
    }
}
