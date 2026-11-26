package io.github.pocketnative;

import android.app.Notification;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.app.Service;
import android.content.Intent;
import android.content.pm.ServiceInfo;
import android.net.Uri;
import android.os.IBinder;
import android.os.ParcelFileDescriptor;
import android.os.StatFs;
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
import java.security.DigestInputStream;
import java.security.MessageDigest;
import java.security.NoSuchAlgorithmException;
import java.util.zip.ZipEntry;
import java.util.zip.ZipInputStream;

/**
 * Builds a game on the phone from a ROM, in a process of its own kept up by
 * a notification: the C compiler downloaded once, the kit's build of the
 * game through libpocketnative.so, and the game's folder left as
 * games/.built-<title id> for the launcher to take in.
 */
public final class Builder extends Service {
    static {
        System.loadLibrary("pocketnative");
    }

    /** "blocked", "warned" or "fine", how many files at once, and why, a line each. */
    static native String judge();

    /** the error, or null when it built. */
    private static native String build(String[] paths, int jobs, Builder listener);

    static final String LLVM = "18.1.8";
    private static final String LLVM_URL = "https://github.com/whovian64/pocket-native/releases/download/llvm-" + LLVM + "/llvm-" + LLVM + "-android.zip";
    /** the zip's SHA-256, it being a program the app runs. */
    private static final String LLVM_SHA256 = "081ace64ec1d34f510e39cac291d2a42f6bfe98e775d0bff76002d3d3b876614";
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
        if (busy || intent == null || intent.getData() == null) {
            return START_NOT_STICKY;
        }
        busy = true;
        NotificationManager manager = getSystemService(NotificationManager.class);
        manager.createNotificationChannel(new NotificationChannel(CHANNEL, "Building games", NotificationManager.IMPORTANCE_LOW));
        String name = intent.getStringExtra("name");
        PendingIntent open = PendingIntent.getActivity(this, 0, new Intent(this, Launcher.class), PendingIntent.FLAG_IMMUTABLE);
        shown = new Notification.Builder(this, CHANNEL)
                .setSmallIcon(android.R.drawable.stat_sys_download)
                .setContentTitle("Building " + name)
                .setContentIntent(open)
                .setOngoing(true)
                .setOnlyAlertOnce(true);
        startForeground(SHOWN, shown.build(), ServiceInfo.FOREGROUND_SERVICE_TYPE_DATA_SYNC);
        Uri rom = intent.getData();
        String keys = intent.getStringExtra("keys");
        int jobs = intent.getIntExtra("jobs", 1);
        File games = new File(intent.getStringExtra("games"));
        new Thread(() -> {
            String error = run(rom, name, keys, jobs, games);
            shown.setOngoing(false).setProgress(0, 0, false).setSmallIcon(android.R.drawable.stat_sys_download_done)
                    .setContentTitle(error == null ? "Built " + name : "Could not build " + name)
                    .setContentText(error == null ? "Open Pocket Native to play it" : error)
                    .setStyle(new Notification.BigTextStyle().bigText(error == null ? "Open Pocket Native to play it" : error + "\nThe build's log is build.log beside the games."));
            stopForeground(STOP_FOREGROUND_DETACH);
            manager.notify(SHOWN, shown.build());
            busy = false;
            stopSelf();
        }).start();
        return START_NOT_STICKY;
    }

    private String run(Uri rom, String name, String keys, int jobs, File games) {
        File work = new File(getNoBackupFilesDir(), "build");
        File out = new File(games, ".building");
        try {
            Launcher.deleteAll(work);
            Launcher.deleteAll(out);
            if (!work.mkdirs() || !out.mkdirs()) {
                return "could not make the folders to build in";
            }
            log = new FileWriter(new File(games, "build.log"));
            File tools = toolchain();
            try (ParcelFileDescriptor fd = getContentResolver().openFileDescriptor(rom, "r")) {
                if (fd == null) {
                    return "could not open the game";
                }
                // the C and what it compiles to, and the game decrypted
                // when it is encrypted, besides the game copied
                long size = fd.getStatSize();
                long needed = size + (3L << 30);
                if (new StatFs(work.getPath()).getAvailableBytes() < needed || new StatFs(out.getPath()).getAvailableBytes() < size) {
                    return "not enough free storage, building it needs " + (needed + size) / (1 << 30) + " GB";
                }
                // the build reads the game through its descriptor, by a name
                // that keeps its kind
                String kind = name.contains(".") ? name.substring(name.lastIndexOf('.')).toLowerCase() : ".3ds";
                File game = new File(work, "game" + kind);
                Os.symlink("/proc/self/fd/" + fd.getFd(), game.getPath());
                String[] paths = {game.getPath(), out.getPath(), getFilesDir().getPath(), new File(work, "kit").getPath(), keys == null ? "" : keys, tools.getPath()};
                String error = build(paths, jobs, this);
                if (error != null) {
                    note(error);
                    return error;
                }
            }
            File[] built = new File(out, "Pocket Native/pocket-native/games").listFiles();
            if (built == null || built.length != 1) {
                return "the build left no game";
            }
            File settled = new File(games, ".built-" + built[0].getName());
            Launcher.deleteAll(settled);
            if (!built[0].renameTo(settled)) {
                return "could not move the game into place";
            }
            return null;
        } catch (IOException | ErrnoException error) {
            note(error.toString());
            return error.getMessage();
        } finally {
            Launcher.deleteAll(out);
            Launcher.deleteAll(work);
            try {
                if (log != null) {
                    log.close();
                }
            } catch (IOException ignored) {
            }
        }
    }

    /** the compiler, downloaded and checked the first time. */
    private File toolchain() throws IOException, ErrnoException {
        File dir = new File(getFilesDir(), "llvm-" + LLVM);
        if (new File(dir, "bin/llvm").isFile()) {
            return dir;
        }
        File part = new File(getFilesDir(), "llvm.part");
        Launcher.deleteAll(part);
        note("== downloading the C compiler, LLVM " + LLVM + ", once");
        shown.setContentText("Downloading the C compiler, once");
        getSystemService(NotificationManager.class).notify(SHOWN, shown.build());
        MessageDigest digest;
        try {
            digest = MessageDigest.getInstance("SHA-256");
        } catch (NoSuchAlgorithmException error) {
            throw new IOException(error);
        }
        // the zip put in the app's folder by hand, else downloaded
        File given = new File(getExternalFilesDir(null), "llvm-" + LLVM + "-android.zip");
        HttpURLConnection connection = given.isFile() ? null : (HttpURLConnection) new URL(LLVM_URL).openConnection();
        try (InputStream raw = new DigestInputStream(new BufferedInputStream(connection == null ? new java.io.FileInputStream(given) : connection.getInputStream()), digest);
             ZipInputStream zip = new ZipInputStream(raw)) {
            String root = part.getCanonicalPath() + File.separator;
            byte[] buffer = new byte[1 << 16];
            ZipEntry entry;
            while ((entry = zip.getNextEntry()) != null) {
                File to = new File(part, entry.getName());
                if (!to.getCanonicalPath().startsWith(root)) {
                    throw new IOException("the compiler's zip names a file outside it");
                }
                if (entry.isDirectory()) {
                    to.mkdirs();
                    continue;
                }
                to.getParentFile().mkdirs();
                try (OutputStream file = new FileOutputStream(to)) {
                    int read;
                    while ((read = zip.read(buffer)) > 0) {
                        file.write(buffer, 0, read);
                    }
                }
                // Android loads code only from files that can't be written
                to.setReadOnly();
            }
            while (raw.read(buffer) > 0) {
                // the rest of the download, for its digest
            }
        } finally {
            if (connection != null) {
                connection.disconnect();
            }
        }
        StringBuilder hex = new StringBuilder();
        for (byte b : digest.digest()) {
            hex.append(String.format("%02x", b));
        }
        if (!hex.toString().equals(LLVM_SHA256)) {
            Launcher.deleteAll(part);
            throw new IOException("the compiler downloaded isn't the one this app expects");
        }
        for (String alias : new String[] {"clang", "ld.lld", "llvm-strip"}) {
            Os.symlink("llvm", new File(part, "bin/" + alias).getPath());
        }
        if (!part.renameTo(dir)) {
            throw new IOException("could not put the compiler in place");
        }
        return dir;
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
        show("Compiling, " + done + " of " + total + " files", done, total);
    }

    private void show(String text, int done, int total) {
        long now = System.currentTimeMillis();
        if (shown == null || (now - lastShown < 1000 && done != total)) {
            return;
        }
        lastShown = now;
        shown.setContentText(text).setProgress(total, done, total == 0);
        getSystemService(NotificationManager.class).notify(SHOWN, shown.build());
    }

    /** a file the build needs, the system font and the Mii placeholder; null when it can't be had. */
    byte[] fetch(String url) {
        try {
            HttpURLConnection connection = (HttpURLConnection) new URL(url).openConnection();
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
