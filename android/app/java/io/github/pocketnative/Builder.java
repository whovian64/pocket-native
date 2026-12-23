package io.github.pocketnative;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.database.Cursor;
import android.net.Uri;
import android.os.IBinder;
import android.os.Bundle;
import android.os.ParcelFileDescriptor;
import android.os.PowerManager;
import android.os.ResultReceiver;
import android.os.StatFs;
import android.provider.DocumentsContract;
import android.system.ErrnoException;
import android.system.Os;
import java.io.BufferedInputStream;
import java.io.File;
import java.io.FileOutputStream;
import java.io.FileWriter;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.io.Writer;
import java.net.HttpURLConnection;
import java.net.URL;
import java.util.ArrayList;
import java.util.List;
import java.util.Locale;
import java.security.DigestInputStream;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;

/**
 * Builds a game on the phone from a ROM, in a process of its own kept up by
 * a notification: the C compiler downloaded once, the kit's build of the
 * game through libpocketnative.so, and the game's folder left as
 * games/.built-<title id> for the launcher to take in, its ROM in it as
 * game.3ds.
 */
public final class Builder extends Service {
    static {
        System.loadLibrary("pocketnative");
    }

    /** "blocked", "warned" or "fine", how many files at once, and why, a line each. */
    static native String judge();

    /** the error, or null when it built. */
    private static native String build(String[] paths, int jobs, boolean precache, Builder listener);
    /** the error, or null when it unpacked. */
    private static native String unpack(String from, String to);
    /** the updates and mods beside games, from a folder listed: see builder.rs. */
    static native String extras(String[] roms, String[] entries);

    static final String LLVM = "18.1.8";
    /** the archive's SHA-256, it being a program the app runs, packed in the app. */
    private static final String LLVM_SHA256 = "4231acf7da2a290502cf2296f16fb27bb45531be0f692c9a91536a595b6b0116";
    private static final String CHANNEL = "build";
    private static final int SHOWN = 1;
    private static final long LOG_LIMIT = 4 << 20;

    private static volatile boolean busy;
    private Notification.Builder shown;
    private long lastShown;
    private Writer log;
    private long logged;

    @Override
    public IBinder onBind(Intent intent) {
        return null;
    }

    @Override
    public int onStartCommand(Intent intent, int flags, int startId) {
        ArrayList<String> roms = intent == null ? null : intent.getStringArrayListExtra("roms");
        if (busy || roms == null || roms.isEmpty()) {
            return START_NOT_STICKY;
        }
        busy = true;
        ArrayList<String> names = intent.getStringArrayListExtra("names");
        receiver = intent.getParcelableExtra("receiver");
        count = roms.size();
        NotificationManager manager = getSystemService(NotificationManager.class);
        manager.createNotificationChannel(new NotificationChannel(CHANNEL, "Building games", NotificationManager.IMPORTANCE_LOW));
        PendingIntent open = PendingIntent.getActivity(this, 0, new Intent(this, Launcher.class), PendingIntent.FLAG_IMMUTABLE);
        shown = new Notification.Builder(this, CHANNEL)
                .setSmallIcon(android.R.drawable.stat_sys_download)
                .setContentTitle("Building games")
                .setContentIntent(open)
                .setOngoing(true)
                .setShowWhen(true)
                .setUsesChronometer(true)
                .setOnlyAlertOnce(true);
        startForeground(SHOWN, shown.build(), ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC);
        String keys = intent.getStringExtra("keys");
        int jobs = intent.getIntExtra("jobs", 1);
        precache = intent.getBooleanExtra("precache", true);
        // the storage new games go on, and the one each game built again is on
        File root = new File(intent.getStringExtra("root"));
        File games = Folders.games(root);
        ArrayList<String> roots = intent.getStringArrayListExtra("roots");
        ArrayList<String> picks = intent.getStringArrayListExtra("extras");
        // without it the phone sleeps with its screen off and the build with it
        PowerManager.WakeLock awake = getSystemService(PowerManager.class).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "pocketnative:build");
        awake.acquire(12 * 60 * 60 * 1000L);
        new Thread(() -> {
            int built = 0;
            StringBuilder failed = new StringBuilder();
            try {
                games.mkdirs();
                log = new FileWriter(new File(games, "build.log"));
            } catch (IOException ignored) {
            }
            File tools = null;
            try {
                tools = toolchain();
            } catch (IOException | ErrnoException error) {
                note(error.toString());
                name = "The C compiler";
                failed.append(name).append(": ").append(error.getMessage()).append('\n');
                Bundle done = said();
                done.putString("error", error.getMessage());
                tell(GAME_DONE, done);
            }
            for (index = 0; tools != null && index < count; index++) {
                name = names.get(index);
                shown.setContentTitle("Building " + name + (count > 1 ? " (" + (index + 1) + " of " + count + ")" : ""));
                note("== " + name);
                Uri rom = Uri.parse(roms.get(index));
                // a game built again stays on its storage, with room for it
                File own = "file".equals(rom.getScheme()) ? new File(rom.getPath()) : null;
                String home = roots == null || index >= roots.size() ? "" : roots.get(index);
                File there = own == null || home.isEmpty() ? null : new File(home);
                String picked = picks == null || index >= picks.size() ? null : picks.get(index);
                String error = run(rom, name, picked, tools, keys, jobs, there, there != null && there.getUsableSpace() > own.length() + (512L << 20) ? there : root);
                if (error == null) {
                    built++;
                } else {
                    failed.append(name).append(": ").append(error).append('\n');
                }
                Bundle done = said();
                done.putString("error", error);
                tell(GAME_DONE, done);
            }
            try {
                if (log != null) {
                    log.close();
                }
            } catch (IOException ignored) {
            }
            shareLog(new File(games, "build.log"));
            String title = built == count ? (count == 1 ? "Built " + name : "Built all " + count + " games") : "Built " + built + " of " + count + " games";
            String words = failed.length() == 0 ? "Open Pocket Native to play" : failed + "The build's log is pocket-native-build.log in Downloads.";
            shown.setOngoing(false).setUsesChronometer(false).setWhen(System.currentTimeMillis()).setProgress(0, 0, false).setSmallIcon(android.R.drawable.stat_sys_download_done)
                    .setContentTitle(title).setContentText(words).setStyle(new Notification.BigTextStyle().bigText(words));
            stopForeground(STOP_FOREGROUND_DETACH);
            manager.notify(SHOWN, shown.build());
            Bundle finished = said();
            finished.putInt("built", built);
            tell(FINISHED, finished);
            if (awake.isHeld()) {
                awake.release();
            }
            busy = false;
            stopSelf();
        }).start();
        return START_NOT_STICKY;
    }

    /** what the launcher's build page hears: the game, of how many, and how it goes. */
    private static final int PROGRESS = 1, GAME_DONE = 2, FINISHED = 3;
    private ResultReceiver receiver;
    /** the shaders a game's models need listed, for it to build them when it first starts. */
    private boolean precache = true;
    private volatile int index, count;
    private volatile String name = "";

    private Bundle said() {
        Bundle data = new Bundle();
        data.putInt("index", index);
        data.putInt("count", count);
        data.putString("name", name);
        return data;
    }

    private void tell(int code, Bundle data) {
        if (receiver != null) {
            receiver.send(code, data);
        }
    }

    /** a game built onto a root, a game built again from home, the root it is on. */
    private String run(Uri rom, String name, String picked, File tools, String keys, int jobs, File home, File root) {
        File work = new File(getNoBackupFilesDir(), "build");
        File games = Folders.games(root);
        File out = new File(games, ".building");
        File kit = new File(out, Folders.FOLDER);
        try {
            long kept = keepCompiled(work);
            Launcher.deleteAll(out);
            if (!(work.isDirectory() || work.mkdirs()) || !out.mkdirs()) {
                return "could not make the folders to build in";
            }
            File game;
            if ("file".equals(rom.getScheme())) {
                // a game in the list built again: from its own copy, with
                // what playing it taught, the places it interpreted and the
                // shaders it built, where the kit reads them
                game = new File(rom.getPath());
                String id = game.getName().replaceFirst("\\.3ds$", "");
                File[][] learned = home == null ? new File[0][] : new File[][] {
                    {new File(Folders.game(home, id), "title.hints"), new File(Folders.game(kit, id), "title.hints")},
                    {new File(Folders.saves(home, id), "shaders.txt"), new File(Folders.saves(kit, id), "shaders.txt")},
                };
                for (File[] pair : learned) {
                    if (pair[0].isFile()) {
                        try (InputStream in = new java.io.FileInputStream(pair[0])) {
                            Launcher.copyFile(in, pair[1]);
                        }
                    }
                }
                if (new StatFs(work.getPath()).getAvailableBytes() + kept < (3L << 30) + game.length()) {
                    return "not enough free storage, building it again needs " + ((3L << 30) + game.length()) / (1 << 30) + " GB";
                }
            } else {
                try (ParcelFileDescriptor fd = getContentResolver().openFileDescriptor(rom, "r")) {
                    if (fd == null) {
                        return "could not open the game";
                    }
                    // the game copied in, the C and what it compiles to, and
                    // the game decrypted when it is encrypted, besides the
                    // game copied out
                    long size = fd.getStatSize();
                    long needed = 2 * size + (3L << 30);
                    if (new StatFs(work.getPath()).getAvailableBytes() + kept < needed || new StatFs(out.getPath()).getAvailableBytes() < size) {
                        return "not enough free storage, building it needs " + (needed + size) / (1 << 30) + " GB";
                    }
                    // a copy of its own to build from, by a name that keeps
                    // its kind: the picked file opens only through the
                    // descriptor given for it, not again by its path
                    String kind = name.contains(".") ? name.substring(name.lastIndexOf('.')).toLowerCase() : ".3ds";
                    game = new File(work, "game" + kind);
                    try (InputStream in = new java.io.FileInputStream(fd.getFileDescriptor()); OutputStream to = new FileOutputStream(game)) {
                        byte[] buffer = new byte[4 << 20];
                        long copied = 0;
                        int read;
                        while ((read = in.read(buffer)) > 0) {
                            to.write(buffer, 0, read);
                            copied += read;
                            show("Copying the game in", (int) (copied >> 20), (int) Math.max(1, size >> 20));
                        }
                    }
                }
            }
            // the updates and mods ticked, none ticked too; a game built
            // again takes the update beside it
            String extras = picked == null ? "" : takeExtras(picked, work).getPath();
            String[] paths = {game.getPath(), out.getPath(), getFilesDir().getPath(), new File(work, "kit").getPath(), keys == null ? "" : keys, tools.getPath(), extras};
            String error = build(paths, jobs, precache, this);
            if (error != null) {
                note(error);
                return error;
            }
            File made = Folders.games(kit);
            File[] built = made.listFiles((dir, file) -> !Launcher.DOWNLOAD_PLAY.equals(file));
            if (built == null || built.length != 1 || !Folders.rom(kit, built[0].getName()).isFile()) {
                return "the build left no game";
            }
            // what it hands out through Download Play, taken in as a game is
            File[] children = Folders.game(kit, Launcher.DOWNLOAD_PLAY).listFiles(File::isDirectory);
            for (File child : children == null ? new File[0] : children) {
                if (!settle(kit, child, games)) {
                    note("could not move its Download Play child into place");
                }
            }
            // which Pocket Native built it, for Update games to tell, there
            // before the launcher can take it
            try (OutputStream stamp = new FileOutputStream(new File(built[0], "built.txt"))) {
                stamp.write(getPackageManager().getPackageInfo(getPackageName(), 0).versionName.getBytes(java.nio.charset.StandardCharsets.UTF_8));
            } catch (android.content.pm.PackageManager.NameNotFoundException ignored) {
            }
            if (!settle(kit, built[0], games)) {
                return "could not move the game into place";
            }
            return null;
        } catch (IOException error) {
            note(error.toString());
            return error.getMessage();
        } finally {
            Launcher.deleteAll(out);
            Launcher.deleteAll(work);
        }
    }

    /**
     * work emptied but for kit/recomp, what a build the app was stopped in
     * compiled, for the kit to take up where it was; its size, which the
     * build takes again or frees.
     */
    private static long keepCompiled(File work) {
        File kit = new File(work, "kit"), recomp = new File(kit, "recomp");
        for (File dir : new File[] {work, kit}) {
            File[] parts = dir.listFiles();
            for (File part : parts == null ? new File[0] : parts) {
                if (!part.equals(kit) && !part.equals(recomp)) {
                    Launcher.deleteAll(part);
                }
            }
        }
        return size(recomp);
    }

    private static long size(File file) {
        File[] parts = file.listFiles();
        long size = parts == null ? file.length() : 0;
        for (File part : parts == null ? new File[0] : parts) {
            size += size(part);
        }
        return size;
    }

    /** a game the kit built as games/.built-<id> for the launcher to take in, its ROM in it as game.3ds. */
    private static boolean settle(File kit, File folder, File games) {
        File settled = new File(games, ".built-" + folder.getName());
        Launcher.deleteAll(settled);
        String id = folder.getName();
        File update = Folders.update(kit, id), mods = Folders.mods(kit, id);
        return Folders.rom(kit, id).renameTo(new File(folder, "game.3ds"))
                && (!update.isFile() || update.renameTo(new File(folder, "game.update.3ds")))
                && (!mods.isDirectory() || mods.renameTo(new File(folder, "mods")))
                && folder.renameTo(settled);
    }

    /**
     * the updates and mods ticked for a game copied in from where they were
     * picked, a mod's folder from where the mod starts in it, and the kit's
     * list of them.
     */
    private File takeExtras(String picked, File work) throws IOException {
        File dir = new File(work, "extras");
        Launcher.deleteAll(dir);
        if (!dir.mkdirs()) {
            throw new IOException("could not make " + dir);
        }
        String[] lines = picked.isEmpty() ? new String[0] : picked.split("\n");
        StringBuilder list = new StringBuilder();
        for (int i = 0; i < lines.length; i++) {
            String[] parts = lines[i].split("\t", -1);
            if (parts.length < 5) {
                continue;
            }
            show("Copying its updates and mods in", i, lines.length);
            Uri uri = Uri.parse(parts[2]);
            String inner = parts[3], shown = "", kind = "";
            String[] columns = {DocumentsContract.Document.COLUMN_DISPLAY_NAME, DocumentsContract.Document.COLUMN_MIME_TYPE};
            try (Cursor cursor = getContentResolver().query(uri, columns, null, null, null)) {
                if (cursor != null && cursor.moveToFirst()) {
                    shown = cursor.getString(0) == null ? "" : cursor.getString(0);
                    kind = cursor.getString(1) == null ? "" : cursor.getString(1);
                }
            }
            File to;
            if (DocumentsContract.Document.MIME_TYPE_DIR.equals(kind)) {
                to = new File(dir, String.valueOf(i));
                copyFolder(uri, DocumentsContract.getDocumentId(uri), "", inner.toLowerCase(Locale.ROOT), to);
                inner = "";
            } else {
                to = new File(dir, i + (shown.contains(".") ? shown.substring(shown.lastIndexOf('.')).toLowerCase(Locale.ROOT) : ""));
                try (InputStream in = getContentResolver().openInputStream(uri)) {
                    if (in == null) {
                        throw new IOException("could not open " + parts[4]);
                    }
                    Launcher.copyFile(in, to);
                }
            }
            list.append(parts[0]).append('\t').append(parts[1]).append('\t').append(to.getPath()).append('\t').append(inner).append('\t').append(parts[4]).append('\n');
        }
        File file = new File(work, "extras.txt");
        try (OutputStream out = new FileOutputStream(file)) {
            out.write(list.toString().getBytes(java.nio.charset.StandardCharsets.UTF_8));
        }
        return file;
    }

    /** a picked folder's files from inner on, inner lowercase, into to. */
    private void copyFolder(Uri tree, String id, String path, String inner, File to) throws IOException {
        String[] columns = {DocumentsContract.Document.COLUMN_DOCUMENT_ID, DocumentsContract.Document.COLUMN_DISPLAY_NAME, DocumentsContract.Document.COLUMN_MIME_TYPE};
        List<String[]> found = new ArrayList<>();
        try (Cursor cursor = getContentResolver().query(DocumentsContract.buildChildDocumentsUriUsingTree(tree, id), columns, null, null, null)) {
            while (cursor != null && cursor.moveToNext()) {
                found.add(new String[] {cursor.getString(0), cursor.getString(1), cursor.getString(2)});
            }
        }
        for (String[] child : found) {
            String name = child[1];
            if (name == null || name.contains("/") || name.equals(".") || name.equals("..")) {
                continue;
            }
            String here = path + name, lower = here.toLowerCase(Locale.ROOT);
            if (DocumentsContract.Document.MIME_TYPE_DIR.equals(child[2])) {
                if ((lower + "/").startsWith(inner) || inner.startsWith(lower + "/")) {
                    copyFolder(tree, child[0], here + "/", inner, to);
                }
            } else if (lower.startsWith(inner)) {
                File out = new File(to, here.substring(inner.length()));
                out.getParentFile().mkdirs();
                try (InputStream in = getContentResolver().openInputStream(DocumentsContract.buildDocumentUriUsingTree(tree, child[0]))) {
                    if (in == null) {
                        throw new IOException("could not open " + here);
                    }
                    Launcher.copyFile(in, out);
                }
            }
        }
    }

    /** the compiler the app came with, unpacked and checked the first time. */
    private File toolchain() throws IOException, ErrnoException {
        File dir = new File(getFilesDir(), "llvm-" + LLVM);
        if (new File(dir, "bin/llvm").isFile()) {
            return dir;
        }
        File part = new File(getFilesDir(), "llvm.part");
        File packed = new File(getFilesDir(), "llvm.tar.zst");
        Launcher.deleteAll(part);
        packed.delete();
        note("== unpacking the C compiler, LLVM " + LLVM + ", once");
        shown.setContentText("Unpacking the C compiler, once");
        getSystemService(NotificationManager.class).notify(SHOWN, shown.build());
        MessageDigest digest;
        try {
            digest = MessageDigest.getInstance("SHA-256");
        } catch (NoSuchAlgorithmException error) {
            throw new IOException(error);
        }
        InputStream source;
        try {
            source = getAssets().open("llvm-" + LLVM + "-android.tar.zst");
        } catch (IOException error) {
            throw new IOException("this app was built without the C compiler, so it can't build games");
        }
        try (InputStream raw = new DigestInputStream(new BufferedInputStream(source), digest);
             OutputStream file = new FileOutputStream(packed)) {
            byte[] buffer = new byte[1 << 16];
            int read;
            while ((read = raw.read(buffer)) > 0) {
                file.write(buffer, 0, read);
            }
        }
        StringBuilder hex = new StringBuilder();
        for (byte b : digest.digest()) {
            hex.append(String.format("%02x", b));
        }
        if (!hex.toString().equals(LLVM_SHA256)) {
            packed.delete();
            throw new IOException("the compiler packed in this app isn't the one it expects");
        }
        String error = unpack(packed.getPath(), part.getPath());
        packed.delete();
        if (error != null) {
            Launcher.deleteAll(part);
            throw new IOException(error);
        }
        for (String alias : new String[] {"clang", "ld.lld", "llvm-strip"}) {
            Os.symlink("llvm", new File(part, "bin/" + alias).getPath());
        }
        if (!part.renameTo(dir)) {
            throw new IOException("could not put the compiler in place");
        }
        return dir;
    }

    /** the build's log copied into Downloads as pocket-native-build.log, to send from there. */
    private void shareLog(File built) {
        if (!built.isFile()) {
            return;
        }
        android.content.ContentResolver resolver = getContentResolver();
        android.net.Uri downloads = android.provider.MediaStore.Downloads.EXTERNAL_CONTENT_URI;
        String where = android.provider.MediaStore.MediaColumns.DISPLAY_NAME + "=?";
        try {
            resolver.delete(downloads, where, new String[] {"pocket-native-build.log"});
        } catch (SecurityException ignored) {
            // one an earlier install left, which stays beside the new one
        }
        android.content.ContentValues values = new android.content.ContentValues();
        values.put(android.provider.MediaStore.MediaColumns.DISPLAY_NAME, "pocket-native-build.log");
        values.put(android.provider.MediaStore.MediaColumns.MIME_TYPE, "text/plain");
        Uri copy = resolver.insert(downloads, values);
        if (copy == null) {
            return;
        }
        try (InputStream in = new java.io.FileInputStream(built); OutputStream out = resolver.openOutputStream(copy)) {
            byte[] buffer = new byte[1 << 16];
            int read;
            while ((read = in.read(buffer)) > 0) {
                out.write(buffer, 0, read);
            }
        } catch (IOException ignored) {
        }
    }

    /** a line of the build's, for its log and the notification. */
    synchronized void note(String line) {
        try {
            if (log != null && logged < LOG_LIMIT) {
                log.write(line + "\n");
                log.flush();
                logged += line.length() + 1;
            }
        } catch (IOException ignored) {
        }
        if (line.startsWith("== ")) {
            show(line.substring(3), 0, 0);
        }
    }

    synchronized void compiled(int done, int total) {
        // the longest files are started first and are done last
        show("Compiling, " + done + " of " + total + " files" + (done < total && done * 10 >= total * 9 ? ". The last files take longest." : ""), done, total);
    }

    private void show(String text, int done, int total) {
        long now = System.currentTimeMillis();
        if (shown == null || (now - lastShown < 500 && done != total && total != 0)) {
            return;
        }
        lastShown = now;
        shown.setContentText(text).setProgress(total, done, total == 0);
        getSystemService(NotificationManager.class).notify(SHOWN, shown.build());
        Bundle data = said();
        data.putInt("done", done);
        data.putInt("of", total);
        data.putString("note", text);
        tell(PROGRESS, data);
    }

    /** a file the build needs, the system font and the Mii placeholder; null when it can't be had. */
    byte[] fetch(String url) {
        try {
            HttpURLConnection connection = (HttpURLConnection) new URL(url).openConnection();
            connection.setConnectTimeout(30000);
            try (InputStream in = connection.getInputStream()) {
                java.io.ByteArrayOutputStream bytes = new java.io.ByteArrayOutputStream();
                byte[] buffer = new byte[1 << 16];
                int read;
                while ((read = in.read(buffer)) > 0) {
                    bytes.write(buffer, 0, read);
                }
                return bytes.toByteArray();
            } finally {
                connection.disconnect();
            }
        } catch (IOException error) {
            note("could not download " + url + ", " + error.getMessage());
            return null;
        }
    }
}
