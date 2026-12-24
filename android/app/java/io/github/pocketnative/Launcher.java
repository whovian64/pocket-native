package io.github.pocketnative;

import android.app.Activity;
import android.app.ActivityManager;
import android.app.ActivityOptions;
import android.app.AlertDialog;
import android.app.PendingIntent;
import android.content.Context;
import android.content.Intent;
import android.content.SharedPreferences;
import android.content.pm.ActivityInfo;
import android.content.res.Configuration;
import android.content.pm.PackageInstaller;
import android.content.pm.ShortcutInfo;
import android.content.pm.ShortcutManager;
import android.database.Cursor;
import android.graphics.Bitmap;
import android.graphics.BitmapFactory;
import android.graphics.Color;
import android.graphics.drawable.BitmapDrawable;
import android.graphics.drawable.ColorDrawable;
import android.graphics.drawable.Icon;
import android.graphics.drawable.StateListDrawable;
import android.hardware.display.DisplayManager;
import android.net.Uri;
import android.opengl.EGL14;
import android.opengl.EGLConfig;
import android.opengl.EGLContext;
import android.opengl.EGLDisplay;
import android.opengl.EGLSurface;
import android.opengl.GLES20;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.os.ParcelFileDescriptor;
import android.os.ResultReceiver;
import android.os.Environment;
import android.provider.DocumentsContract;
import android.provider.OpenableColumns;
import android.util.TypedValue;
import android.view.Display;
import android.view.Gravity;
import android.view.View;
import android.view.ViewGroup;
import android.widget.BaseAdapter;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.ImageView;
import android.widget.LinearLayout;
import android.widget.ListView;
import android.widget.FrameLayout;
import android.widget.ProgressBar;
import android.widget.ScrollView;
import android.widget.TextView;
import android.widget.Toast;
import java.io.File;
import java.io.FileInputStream;
import java.io.FileOutputStream;
import java.io.IOException;
import java.io.InputStream;
import java.io.OutputStream;
import java.io.RandomAccessFile;
import java.net.HttpURLConnection;
import java.net.URL;
import java.nio.charset.StandardCharsets;
import java.util.ArrayList;
import java.util.Collections;
import java.util.HashMap;
import java.util.HashSet;
import java.util.List;
import java.util.Map;
import java.util.Set;
import java.util.zip.ZipEntry;
import java.util.zip.ZipInputStream;
import org.json.JSONArray;
import org.json.JSONObject;

/**
 * Pocket Native's launcher: Games, Build for building one on the phone, and
 * Settings. A game plays in Game, in a process of its own.
 *
 * Each storage's folder is laid out as Folders names it. A game's code goes in
 * code/ in the app's own storage, read only, where Android lets an app load
 * code from.
 */
public final class Launcher extends Activity {
    private static final int GREY = 0xFF3A3A3A;
    private static final int BLUE = 0xFF2F6FE0;
    private static final int LIGHT_BLUE = 0xFF5A8FF0;
    private static final int ADD_FOLDER = 1;
    private static final int ADD_PACK = 2;
    private static final int BUILD_FOLDER = 3;
    private static final int PICK_KEYS = 4;
    private static final int EXPORT_FOLDER = 5;
    private static final int IMPORT_CHEATS = 6;
    private static final int IMPORT_DRIVER = 7;
    private static final int IMPORT_TEXTURES = 8;
    private static final int IMPORT_SAVE = 9;
    private static final int IMPORT_MOD = 10;
    private static final int IMPORT_AMIIBO = 11;
    private static final int IMPORT_FILTERS = 12;
    /** a shortcut's intent: the game in the "game" extra, played at once. */
    private static final String PLAY_GAME = "io.github.pocketnative.PLAY";
    private static final String RELEASES = "https://api.github.com/repos/whovian64/pocket-native/releases/latest";
    /** the bar's pages. */
    private static final int GAMES = 0, BUILD = 1, SETTINGS = 2;

    private final List<File> games = new ArrayList<>();
    private GameList list;
    private TextView empty;
    private int tab = GAMES;
    private Button[] tabs;
    /** in the bar while a newer release is out. */
    private Button updateBar;
    /** that release's version, found as the launcher opened. */
    private String updateOut;
    /** the game list, and a game's page in its place while one is open. */
    private View gamesPage;
    private ScrollView gamePage, settingsPage;
    /** the game whose page is open, and which of its pages, null for its first. */
    private File shownGame;
    private String gamePart;
    /** the settings category open, null for the list of them. */
    private String category;

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        // with a second screen built in, the sensor is in the other half
        if (getSystemService(DisplayManager.class).getDisplays(DisplayManager.DISPLAY_CATEGORY_PRESENTATION).length > 0) {
            setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE);
        }
        unpackProfiles();
        LinearLayout root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setBackgroundColor(Color.BLACK);
        root.setFitsSystemWindows(true);

        LinearLayout bar = new LinearLayout(this);
        bar.setOrientation(LinearLayout.HORIZONTAL);
        bar.setPadding(dp(8), dp(8), dp(8), dp(8));
        tabs = new Button[] {
            button("Games", v -> {
                shownGame = null;
                showTab(GAMES);
                refresh();
            }),
            button("Build", v -> buildGames()),
            button("Settings", v -> showSettings(null)),
        };
        for (Button button : tabs) {
            bar.addView(button, weight());
        }
        updateBar = button("Update", v -> update());
        updateBar.setBackground(highlight(BLUE, LIGHT_BLUE));
        updateBar.setVisibility(View.GONE);
        bar.addView(updateBar, weight());
        root.addView(bar, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));

        FrameLayout body = new FrameLayout(this);
        LinearLayout page = new LinearLayout(this);
        page.setOrientation(LinearLayout.VERTICAL);
        gamesPage = page;
        body.addView(page);
        gamePage = new ScrollView(this);
        body.addView(gamePage);
        buildPage = new ScrollView(this);
        body.addView(buildPage);
        settingsPage = new ScrollView(this);
        body.addView(settingsPage);
        root.addView(body, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));

        empty = new TextView(this);
        empty.setTextColor(0xFFBBBBBB);
        empty.setTextSize(TypedValue.COMPLEX_UNIT_SP, 16);
        empty.setPadding(dp(16), dp(24), dp(16), dp(16));
        page.addView(empty);

        ListView view = new ListView(this);
        view.setDivider(new ColorDrawable(0xFF202020));
        view.setDividerHeight(1);
        view.setSelector(highlight(Color.TRANSPARENT));
        list = new GameList();
        view.addFooterView(addRow(), null, true);
        view.setAdapter(list);
        view.setOnItemClickListener((parent, row, position, id) -> {
            if (position < games.size()) {
                play(games.get(position));
            } else {
                addGame();
            }
        });
        view.setOnItemLongClickListener((parent, row, position, id) -> {
            if (position >= games.size() || downloadPlay(games.get(position))) {
                return false;
            }
            showGame(games.get(position), null);
            return true;
        });
        page.addView(view, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));
        setContentView(root);
        showTab(GAMES);
        refresh();
        Intent shortcut = getIntent();
        laidOut(() -> playShortcut(shortcut));
        lookForUpdate();
    }

    /** a bar's page shown, the others hidden, its button lit. */
    private void showTab(int which) {
        tab = which;
        for (int i = 0; i < tabs.length; i++) {
            tabs[i].setSelected(i == which);
        }
        gamesPage.setVisibility(which == GAMES && shownGame == null ? View.VISIBLE : View.GONE);
        gamePage.setVisibility(which == GAMES && shownGame != null ? View.VISIBLE : View.GONE);
        buildPage.setVisibility(which == BUILD ? View.VISIBLE : View.GONE);
        settingsPage.setVisibility(which == SETTINGS ? View.VISIBLE : View.GONE);
    }

    /** the list's last row, Add game, laid out as a game's. */
    private View addRow() {
        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setPadding(dp(12), dp(8), dp(12), dp(8));
        row.setMinimumHeight(dp(64));
        TextView plus = new TextView(this);
        plus.setText("+");
        plus.setGravity(Gravity.CENTER);
        plus.setTextColor(Color.WHITE);
        plus.setTextSize(TypedValue.COMPLEX_UNIT_SP, 26);
        plus.setBackgroundColor(GREY);
        row.addView(plus, new LinearLayout.LayoutParams(dp(48), dp(48)));
        TextView text = new TextView(this);
        text.setText("Add game");
        text.setTextColor(Color.WHITE);
        text.setTextSize(TypedValue.COMPLEX_UNIT_SP, 18);
        text.setPadding(dp(16), 0, 0, 0);
        row.addView(text);
        return row;
    }

    /** a game from a shortcut on the home screen, its folder in the extra. */
    private void playShortcut(Intent intent) {
        String game = intent.getStringExtra("game");
        if (PLAY_GAME.equals(intent.getAction()) && game != null) {
            setIntent(new Intent());
            // a game moved since the shortcut was made, found by its title id
            for (File volume : here(new File(game)) ? new ArrayList<File>() : volumes()) {
                File moved = Folders.game(volume, new File(game).getName());
                if (here(moved)) {
                    game = moved.getPath();
                    break;
                }
            }
            if (here(new File(game)) && intent.getBooleanExtra("again", false)) {
                playAgain(new File(game));
            } else if (here(new File(game))) {
                play(new File(game));
            } else {
                Toast.makeText(this, "That game is not here any more", Toast.LENGTH_LONG).show();
            }
        }
    }

    /** a game's shortcut, its icon and name, for the home screen. */
    private ShortcutInfo shortcut(File folder) {
        Bitmap icon = BitmapFactory.decodeFile(new File(folder, "icon.png").getPath());
        Intent intent = new Intent(PLAY_GAME).setClass(this, Launcher.class).putExtra("game", folder.getAbsolutePath());
        ShortcutInfo.Builder builder = new ShortcutInfo.Builder(this, folder.getName()).setShortLabel(name(folder)).setIntent(intent);
        if (icon != null) {
            builder.setIcon(Icon.createWithBitmap(Bitmap.createScaledBitmap(icon, 192, 192, false)));
        }
        return builder.build();
    }

    /** asks the home screen, Cocoon or any other, to put a game on it. */
    private void pin(File folder) {
        ShortcutManager shortcuts = getSystemService(ShortcutManager.class);
        if (shortcuts == null || !shortcuts.isRequestPinShortcutSupported()) {
            Toast.makeText(this, "This home screen does not take shortcuts", Toast.LENGTH_LONG).show();
            return;
        }
        shortcuts.requestPinShortcut(shortcut(folder), null);
    }

    private int dp(int value) {
        return (int) TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, value, getResources().getDisplayMetrics());
    }

    /** an equal share of a row, a button's height. */
    private LinearLayout.LayoutParams weight() {
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(0, dp(48), 1);
        params.setMargins(dp(3), 0, dp(3), 0);
        return params;
    }

    /** blue when pressed or picked with a pad, the colour given otherwise. */
    private static StateListDrawable highlight(int normal) {
        return highlight(normal, BLUE);
    }

    private static StateListDrawable highlight(int normal, int lit) {
        StateListDrawable states = new StateListDrawable();
        states.addState(new int[] {android.R.attr.state_pressed}, new ColorDrawable(lit));
        states.addState(new int[] {android.R.attr.state_focused}, new ColorDrawable(lit));
        states.addState(new int[] {android.R.attr.state_selected}, new ColorDrawable(lit));
        states.addState(new int[] {}, new ColorDrawable(normal));
        return states;
    }

    private Button button(String label, View.OnClickListener action) {
        Button button = new Button(this);
        button.setText(label);
        button.setAllCaps(false);
        button.setTextColor(Color.WHITE);
        // on one line, the text smaller where the button is narrow
        button.setMaxLines(1);
        button.setPadding(dp(4), 0, dp(4), 0);
        button.setAutoSizeTextTypeUniformWithConfiguration(9, 16, 1, TypedValue.COMPLEX_UNIT_SP);
        button.setBackground(highlight(GREY));
        button.setOnClickListener(action);
        return button;
    }

    // ---- the games

    /**
     * the folders games are in on each storage volume, the one with the most
     * room first, which new games go on. once the app may manage all files,
     * PocketNative comes before the app's own on the same volume.
     */
    private List<File> volumes() {
        List<File> found = new ArrayList<>(), own = new ArrayList<>();
        if (Environment.isExternalStorageManager()) {
            for (android.os.storage.StorageVolume volume : getSystemService(android.os.storage.StorageManager.class).getStorageVolumes()) {
                File dir = pocketNative(volume);
                if (dir != null && dir.canWrite()) {
                    found.add(dir);
                }
            }
            if (!found.isEmpty() && !prefs().getBoolean("pocket_native_folder", false)) {
                prefs().edit().putBoolean("pocket_native_folder", true).apply();
            }
        }
        for (File dir : getExternalFilesDirs(null)) {
            if (dir != null && Environment.MEDIA_MOUNTED.equals(Environment.getExternalStorageState(dir))) {
                own.add(dir);
            }
        }
        Collections.sort(found, (a, b) -> Long.compare(b.getUsableSpace(), a.getUsableSpace()));
        Collections.sort(own, (a, b) -> Long.compare(b.getUsableSpace(), a.getUsableSpace()));
        // the storage picked for new games first in each, by default the roomiest
        String chosen = prefs().getString("games_on", "");
        java.util.Comparator<File> picked = (a, b) -> Boolean.compare(!chosen.equals(volumeOf(a)), !chosen.equals(volumeOf(b)));
        found.sort(picked);
        own.sort(picked);
        found.addAll(own);
        return found;
    }

    /** which storage a folder is on, as games_on names it. */
    private String volumeOf(File dir) {
        android.os.storage.StorageVolume volume = getSystemService(android.os.storage.StorageManager.class).getStorageVolume(dir);
        return volume == null ? "" : volume.isPrimary() ? "primary" : String.valueOf(volume.getUuid());
    }

    /** a volume's PocketNative folder, made if it isn't there, or null where it can't be. */
    private static File pocketNative(android.os.storage.StorageVolume volume) {
        File root = volume == null ? null : volume.getDirectory();
        if (root == null || !Environment.MEDIA_MOUNTED.equals(volume.getState())) {
            return null;
        }
        File dir = new File(root, "PocketNative");
        if (dir.mkdirs()) {
            try {
                // the games' icons kept out of the gallery
                new File(dir, ".nomedia").createNewFile();
            } catch (IOException ignored) {
            }
        }
        return dir.isDirectory() ? dir : null;
    }

    /** what a game's build puts in its folder, replaced when it is added again: the rest stays. */
    private static final String[] REGIONS = {"eur-english", "eur-french", "eur-german", "eur-italian", "eur-spanish", "eur-dutch", "eur-portuguese",
        "eur-russian", "jpn-japanese", "usa-english", "usa-french", "usa-spanish", "usa-portuguese"};
    private static final List<String> GAME_FILES = new ArrayList<>(java.util.Arrays.asList("sysdata", "vertex", "name.txt", "icon.png", "built.txt",
        "banner.bin", "banner.cgfx", "banner.bcwav", "banner.wav"));
    static {
        for (String region : REGIONS) {
            GAME_FILES.add("banner." + region + ".cgfx");
        }
    }

    /** set while games move, so none starts from a folder half moved. */
    private static volatile boolean moving;

    /**
     * the games in the app's own folders moved into the PocketNative folder
     * on the same storage, each copied whole before the old one goes. one
     * there already, added again since, takes the old one's saves where it
     * has none of its own.
     */
    private String moveGames(Progress progress) throws IOException {
        synchronized (INCOMING) {
            moving = true;
            try {
                layOut();
                List<File> volumes = volumes();
                if (volumes.isEmpty() || !"PocketNative".equals(volumes.get(0).getName())) {
                    throw new IOException("there's no PocketNative folder to move them to");
                }
                int moved = 0, kept = 0;
                for (File volume : getExternalFilesDirs(null)) {
                    if (volume == null) {
                        continue;
                    }
                    // the same card or storage the game is on, where there's one
                    File same = pocketNative(getSystemService(android.os.storage.StorageManager.class).getStorageVolume(volume));
                    File to = same != null && same.canWrite() ? same : volumes.get(0);
                    // the games here, and the ones a move cut short
                    java.util.Set<String> ids = new java.util.TreeSet<>();
                    File[] folders = Folders.games(volume).listFiles();
                    for (File folder : folders == null ? new File[0] : folders) {
                        if (!folder.getName().startsWith(".") && here(folder)) {
                            ids.add(folder.getName());
                        }
                    }
                    String[] journals = to.list((dir, name) -> name.startsWith(".moved-"));
                    for (String journal : journals == null ? new String[0] : journals) {
                        if (movedFrom(new File(to, journal), volume) != null) {
                            ids.add(journal.substring(".moved-".length()));
                        }
                    }
                    for (String id : ids) {
                        if (moveGame(volume, to, id, progress)) {
                            moved++;
                        } else {
                            kept++;
                        }
                    }
                }
                String said = moved == 0 ? "No games to move" : moved == 1 ? "Moved a game" : "Moved " + moved + " games";
                return kept == 0 ? said : said + ", " + kept + " left where they were, played in both places";
            } finally {
                moving = false;
            }
        }
    }

    /** a game's parts on a root, what playing made, its ROM, and its build last, the one that lists it. */
    private static File[] parts(File root, String id) {
        File[] played = Folders.played(root, id);
        File[] all = java.util.Arrays.copyOf(played, played.length + 4);
        all[played.length] = Folders.update(root, id);
        all[played.length + 1] = Folders.dlc(root, id);
        all[played.length + 2] = Folders.rom(root, id);
        all[played.length + 3] = Folders.game(root, id);
        return all;
    }

    /**
     * a game's parts moved from one root to another, each named in the journal
     * .moved-<id> before it goes in, the old ones gone once all are there.
     * false where the other root has parts of its own.
     */
    private static boolean moveGame(File from, File to, String id, Progress progress) throws IOException {
        File journal = new File(to, ".moved-" + id);
        List<String> placed = movedFrom(journal, from);
        if (placed == null && journal.exists()) {
            return false;
        }
        placed = placed == null ? new ArrayList<>() : placed;
        File[] there = parts(from, id), here = parts(to, id);
        int rom = here.length - 2, build = here.length - 1;
        if (!placed.contains("-")) {
            boolean added = here[build].exists() && !placed.contains(inside(to, here[build]));
            for (int i = 0; i < here.length; i++) {
                if (there[i].exists() && here[i].exists() && !placed.contains(inside(to, here[i])) && !(added && i >= rom)
                        && !(there[i].isFile() && here[i].isFile() && Folders.same(there[i], here[i]))) {
                    return false;
                }
            }
            for (int i = 0; i < here.length; i++) {
                String name = inside(to, here[i]);
                if (!there[i].exists() || here[i].exists() && !placed.contains(name)) {
                    continue;
                }
                if (!placed.contains(name)) {
                    journal(journal, from, name);
                    placed.add(name);
                }
                here[i].getParentFile().mkdirs();
                // copied whole first; one placed before the move was cut short
                // copied again, the old one maybe played since
                if (here[i].exists() || !there[i].renameTo(here[i])) {
                    File part = new File(to, ".moving");
                    place(there[i], part, progress);
                    deleteAll(here[i]);
                    if (!part.renameTo(here[i])) {
                        throw new IOException("could not put " + id + "'s " + name + " in place");
                    }
                }
            }
            journal(journal, from, "-");
        }
        // the build first, the old one gone from the list at once
        for (int i = there.length - 1; i >= 0; i--) {
            deleteAll(there[i]);
        }
        journal.delete();
        return true;
    }

    /** a part's path in its root. */
    private static String inside(File root, File part) {
        return part.getPath().substring(root.getPath().length() + 1);
    }

    /** what a journal says was moved in from a root, "-" once all was; null where it isn't that root's. */
    private static List<String> movedFrom(File journal, File from) {
        if (journal.isFile() && journal.length() == 0) {
            return new ArrayList<>();
        }
        try {
            List<String> lines = java.util.Arrays.asList(new String(readAll(journal), StandardCharsets.UTF_8).split("\n"));
            return lines.get(0).equals(from.getAbsolutePath()) ? new ArrayList<>(lines.subList(1, lines.size())) : null;
        } catch (IOException error) {
            return null;
        }
    }

    /** a line on a journal, the root it moves from first, on the storage before what it names moves. */
    private static void journal(File journal, File from, String line) throws IOException {
        boolean first = journal.length() == 0;
        try (FileOutputStream out = new FileOutputStream(journal, true)) {
            out.write(((first ? from.getAbsolutePath() + "\n" : "") + line + "\n").getBytes(StandardCharsets.UTF_8));
            out.getFD().sync();
        }
    }

    /** from copied whole to part, made empty first, part gone again if it fails. */
    private static void place(File from, File part, Progress progress) throws IOException {
        deleteAll(part);
        try {
            copyTree(from, part, progress);
        } catch (IOException error) {
            deleteAll(part);
            throw error;
        }
    }

    private static void copyTree(File from, File to, Progress progress) throws IOException {
        if (!from.isDirectory()) {
            try (InputStream in = new FileInputStream(from)) {
                copy(in, to, from.getName(), from.length(), progress);
            }
            return;
        }
        if (!to.isDirectory() && !to.mkdirs()) {
            throw new IOException("could not make " + to);
        }
        File[] inside = from.listFiles();
        if (inside == null) {
            throw new IOException("could not read " + from);
        }
        for (File child : inside) {
            copyTree(child, new File(to, child.getName()), progress);
        }
    }

    /** Download Play's folder among the games, the children it hands out in it. */
    static final String DOWNLOAD_PLAY = "download-play";

    /** Download Play's folder: a host hands a game to one with none, as a 3DS does. */
    private static boolean downloadPlay(File folder) {
        return DOWNLOAD_PLAY.equals(folder.getName());
    }

    private File codeFor(String id) {
        return new File(new File(getFilesDir(), "code"), id + ".so");
    }

    /** deletes a game's code and what the engine has beside it, but for the files of these endings. */
    private void dropCode(String id, String... kept) {
        File[] files = codeFor(id).getParentFile().listFiles((folder, name) -> name.startsWith(id + ".") && !java.util.Arrays.asList(kept).contains(name.substring(id.length())));
        for (File file : files == null ? new File[0] : files) {
            file.delete();
        }
    }

    /** whether a game is here: its build, and its ROM where Folders keeps it. */
    private static boolean here(File game) {
        File root = Folders.root(game);
        return root != null && game.isDirectory() && Folders.rom(root, game.getName()).isFile();
    }

    /** the storages laid out as 0.7.0 lays them out in this process. */
    private static final java.util.Set<String> laidOut = java.util.Collections.synchronizedSet(new java.util.HashSet<>());
    /** a thread lays them out, what waits for it in afterLaying. */
    private boolean laying;
    private final List<Runnable> afterLaying = new ArrayList<>();

    private boolean allLaidOut() {
        for (File root : volumes()) {
            if (!laidOut.contains(root.getAbsolutePath())) {
                return false;
            }
        }
        return true;
    }

    /** every storage's games from before 0.7.0 laid out anew, once a process, holding INCOMING. */
    private void layOut() {
        for (File root : volumes()) {
            if (laidOut.contains(root.getAbsolutePath())) {
                continue;
            }
            try {
                Folders.migrate(root);
            } catch (RuntimeException error) {
                android.util.Log.w("PocketNative", "layout: " + root, error);
            }
            laidOut.add(root.getAbsolutePath());
        }
    }

    /** then, once every storage is laid out anew: at once where they are, else after that's done off the UI thread. */
    private void laidOut(Runnable then) {
        if (!laying && allLaidOut()) {
            then.run();
            return;
        }
        afterLaying.add(then);
        if (laying) {
            return;
        }
        laying = true;
        new Thread(() -> {
            synchronized (INCOMING) {
                layOut();
            }
            runOnUiThread(() -> {
                laying = false;
                List<Runnable> waiting = new ArrayList<>(afterLaying);
                afterLaying.clear();
                // each asks again, for a storage that came meanwhile
                waiting.forEach(this::laidOut);
            });
        }, "layout").start();
    }

    private void refresh() {
        if (keysLabel != null) {
            keysLabel.setText(keysFile().isFile() ? "Console keys: added" : "Console keys: none, needed only for encrypted games");
        }
        // the list made once the games from before 0.7.0 are laid out anew
        if (laying || !allLaidOut()) {
            laidOut(this::refresh);
            return;
        }
        games.clear();
        for (File volume : volumes()) {
            File[] folders = Folders.games(volume).listFiles();
            if (folders == null) {
                continue;
            }
            for (File folder : folders) {
                // not one still coming in, or left half copied
                if (!folder.getName().startsWith(".") && here(folder)) {
                    games.add(folder);
                }
            }
        }
        Collections.sort(games, (a, b) -> name(a).compareToIgnoreCase(name(b)));
        empty.setText(!Environment.isExternalStorageManager() && prefs().getBoolean("pocket_native_folder", false)
                ? "Your games are in the PocketNative folder. To see them again, let Pocket Native manage all files: Settings, Games and storage, Keep games in a PocketNative folder."
                : "No games yet. Build makes one on this phone from your own ROM, Add game adds a folder or pack file that Pocket Native's kit built on a PC.");
        empty.setVisibility(games.isEmpty() ? View.VISIBLE : View.GONE);
        // Download Play, always there after the games, on the storage new games go on
        if (!volumes().isEmpty()) {
            File shown = Folders.game(volumes().get(0), DOWNLOAD_PLAY);
            shown.mkdirs();
            try (OutputStream out = new FileOutputStream(new File(shown, "name.txt"))) {
                out.write("Download Play\n".getBytes(StandardCharsets.UTF_8));
                games.add(shown);
            } catch (IOException ignored) {
                // no Download Play where nothing can be written
            }
        }
        list.notifyDataSetChanged();
        // the games as the app's shortcuts too, for launchers that list them
        ShortcutManager shortcuts = getSystemService(ShortcutManager.class);
        if (shortcuts != null) {
            List<ShortcutInfo> each = new ArrayList<>();
            for (File folder : games.subList(0, Math.min(games.size(), shortcuts.getMaxShortcutCountPerActivity()))) {
                each.add(shortcut(folder));
            }
            try {
                shortcuts.setDynamicShortcuts(each);
            } catch (RuntimeException ignored) {
                // over the rate limit, the ones before stay
            }
        }
    }

    /** the game's name: its profile's, or the one its banner gives. */
    private String name(File folder) {
        String id = folder.getName();
        File profile = new File(new File(new File(getFilesDir(), "titles"), id), "profile.toml");
        try {
            for (String line : new String(readAll(profile), StandardCharsets.UTF_8).split("\n")) {
                if (line.startsWith("name = \"") && line.trim().endsWith("\"")) {
                    return line.trim().substring(8, line.trim().length() - 1);
                }
            }
        } catch (IOException ignored) {
        }
        try {
            return new String(readAll(new File(folder, "name.txt")), StandardCharsets.UTF_8).trim();
        } catch (IOException ignored) {
            return id;
        }
    }

    private static byte[] readAll(File file) throws IOException {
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
            return bytes;
        }
    }

    private final class GameList extends BaseAdapter {
        @Override
        public int getCount() {
            return games.size();
        }

        @Override
        public Object getItem(int position) {
            return games.get(position);
        }

        @Override
        public long getItemId(int position) {
            return position;
        }

        @Override
        public View getView(int position, View reused, ViewGroup parent) {
            File folder = games.get(position);
            LinearLayout row = new LinearLayout(Launcher.this);
            row.setOrientation(LinearLayout.HORIZONTAL);
            row.setGravity(Gravity.CENTER_VERTICAL);
            row.setPadding(dp(12), dp(8), dp(12), dp(8));
            row.setMinimumHeight(dp(64));
            ImageView icon = new ImageView(Launcher.this);
            Bitmap bitmap = BitmapFactory.decodeFile(new File(folder, "icon.png").getPath());
            if (bitmap != null) {
                icon.setImageBitmap(bitmap);
            }
            row.addView(icon, new LinearLayout.LayoutParams(dp(48), dp(48)));
            TextView text = new TextView(Launcher.this);
            text.setText(name(folder));
            text.setTextColor(Color.WHITE);
            text.setTextSize(TypedValue.COMPLEX_UNIT_SP, 18);
            text.setPadding(dp(16), 0, 0, 0);
            row.addView(text);
            return row;
        }
    }

    /**
     * a game: the one held in the background brought back, another started
     * once that one is ended, after asking.
     */
    private void play(File folder) {
        if (laying || !allLaidOut()) {
            laidOut(() -> play(folder));
            return;
        }
        if (moving) {
            Toast.makeText(this, "Games are moving, it can start once they're done", Toast.LENGTH_LONG).show();
            return;
        }
        int pid = gameProcess();
        String running = null;
        try {
            running = pid == 0 ? null : new String(readAll(new File(getFilesDir(), "playing")), StandardCharsets.UTF_8).trim();
        } catch (IOException ignored) {
            // a game process that never said which game, ended below
        }
        if (pid == 0) {
            start(folder, true);
        } else if (folder.getAbsolutePath().equals(running)) {
            start(folder, false);
        } else {
            String other = running == null ? "Another game" : name(new File(running));
            new AlertDialog.Builder(this)
                    .setMessage(other + " is still running. End it and play " + name(folder) + "? Anything not saved in it is lost.")
                    .setPositiveButton("End it", (dialog, which) -> {
                        android.os.Process.killProcess(pid);
                        playAgain(folder);
                    })
                    .setNegativeButton("Cancel", null)
                    .show();
        }
    }

    /** the game process's id, 0 when none runs. */
    private int gameProcess() {
        String process = getPackageName() + ":game";
        for (ActivityManager.RunningAppProcessInfo info : getSystemService(ActivityManager.class).getRunningAppProcesses()) {
            if (process.equals(info.processName)) {
                return info.pid;
            }
        }
        return 0;
    }

    /**
     * the game in a task of its own on the main display, wherever the launcher
     * was opened: Cocoon opens apps on the Thor's bottom display.
     */
    private void start(File folder, boolean fresh) {
        Intent intent = new Intent(this, Game.class);
        intent.putExtra("game", folder.getAbsolutePath());
        intent.putExtra("root", Folders.root(folder).getAbsolutePath());
        intent.putExtra("orientation", prefs().getString("orientation", "auto"));
        intent.addFlags(Intent.FLAG_ACTIVITY_NEW_TASK | (fresh ? Intent.FLAG_ACTIVITY_CLEAR_TASK : 0));
        ActivityOptions options = ActivityOptions.makeBasic();
        options.setLaunchDisplayId(Display.DEFAULT_DISPLAY);
        startActivity(intent, options.toBundle());
    }

    /**
     * a game started fresh once the game process is gone, for Reset in its
     * menu and for one ended to play another: one started first would go
     * into the old process as it ends.
     */
    private void playAgain(File folder) {
        new Thread(() -> {
            for (int tries = 0; tries < 40 && gameProcess() != 0; tries++) {
                try {
                    Thread.sleep(50);
                } catch (InterruptedException ignored) {
                    return;
                }
            }
            runOnUiThread(() -> start(folder, true));
        }).start();
    }

    // ---- a game's page

    /** a game's page in the list's place: its first, or its "advanced", "buttons" or "cheats". */
    private void showGame(File game, String part) {
        int y = tab == GAMES && game.equals(shownGame) && java.util.Objects.equals(part, gamePart) ? gamePage.getScrollY() : 0;
        shownGame = game;
        gamePart = part;
        showTab(GAMES);
        LinearLayout page = page();
        if ("advanced".equals(part)) {
            advancedPage(page, game);
        } else if ("buttons".equals(part)) {
            buttonsPage(page, game);
        } else if ("cheats".equals(part)) {
            cheatsPage(page, game);
        } else {
            firstPage(page, game);
        }
        gamePage.removeAllViews();
        gamePage.addView(page);
        gamePage.post(() -> gamePage.scrollTo(0, y));
    }

    private void firstPage(LinearLayout page, File game) {
        page.addView(title(name(game), v -> {
            shownGame = null;
            showTab(GAMES);
            refresh();
        }));
        LinearLayout head = new LinearLayout(this);
        head.setOrientation(LinearLayout.HORIZONTAL);
        head.setGravity(Gravity.CENTER_VERTICAL);
        head.setPadding(dp(16), dp(8), dp(16), 0);
        ImageView icon = new ImageView(this);
        Bitmap bitmap = BitmapFactory.decodeFile(new File(game, "icon.png").getPath());
        if (bitmap != null) {
            // the 48 pixel icon twice its size, kept sharp
            BitmapDrawable drawable = new BitmapDrawable(getResources(), bitmap);
            drawable.setFilterBitmap(false);
            icon.setImageDrawable(drawable);
        }
        head.addView(icon, new LinearLayout.LayoutParams(dp(96), dp(96)));
        String with = builtWith(game);
        TextView about = text(game.getName() + "\n" + (with.isEmpty() ? "Built with a version not known" : "Built with Pocket Native " + with), 13, 0xFF999999);
        about.setPadding(dp(16), 0, 0, 0);
        head.addView(about);
        page.addView(head);
        page.addView(button("Play", v -> play(game)), across());

        page.addView(heading("Settings for this game"));
        String locked = locked(game);
        Toml file = locked == null ? readGame(game) : null;
        Toml profile = profile(game);
        if (file == null) {
            page.addView(help(locked != null ? locked : CANT));
        } else {
            for (Toml.Table option : profile == null ? new ArrayList<Toml.Table>() : profile.all("option")) {
                String name = words(option, "name", null);
                Toml.Entry values = option.entry("values");
                String[] labels = values != null && values.items != null && values.items.size() == 2 && values.items.get(0).text != null && values.items.get(1).text != null
                        ? new String[] {values.items.get(0).text, values.items.get(1).text} : new String[] {"Off", "On"};
                Toml.Entry set = file.get("options", name == null ? "" : name);
                Toml.Entry fallback = option.entry("default");
                boolean on = set != null ? "true".equals(set.raw) : fallback != null && "true".equals(fallback.raw);
                if (name != null) {
                    page.addView(choice(name, words(option, "help", ""), labels, on ? 1 : 0, true,
                            which -> setGame(game, change -> change.set("options", name, which == 1 ? "true" : "false"))));
                }
            }
            Toml.Table buttons = file.table("buttons");
            List<Cheats.Cheat> cheats = new ArrayList<>();
            try {
                cheats = cheats(game).list;
            } catch (IOException error) {
                // no row for them
            }
            int on = 0;
            for (Cheats.Cheat cheat : cheats) {
                on += cheat.enabled ? 1 : 0;
            }
            View line = new View(this);
            line.setBackgroundColor(0xFF202020);
            LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 1);
            params.setMargins(0, dp(16), 0, 0);
            page.addView(line, params);
            page.addView(row("Advanced settings", file.table("advanced") != null ? "Changed for this game" : "Speed hacks, and switches for games that don't run right",
                    v -> showGame(game, "advanced")));
            page.addView(row("Button mapping", buttons != null && !buttons.entries.isEmpty() ? "Changed for this game" : "As the controls set them", v -> showGame(game, "buttons")));
            if (!cheats.isEmpty()) {
                page.addView(row("Cheats", on + " of " + cheats.size() + " on", v -> showGame(game, "cheats")));
            }
        }
        page.addView(button("Import cheats", v -> {
            prefs().edit().putString("cheats_for", game.getPath()).apply();
            startActivityForResult(openable(), IMPORT_CHEATS);
        }), across());
        page.addView(help("A Citra or Azahar cheat file."));
        page.addView(button("Add cheats", v -> addCheats(game)), across());
        page.addView(help("Type or paste Gateway codes."));
        page.addView(button("Import amiibo", v -> {
            prefs().edit().putString("amiibo_for", game.getPath()).apply();
            startActivityForResult(openable().putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true), IMPORT_AMIIBO);
        }), across());
        page.addView(help("amiibo .bin dumps, for all games. Pick one in the game's menu."));
        page.addView(button("Import texture pack", v -> {
            if (gameProcess() != 0) {
                Toast.makeText(this, "Close the game first", Toast.LENGTH_LONG).show();
                return;
            }
            prefs().edit().putString("textures_for", game.getPath()).apply();
            startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE), IMPORT_TEXTURES);
        }), across());
        page.addView(help(textures(game).isDirectory() ? "A new one replaces the one this game has." : "A Citra or Azahar texture pack folder."));
        if (textures(game).isDirectory()) {
            page.addView(button("Remove texture pack", v -> new AlertDialog.Builder(this).setTitle("Remove the texture pack?")
                    .setPositiveButton("Remove", (picked, button) -> {
                        if (gameProcess() != 0) {
                            Toast.makeText(this, "Close the game first", Toast.LENGTH_LONG).show();
                            return;
                        }
                        deleteAll(textures(game));
                        showGame(game, gamePart);
                    })
                    .setNegativeButton("Cancel", null).show()), across());
        }
        File[] mods = mods(game).listFiles((java.io.FileFilter) folder -> folder.isDirectory() && !folder.getName().startsWith("."));
        if (mods != null) {
            java.util.Arrays.sort(mods);
            for (File mod : mods) {
                page.addView(row(mod.getName(), new File(mod, "off").exists() ? "Off" : "On", v -> modMenu(game, mod)));
            }
        }
        page.addView(button("Import mod", v -> {
            if (gameProcess() != 0) {
                Toast.makeText(this, "Close the game first", Toast.LENGTH_LONG).show();
                return;
            }
            prefs().edit().putString("mod_for", game.getPath()).apply();
            startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE), IMPORT_MOD);
        }), across());
        page.addView(help("A mod folder with a romfs folder, code.ips or code.bps inside."));
        page.addView(button("Import save", v -> {
            if (gameProcess() != 0) {
                Toast.makeText(this, "Close the game first", Toast.LENGTH_LONG).show();
                return;
            }
            new AlertDialog.Builder(this).setTitle("Replace the save?")
                    .setMessage("The save you pick replaces this game's save.")
                    .setPositiveButton("Pick a folder", (picked, button) -> {
                        prefs().edit().putString("save_for", game.getPath()).apply();
                        startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE), IMPORT_SAVE);
                    })
                    .setNegativeButton("Cancel", null).show();
        }), across());
        page.addView(help("A save folder from Checkpoint, JKSM or Citra."));
        page.addView(button("Add to the home screen", v -> pin(game)), across());
        page.addView(button("Copy to a handheld or another phone", v -> copyGame(game)), across());
        page.addView(button("Delete", v -> deleteGame(game)), across());
    }

    private void copyGame(File game) {
        if (gameProcess() != 0 || busyBuilding()) {
            Toast.makeText(this, gameProcess() != 0 ? "Close the game first, its saves go too" : "Wait for the build to finish", Toast.LENGTH_LONG).show();
            return;
        }
        new AlertDialog.Builder(this).setTitle("Copy to a handheld")
                .setMessage("Pick a folder: the handheld card's ports folder, in a card reader, or any folder to copy from later. A Pocket Native folder goes there as the kit makes it, with this game, its saves, and Pocket Native " + version() + " for handhelds. Another phone adds it with Add a game, A folder the kit built.")
                .setPositiveButton("Pick a folder", (picked, button) -> {
                    prefs().edit().putString("exporting", game.getPath()).apply();
                    startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE), EXPORT_FOLDER);
                })
                .setNegativeButton("Cancel", null).show();
    }

    private void deleteGame(File game) {
        if (gameProcess() != 0 || busyBuilding()) {
            Toast.makeText(this, gameProcess() != 0 ? "Close the game first, its saves go too" : "Wait for the build to finish", Toast.LENGTH_LONG).show();
            return;
        }
        new AlertDialog.Builder(this).setTitle("Delete " + name(game) + "?")
                .setMessage("The game and its saves go from this phone. To keep the saves, copy it to a handheld or a folder first.")
                .setPositiveButton("Delete", (picked, button) -> {
                    // its build first, gone from the list, then its ROM and what playing made
                    File root = Folders.root(game);
                    deleteAll(game);
                    deleteAll(Folders.rom(root, game.getName()));
                    deleteAll(Folders.update(root, game.getName()));
                    deleteAll(Folders.dlc(root, game.getName()));
                    dropCode(game.getName());
                    for (File part : Folders.played(root, game.getName())) {
                        deleteAll(part);
                    }
                    shownGame = null;
                    showTab(GAMES);
                    refresh();
                })
                .setNegativeButton("Cancel", null).show();
    }

    private static final String CANT = "Its settings file has something in it this page can't change safely. The menu in game changes them.";

    /**
     * the advanced settings the menu in game turns on and off: the name, the
     * key in the game's settings, what off and on show as, and what it does.
     */
    private static final String[][] TOGGLES = {
        {"Bottom screen skipping", "skip_bottom", "Off", "On", "Draws the bottom screen less often while it stands still. Try Off if it flickers, lags or goes black."},
        {"Speed hacks", "fast", "Off", "On", "Turns the ten speed hacks below on or off together. Off is the first thing to try when a game looks wrong."},
        {"Quick surface checks", "quick_checks", "Off", "On", "Checks pictures against memory at a few spots only. Try Off if old pictures or garbage stay after a scene change."},
        {"Half-precision color", "half_precision", "Off", "On", "Faster color math on the GPU. Try Off for banding, wrong colors or speckles."},
        {"Fast vertex math", "plain_math", "Off", "On", "Faster shape math. Try Off if shapes are missing, stretch into spikes or turn black."},
        {"Depth tiles on the GPU", "tile_copies", "Off", "On", "Moves depth between buffers on the GPU. Try Off if shadows, fog or outlines go wrong."},
        {"Clears on the GPU", "gpu_clears", "Off", "On", "Clears whole buffers on the GPU alone. Try Off for leftover pictures or black screens."},
        {"Vertex arrays on the GPU", "gpu_arrays", "Off", "On", "Keeps shapes in GPU memory. Try Off if shapes flicker or break apart."},
        {"Trust cached meshes", "trust_meshes", "Off", "On", "Reuses shapes for a few pictures without reading them again. Try Off if things flicker, lag or menus glitch."},
        {"Trust cached textures", "trust_textures", "Off", "On", "Reuses textures for a few pictures without reading them again. Try Off if a texture is late to change."},
        {"Small texture cache", "small_cache", "Off", "On", "Keeps a quarter of the textures, to save memory. Try Off if busy scenes stutter."},
        {"Hide scenery out of view", "cull", "Off", "On", "Skips big shapes that were not on screen a moment ago. Try Off if things pop in or flicker at the edges."},
        {"Renderer", "gpu_drawing", "Software", "GPU", "Software is far too slow to play, for telling apart whether a glitch is the GPU's."},
        {"Vertex shading", "gpu_vertices", "CPU", "GPU", "Where shapes are shaded. Try CPU if shapes are wrong, it is slower."},
        {"Display transfers", "gpu_transfers", "CPU", "GPU", "How pictures reach the screens. Try CPU for garbage, wrong colors or the wrong picture on a screen."},
        {"Drawn texture copies", "gpu_texture_copies", "Memory", "GPU", "Pictures a game draws and reuses as textures. Try Memory if it crashes or freezes, or for wrong reflections."},
        {"Drawn textures in place", "in_place", "Off", "On", "Reads those pictures without copying them. Try Off for upside-down or shifted effects."},
        {"Textures past a drawing", "past_drawing", "Off", "On", "Fills a texture bigger than its picture with the picture's edge. Try Off for streaks or missing glow."},
        {"Compressed textures", "etc1", "Off", "On", "Leaves compressed textures to the GPU. Try Off for blocky or wrongly colored textures."},
        {"Generic shaders", "generic_shaders", "Off", "On", "One program for every draw rather than one each. Slower to draw, but nothing new to build. Try On for hitches."},
        {"Generic lighting", "generic_lighting", "Off", "On", "The same for lit draws only, very slow on the R36S. Try On only for hitches when lights change."},
        {"Vertex ranges", "draw_ranges", "Off", "On", "Reads only the vertices a draw uses. Try Off if shapes are missing or broken."},
        {"GPU thread", "gpu_thread", "Off", "On", "Draws on a core of its own. Try Off for crashes or glitches that come and go, it is slower."},
        {"Real-time GPU", "realtime_gpu", "Off", "On", "Time goes on while the GPU draws, as on the console. Try On if the game runs too fast or its timing is off."},
        {"CPU", "recompiled", "Interpreter", "Recompiled", "The interpreter is far too slow to play, for telling apart a crash of the recompiled code."},
        {"Exact event timing", "exact_events", "Off", "On", "Runs the game's code up to each event's exact time. Try On for freezes or sound that stutters, it is a little slower."},
        {"Shader prewarm", "prewarm", "Off", "On", "Builds the shaders this game used before while it starts. Try Off if it will not start."},
        {"ROM read-ahead", "read_ahead", "Off", "On", "Reads the parts of the game it loaded last time ahead. Try Off if loading stalls."},
        {"Shader compiling", "background_shaders", "When needed", "Background", "Background builds new shaders with no pause, a stand-in drawn meanwhile. Try When needed for brief glitches."},
        {"Skip the right eye", "skip_right_eye", "Off", "On", "Leaves out the right eye's picture, which 2D never shows. Try Off if the top screen flickers or is wrong."},
        {"Draw only shown frames", "shown_only", "Off", "On", "Leaves out the frames the frame cap never shows, easing the GPU. Try Off if it stutters."},
        {"Compressed alpha textures", "etc1a4", "Off", "On", "Keeps see-through compressed textures compressed too. Try Off if a game runs slower than on 0.4.0."},
        {"New 3DS mode", "new3ds", "Off", "On", "Runs a game that has a New 3DS mode in it, with its extra memory and effects. Slower on most handhelds."},
        {"While shaders build", "stand_ins", "Leave out", "Stand-in", "Stand-in draws new things plainly at once while their shaders build, no pop-in. Leave out keeps frames faster."},
        {"New 3DS third core", "third_core", "Off", "On", "A New 3DS game's third core on a core of its own. Helps with 6 or more cores, a bit slower on 4: try both."},
        {"3DS second core", "second_core", "Off", "On", "A game's second core on a core of its own. About even for most games in tests, a few may gain: try it on a slow one."},
        {"Cap AA upscaling", "aa_cap", "Off", "On", "Faster at 2x and up in games with built-in anti-aliasing. Edges look a bit rougher."},
        {"Dynamic resolution", "dynamic_resolution", "Off", "On", "Lowers the resolution while the GPU can't keep up."},
        {"Shared shaders", "shared_shaders", "Off", "On", "Reuses shader parts on Mali GPUs, for less stutter. Turn off if graphics look wrong."},
    };
    private static final int FRAME_SKIP = -1, LANGUAGE = -2, REGION = -3;
    /** the groups the menu in game puts them in, by their place in TOGGLES. */
    private static final String[] GROUPS = {"Frames", "Speed hacks", "Graphics", "CPU", "Loading", "System"};
    private static final int[][] GROUPED = {
        {0, 29, 30, FRAME_SKIP},
        {1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11},
        {12, 13, 14, 15, 16, 17, 18, 31, 19, 20, 21, 22, 28, 33, 36, 37, 38},
        {23, 24, 34, 35},
        {25, 26, 27},
        {LANGUAGE, REGION, 32},
    };
    /** what Most compatible sets, as the menu's. */
    private static final String[][] COMPATIBLE = {
        {"skip_bottom", "false"}, {"skip_right_eye", "false"}, {"shown_only", "false"}, {"fast", "false"}, {"gpu_texture_copies", "false"},
        {"in_place", "false"}, {"past_drawing", "false"}, {"draw_ranges", "false"}, {"exact_events", "true"}, {"background_shaders", "false"},
        {"shared_shaders", "false"}, {"separable_shaders", "false"}, {"third_core", "false"}, {"second_core", "false"},
    };
    /** the languages and regions as the console numbers them. */
    private static final String[] LANGUAGES = {"Japanese", "English", "French", "German", "Italian", "Spanish", "Chinese (simplified)", "Korean", "Dutch", "Portuguese", "Russian", "Chinese (traditional)"};
    private static final String[] REGIONS_TOLD = {"Japan", "USA", "Europe", "Australia", "China", "Korea", "Taiwan"};

    /** the advanced settings a game starts with when nothing says otherwise, the engine's, some of which a small device's differ in. */
    private static java.util.Map<String, String> advancedDefaults(boolean strong) {
        java.util.Map<String, String> values = new java.util.HashMap<>();
        for (String key : new String[] {"skip_bottom", "quick_checks", "half_precision", "plain_math", "trust_meshes", "trust_textures", "small_cache"}) {
            values.put(key, String.valueOf(!strong));
        }
        values.put("stand_ins", String.valueOf(strong));
        for (String key : new String[] {"skip_right_eye", "fast", "tile_copies", "gpu_clears", "gpu_arrays", "cull", "gpu_drawing", "gpu_vertices", "gpu_transfers",
            "gpu_texture_copies", "in_place", "past_drawing", "etc1", "etc1a4", "draw_ranges", "gpu_thread", "recompiled", "prewarm", "read_ahead", "background_shaders", "dynamic_resolution", "shown_only"}) {
            values.put(key, "true");
        }
        for (String key : new String[] {"generic_shaders", "generic_lighting", "realtime_gpu", "exact_events", "shared_shaders", "separable_shaders", "new3ds", "third_core", "second_core", "aa_cap"}) {
            values.put(key, "false");
        }
        values.put("frame_skip", "3");
        return values;
    }

    private void advancedPage(LinearLayout page, File game) {
        page.addView(title("Advanced settings", v -> showGame(game, null)));
        page.addView(help(name(game) + ": switches for speed, and for games that don't run right. They take effect the next time it starts."));
        String locked = locked(game);
        Toml file = locked == null ? readGame(game) : null;
        Toml profile = profile(game);
        Boolean strong = strong();
        if (file == null || profile == null || strong == null || !plainAdvanced(profile.table("advanced"))) {
            page.addView(help(locked != null ? locked : file == null ? CANT : "They can't be shown here for this game. The menu in game changes them."));
            return;
        }
        // the game's own, else its profile's, else the defaults, as the engine takes them
        java.util.Map<String, String> values = advancedDefaults(strong);
        Toml.Table set = file.table("advanced") != null ? file.table("advanced") : profile.table("advanced");
        for (Toml.Entry entry : set == null ? new ArrayList<Toml.Entry>() : set.entries) {
            values.put(entry.key, entry.raw);
        }
        for (int group = 0; group < GROUPS.length; group++) {
            page.addView(heading(GROUPS[group]));
            for (int item : GROUPED[group]) {
                if (item == FRAME_SKIP) {
                    int skip = java.util.Arrays.asList("0", "1", "2", "3").indexOf(values.get("frame_skip"));
                    page.addView(choice("Frame skip", "The most pictures left out in a row while the game is behind waiting on the GPU. Off is smoother and slower.",
                            new String[] {"Off", "Up to 1", "Up to 2", "Up to 3"}, skip, true,
                            which -> setGame(game, change -> setAdvanced(change, profile, "frame_skip", String.valueOf(which)))));
                } else if (item == LANGUAGE || item == REGION) {
                    String key = item == LANGUAGE ? "language" : "region";
                    Toml.Entry told = file.get(null, key);
                    page.addView(pick(item == LANGUAGE ? "Language" : "Region",
                            item == LANGUAGE ? "The console language the game is told. Games without it pick one of their own." : "The console region the game is told. A game from another region may want its own.",
                            item == LANGUAGE ? LANGUAGES : REGIONS_TOLD, told != null ? Integer.parseInt(told.raw) : item == LANGUAGE ? 1 : -1,
                            which -> setGame(game, change -> change.set(null, key, String.valueOf(which)))));
                } else {
                    String[] toggle = TOGGLES[item];
                    page.addView(choice(toggle[0], toggle[4], new String[] {toggle[2], toggle[3]}, "true".equals(values.get(toggle[1])) ? 1 : 0, true,
                            which -> setGame(game, change -> setAdvanced(change, profile, toggle[1], which == 1 ? "true" : "false"))));
                }
            }
        }
        page.addView(button("Most compatible", v -> {
            setGame(game, change -> {
                for (String[] pair : COMPATIBLE) {
                    setAdvanced(change, profile, pair[0], pair[1]);
                }
            });
            showGame(game, "advanced");
        }), across());
        page.addView(help("Turns off every speed hack a game could trip over. If that helps, turn them back on one at a time."));
        page.addView(button("Reset to defaults", v -> {
            setGame(game, change -> change.removeTable("advanced"));
            showGame(game, "advanced");
        }), across());
        page.addView(help("Back to what this game starts with."));
    }

    /**
     * an advanced setting into a game's file. the first brings the rest the
     * game ran with, its profile's, which a table of the game's own would
     * otherwise hide, as the menu in game keeps them.
     */
    private static void setAdvanced(Toml file, Toml profile, String key, String raw) {
        if (file.table("advanced") == null) {
            file.addTable("advanced");
            Toml.Table from = profile.table("advanced");
            for (Toml.Entry entry : from == null ? new ArrayList<Toml.Entry>() : from.entries) {
                file.set("advanced", entry.key, entry.raw);
            }
        }
        file.set("advanced", key, raw);
    }

    /** the 3DS buttons a game's mapping names, and the handheld's that can press them. */
    private static final String[] BUTTONS = {"A", "B", "X", "Y", "L", "R", "Start", "Select"};
    private static final String[] KEYS = {"Default", "A", "B", "X", "Y", "L", "R", "Select", "Start", "Off"};

    private void buttonsPage(LinearLayout page, File game) {
        page.addView(title("Button mapping", v -> showGame(game, null)));
        page.addView(help(name(game) + ": which of the handheld's buttons press the 3DS's. Default follows the A/B layout in the menu in game."));
        String locked = locked(game);
        Toml file = locked == null ? readGame(game) : null;
        if (file == null) {
            page.addView(help(locked != null ? locked : CANT));
            return;
        }
        for (String button : BUTTONS) {
            Toml.Entry entry = file.get("buttons", button);
            page.addView(pick("3DS " + button, "", KEYS, entry == null ? 0 : indexOf(KEYS, entry.text),
                    which -> setGame(game, change -> {
                        if (which == 0) {
                            change.remove("buttons", button);
                        } else {
                            change.set("buttons", button, Toml.string(KEYS[which]));
                        }
                    })));
        }
        page.addView(button("Every button as it was", v -> {
            setGame(game, change -> change.removeTable("buttons"));
            showGame(game, "buttons");
        }), across());
        page.addView(help("Every button back as the controls set them."));
    }

    private void cheatsPage(LinearLayout page, File game) {
        page.addView(title("Cheats", v -> showGame(game, null)));
        page.addView(help("Gateway codes in cheats/" + game.getName() + ".txt."));
        List<Cheats.Cheat> list;
        try {
            list = cheats(game).list;
        } catch (IOException error) {
            page.addView(help(error.getMessage()));
            return;
        }
        for (int i = 0; i < list.size(); i++) {
            int index = i;
            String name = list.get(i).name;
            page.addView(choice(name, "", new String[] {"Off", "On"}, list.get(i).enabled ? 1 : 0, true, which -> {
                String said = changeCheats(game, cheats -> {
                    Cheats.Cheat cheat = index < cheats.list.size() ? cheats.list.get(index) : null;
                    if (cheat != null && cheat.name.equals(name)) {
                        cheats.changed |= cheat.enabled != (which == 1);
                        cheat.enabled = which == 1;
                    }
                    return null;
                });
                if (said != null) {
                    Toast.makeText(this, said, Toast.LENGTH_LONG).show();
                    showGame(game, gamePart);
                }
            }));
        }
    }

    /** a game's cheats as its next start takes them, an IOException saying why where they can't be changed here now. */
    private Cheats cheats(File game) throws IOException {
        if (playing(game)) {
            throw new IOException("Close the game first");
        }
        Toml file = Toml.read(gameSettings(game), false);
        Toml.Table table = file == null ? null : file.table("cheats");
        java.util.Map<String, Boolean> switched = new java.util.HashMap<>();
        for (Toml.Entry entry : table == null ? new ArrayList<Toml.Entry>() : table.entries) {
            if (!entry.raw.matches("true|false")) {
                throw new IOException(CANT);
            }
            switched.put(entry.key, entry.raw.equals("true"));
        }
        if (file == null || file.get(null, "cheats") != null) {
            throw new IOException(CANT);
        }
        return Cheats.read(game, switched);
    }

    /**
     * a change to a game's cheats, saved at once with what its next start
     * would take in, the switches its settings kept gone with it: what came
     * of it, or why it couldn't be made.
     */
    private String changeCheats(File game, java.util.function.Function<Cheats, String> change) {
        try {
            Cheats cheats = cheats(game);
            String said = change.apply(cheats);
            cheats.save();
            Toml file = Toml.read(gameSettings(game), false);
            if (file != null && file.table("cheats") != null) {
                file.removeTable("cheats");
                file.write(gameSettings(game));
            }
            return said;
        } catch (IOException | IllegalStateException error) {
            return error.getMessage();
        }
    }

    /** cheats typed or pasted in, as the menu in game adds them: a name for codes alone, and what goes in shown first. */
    private void addCheats(File game) {
        Cheats have;
        try {
            have = cheats(game);
        } catch (IOException error) {
            Toast.makeText(this, error.getMessage(), Toast.LENGTH_LONG).show();
            return;
        }
        LinearLayout box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setPadding(dp(20), dp(8), dp(20), 0);
        android.widget.EditText name = new android.widget.EditText(this);
        name.setHint("Name");
        name.setSingleLine(true);
        android.widget.EditText codes = new android.widget.EditText(this);
        codes.setHint("Codes");
        codes.setTypeface(android.graphics.Typeface.MONOSPACE);
        codes.setInputType(android.text.InputType.TYPE_CLASS_TEXT | android.text.InputType.TYPE_TEXT_FLAG_MULTI_LINE
                | android.text.InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
        codes.setMinLines(6);
        codes.setGravity(Gravity.TOP | Gravity.START);
        TextView said = text("", 13, 0xFF999999);
        box.addView(name);
        box.addView(codes);
        box.addView(said);
        ScrollView scroll = new ScrollView(this);
        scroll.addView(box);
        AlertDialog dialog = new AlertDialog.Builder(this).setTitle("Add cheats").setView(scroll)
                .setNegativeButton("Cancel", null)
                .setPositiveButton("Add", (shown, which) -> {
                    String text = codes.getText().toString(), given = name.getText().toString();
                    String result = changeCheats(game, cheats -> {
                        int added = cheats.add(cheats.typed(text, given));
                        return added == 0 ? "No new cheats" : added + " added";
                    });
                    Toast.makeText(this, result, Toast.LENGTH_LONG).show();
                    showGame(game, gamePart);
                })
                .show();
        Runnable update = () -> {
            Cheats.Typed typed = have.typed(codes.getText().toString(), name.getText().toString());
            StringBuilder text = new StringBuilder(codes.length() == 0 ? "" : have.summary(typed));
            for (int i = 0; i < Math.min(5, typed.notCodes.size()); i++) {
                text.append('\n').append(typed.notCodes.get(i));
            }
            said.setText(text);
            boolean going = false;
            for (int i = 0; i < typed.list.size(); i++) {
                going |= have.goesIn(typed, i);
            }
            dialog.getButton(AlertDialog.BUTTON_POSITIVE).setEnabled(going);
        };
        android.text.TextWatcher watcher = new android.text.TextWatcher() {
            @Override
            public void beforeTextChanged(CharSequence text, int start, int count, int after) {
            }

            @Override
            public void onTextChanged(CharSequence text, int start, int before, int count) {
            }

            @Override
            public void afterTextChanged(android.text.Editable text) {
                update.run();
            }
        };
        name.addTextChangedListener(watcher);
        codes.addTextChangedListener(watcher);
        update.run();
    }

    /** a game's own settings, settings.toml in its saves, which the menu in game sets. */
    private static File gameSettings(File game) {
        return new File(Folders.saves(Folders.root(game), game.getName()), "settings.toml");
    }

    /**
     * why a game's own settings can't be changed here now, or null when they
     * can: while it plays it saves its own over them as it ends.
     */
    private String locked(File game) {
        if (playing(game)) {
            return "Close the game to change its settings here. While it plays, they're in its menu, the Menu button or Back.";
        } else if (gameSettings(game).exists() ? readGame(game) == null : picksRegion(Folders.rom(Folders.root(game), game.getName()))) {
            return gameSettings(game).exists() ? CANT : "Play it once first: it picks its console's region the first time it starts. Then its settings can be changed here.";
        }
        return null;
    }

    /** whether the game process plays this game, or one it can't tell. */
    private boolean playing(File game) {
        if (gameProcess() == 0) {
            return false;
        }
        try {
            return game.getAbsolutePath().equals(new String(readAll(new File(getFilesDir(), "playing")), StandardCharsets.UTF_8).trim());
        } catch (IOException error) {
            return true;
        }
    }

    /** a game's own settings, null when they hold something the engine wouldn't read as these pages do. */
    private static Toml readGame(File game) {
        Toml file = Toml.read(gameSettings(game), false);
        if (file == null || !plainAdvanced(file.table("advanced"))) {
            return null;
        }
        for (String key : new String[] {"options", "advanced", "buttons", "cheats", "screens"}) {
            if (file.get(null, key) != null) {
                return null;
            }
        }
        for (String key : new String[] {"language", "region", "layout", "swapped", "frame_cap"}) {
            if (file.table(key) != null) {
                return null;
            }
        }
        for (String key : new String[] {"language", "region", "frame_cap"}) {
            Toml.Entry entry = file.get(null, key);
            if (entry != null && !number(entry.raw, key.equals("frame_cap") ? 0xFFFFFFFFL : 0xFF)) {
                return null;
            }
        }
        Toml.Entry swapped = file.get(null, "swapped"), layout = file.get(null, "layout");
        if (swapped != null && !swapped.raw.matches("true|false")
                || layout != null && (layout.text == null || !layout.text.matches("BigTop|TopOnly|SideBySide|Original|BigBeside"))) {
            return null;
        }
        for (String table : new String[] {"options", "cheats", "buttons"}) {
            Toml.Table found = file.table(table);
            for (Toml.Entry entry : found == null ? new ArrayList<Toml.Entry>() : found.entries) {
                if (table.equals("buttons") ? entry.text == null || indexOf(KEYS, entry.text) == 0 : !entry.raw.matches("true|false")) {
                    return null;
                }
            }
        }
        return file;
    }

    /** whether an [advanced] table's switches are true or false and its frame skip a number, as the engine reads them. */
    private static boolean plainAdvanced(Toml.Table table) {
        for (Toml.Entry entry : table == null ? new ArrayList<Toml.Entry>() : table.entries) {
            if (entry.key.equals("frame_skip") ? !number(entry.raw, 0xFFFFFFFFL) : advancedDefaults(false).containsKey(entry.key) && !entry.raw.matches("true|false")) {
                return false;
            }
        }
        return true;
    }

    /** a whole number as toml writes it, no more than most. */
    private static boolean number(String raw, long most) {
        return raw.matches("0|[1-9][0-9]{0,9}") && Long.parseLong(raw) <= most;
    }

    /** a game's profile as the engine finds it, an empty one where it has none, null where it can't be read here. */
    private Toml profile(File game) {
        return Toml.read(new File(new File(new File(getFilesDir(), "titles"), game.getName()), "profile.toml"), true);
    }

    /** a string in a table, the fallback where it isn't one. */
    private static String words(Toml.Table table, String key, String fallback) {
        Toml.Entry entry = table.entry(key);
        return entry != null && entry.text != null ? entry.text : fallback;
    }

    private interface Change {
        void change(Toml file);
    }

    /** a change to a game's settings, the file read again first and written whole; the page shown again, as it is, when it can't be made. */
    private void setGame(File game, Change change) {
        String locked = locked(game);
        Toml file = locked == null ? readGame(game) : null;
        String said = locked != null ? locked : file == null ? CANT : null;
        if (file != null) {
            String before = file.text();
            try {
                change.change(file);
                if (!file.text().equals(before)) {
                    file.write(gameSettings(game));
                }
                return;
            } catch (IOException | IllegalStateException error) {
                said = "Could not save the setting: " + error.getMessage();
            }
        }
        Toast.makeText(this, said, Toast.LENGTH_LONG).show();
        showGame(game, gamePart);
    }

    /** a picked file of cheats into the game's, the ones with names it doesn't have. */
    private String importCheats(Uri uri, File game) throws IOException {
        if (!here(game)) {
            throw new IOException("that game is not here any more");
        }
        java.io.ByteArrayOutputStream bytes = new java.io.ByteArrayOutputStream();
        try (InputStream in = getContentResolver().openInputStream(uri)) {
            if (in == null) {
                throw new IOException("could not open it");
            }
            byte[] buffer = new byte[1 << 16];
            int read;
            while ((read = in.read(buffer)) > 0 && bytes.size() <= (4 << 20)) {
                bytes.write(buffer, 0, read);
            }
        }
        if (bytes.size() > (4 << 20)) {
            throw new IOException("that file is too big for cheats");
        }
        List<Cheats.Cheat> list = Cheats.parse(bytes.toByteArray());
        if (list.isEmpty()) {
            return "No cheats in that file";
        }
        return changeCheats(game, cheats -> {
            int added = Cheats.merge(cheats.list, list);
            cheats.changed |= added > 0;
            return added == 0 ? "No new cheats" : added + " added";
        });
    }

    /** where every game finds amiibo dumps, beside the games folder. */
    private static File amiibo(File game) {
        return Folders.amiibo(Folders.root(game));
    }

    /** picked amiibo dumps into the amiibo folder, the files the size of one. */
    private String importAmiibo(List<Uri> picked, File game) throws IOException {
        if (!here(game)) {
            throw new IOException("that game is not here any more");
        }
        int added = 0;
        for (Uri uri : picked) {
            java.io.ByteArrayOutputStream bytes = new java.io.ByteArrayOutputStream();
            try (InputStream in = getContentResolver().openInputStream(uri)) {
                if (in == null) {
                    continue;
                }
                byte[] buffer = new byte[1 << 10];
                int read;
                while ((read = in.read(buffer)) > 0 && bytes.size() <= 1024) {
                    bytes.write(buffer, 0, read);
                }
            }
            int size = bytes.size();
            if (size != 532 && size != 540 && size != 572) {
                continue;
            }
            String name = Drivers.displayName(this, uri);
            name = name == null ? "amiibo " + (added + 1) : name.replaceFirst("\\.[^.]*$", "");
            copy(new java.io.ByteArrayInputStream(bytes.toByteArray()), new File(amiibo(game), name + ".bin"), "", -1, null);
            added++;
        }
        return added == 0 ? "Not an amiibo dump" : added + " added";
    }

    /** where the engine looks for the game's texture pack. */
    private static File textures(File game) {
        return Folders.textures(Folders.root(game), game.getName());
    }

    /** where the engine looks for the game's mods, a folder each. */
    private static File mods(File game) {
        return Folders.mods(Folders.root(game), game.getName());
    }

    /** a mod turned on or off, or removed. */
    private void modMenu(File game, File mod) {
        boolean off = new File(mod, "off").exists();
        new AlertDialog.Builder(this).setTitle(mod.getName())
                .setItems(new String[] {off ? "Turn on" : "Turn off", "Remove"}, (picked, which) -> {
                    if (gameProcess() != 0) {
                        Toast.makeText(this, "Close the game first", Toast.LENGTH_LONG).show();
                        return;
                    }
                    if (which == 1) {
                        deleteAll(mod);
                    } else if (off) {
                        new File(mod, "off").delete();
                    } else {
                        try {
                            new File(mod, "off").createNewFile();
                        } catch (IOException error) {
                            Toast.makeText(this, "Could not turn it off", Toast.LENGTH_LONG).show();
                        }
                    }
                    showGame(game, gamePart);
                }).show();
    }

    /** a picked mod folder as one of the game's mods, the PC programs some carry left out. */
    private String importMod(Uri tree, File game, Progress progress) throws IOException {
        if (!here(game)) {
            throw new IOException("that game is not here any more");
        }
        List<Document> files = new ArrayList<>();
        packFiles(tree, DocumentsContract.getTreeDocumentId(tree), "", 0, files);
        List<Document> kept = new ArrayList<>();
        long total = 0;
        boolean mod = false, pack = false;
        for (Document file : files) {
            String path = file.name.toLowerCase(java.util.Locale.ROOT);
            String last = path.substring(path.lastIndexOf('/') + 1);
            pack |= last.matches("tex1_[0-9]+x[0-9]+_.*\\.png");
            boolean romfs = path.startsWith("romfs/") || path.contains("/romfs/");
            mod |= romfs || last.equals("code.ips") || last.equals("code.bps");
            if (!romfs && last.matches(".*\\.(exe|dll|bat|cmd|ps1|vbs|com|scr|msi|jar|sh)")) {
                continue;
            }
            kept.add(file);
            total += Math.max(file.size, 0);
        }
        if (!mod) {
            return pack ? "That's a texture pack, use Import texture pack" : "No romfs folder, code.ips or code.bps in that folder";
        }
        String id = DocumentsContract.getTreeDocumentId(tree);
        String name = id.substring(Math.max(id.lastIndexOf('/'), id.lastIndexOf(':')) + 1);
        if (name.isEmpty() || name.startsWith(".")) {
            name = "Mod";
        }
        // a mod of the same name stays, the new one beside it
        String base = name;
        for (int n = 2; new File(mods(game), name).exists(); n++) {
            name = base + " " + n;
        }
        putIn(tree, kept, total, new File(mods(game), name), "the mod", progress);
        return "Mod imported";
    }

    /** a picked folder's files as the one given, in place of what was there once they are all over. */
    private void putIn(Uri tree, List<Document> files, long total, File target, String what, Progress progress) throws IOException {
        File part = new File(target.getParentFile(), "." + target.getName() + ".part");
        deleteAll(part);
        try {
            long done = 0;
            for (Document file : files) {
                copy(open(tree, file.id), new File(part, file.name), what, -1, null);
                done += Math.max(file.size, 0);
                progress.at("Copying " + what, done, total);
            }
            deleteAll(target);
            if (!part.renameTo(target)) {
                throw new IOException("could not put it in place");
            }
        } catch (IOException error) {
            deleteAll(part);
            throw error;
        }
    }

    /** where imported filters go: the filters folder on the storage new games go on. */
    private File filters() {
        List<File> volumes = volumes();
        return volumes.isEmpty() ? new File(new File(getFilesDir(), "config"), "filters") : Folders.filters(volumes.get(0));
    }

    /** the filters imported, on each storage and in config/filters from before, which games still read. */
    private List<File> importedFilters() {
        List<File> places = new ArrayList<>(), found = new ArrayList<>();
        for (File volume : volumes()) {
            places.add(Folders.filters(volume));
        }
        places.add(new File(new File(getFilesDir(), "config"), "filters"));
        for (File place : places) {
            File[] inside = place.listFiles(file -> !file.getName().startsWith("."));
            Collections.addAll(found, inside == null ? new File[0] : inside);
        }
        Collections.sort(found, (a, b) -> a.getName().compareToIgnoreCase(b.getName()));
        return found;
    }

    /** a picked folder of filters, what they include and their pictures with them, in place of one of the same name. */
    private String importFilters(Uri tree, Progress progress) throws IOException {
        List<Document> files = new ArrayList<>(), kept = new ArrayList<>();
        packFiles(tree, DocumentsContract.getTreeDocumentId(tree), "", 0, files);
        long total = 0;
        int count = 0;
        for (Document file : files) {
            String name = file.name.toLowerCase(java.util.Locale.ROOT);
            if (name.matches(".*\\.(glsl|glslp|slang|slangp|inc|h|png|params)")) {
                kept.add(file);
                count += name.matches(".*\\.(glsl|glslp|slang|slangp)") ? 1 : 0;
                total += Math.max(file.size, 0);
            }
        }
        if (count == 0) {
            return "No filters in that folder";
        }
        String id = DocumentsContract.getTreeDocumentId(tree);
        String name = id.substring(Math.max(id.lastIndexOf('/'), id.lastIndexOf(':')) + 1);
        putIn(tree, kept, total, new File(filters(), name.isEmpty() || name.startsWith(".") ? "Filters" : name), "the filters", progress);
        return count == 1 ? "Filter imported" : count + " filters imported";
    }

    /** a picked texture pack folder as the game's, in place of the one it had. */
    private String importTextures(Uri tree, File game, Progress progress) throws IOException {
        if (!here(game)) {
            throw new IOException("that game is not here any more");
        }
        List<Document> files = new ArrayList<>();
        packFiles(tree, DocumentsContract.getTreeDocumentId(tree), "", 0, files);
        long total = 0, images = 0;
        for (Document file : files) {
            total += Math.max(file.size, 0);
            String name = file.name.toLowerCase(java.util.Locale.ROOT);
            images += name.endsWith(".png") || name.endsWith(".dds") || name.endsWith(".ktx") ? 1 : 0;
        }
        if (images == 0) {
            return "No textures in that folder";
        }
        putIn(tree, files, total, textures(game), "the texture pack", progress);
        return "Texture pack imported";
    }

    /**
     * a picked save folder as the game's save: a save manager's backup, or
     * Citra's 00000001 or the folder holding it. The game makes its .format
     * on its first start, which the save needs beside it.
     */
    private String importSave(Uri tree, File game, Progress progress) throws IOException {
        String id = game.getName();
        File data = Folders.saves(Folders.root(game), id), saves = new File(data, "user/savedata");
        if (!new File(saves, id + ".format").isFile()) {
            return "Start the game once and save, then import";
        }
        List<Document> files = new ArrayList<>();
        packFiles(tree, DocumentsContract.getTreeDocumentId(tree), "", 0, files);
        List<Document> inner = new ArrayList<>();
        for (Document file : files) {
            if (file.name.startsWith("00000001/")) {
                file.name = file.name.substring("00000001/".length());
                inner.add(file);
            }
        }
        if (!inner.isEmpty()) {
            files = inner;
        }
        if (files.isEmpty()) {
            return "No save in that folder";
        }
        File part = new File(saves, "." + id + ".part");
        deleteAll(part);
        try {
            for (Document file : files) {
                copy(open(tree, file.id), new File(part, file.name), "the save", -1, null);
            }
            // every save an import replaced is kept, a wrong folder picked twice loses none
            File save = new File(saves, id), kept = new File(data, "save-before-import");
            for (int n = 2; kept.exists(); n++) {
                kept = new File(data, "save-before-import-" + n);
            }
            if (save.exists() && !save.renameTo(kept)) {
                throw new IOException("could not move the old save aside");
            }
            if (!part.renameTo(save)) {
                kept.renameTo(save);
                throw new IOException("could not put it in place");
            }
        } catch (IOException error) {
            deleteAll(part);
            throw error;
        }
        return "Save imported";
    }

    /** the files under a picked folder, each named by its path inside it. */
    private void packFiles(Uri tree, String parent, String path, int depth, List<Document> found) {
        for (Document document : children(tree, parent)) {
            if (document.name == null || document.name.contains("/") || document.name.equals(".") || document.name.equals("..")) {
                continue;
            }
            if (document.folder) {
                if (depth < 16) {
                    packFiles(tree, document.id, path + document.name + "/", depth + 1, found);
                }
            } else {
                document.name = path + document.name;
                found.add(document);
            }
        }
    }

    /** whether the engine takes this phone for a strong one, which its defaults go by: what the phone check calls fine. null where the check isn't in the app. */
    private static Boolean strong() {
        try {
            return "fine".equals(Builder.judge().split("\n", 2)[0]);
        } catch (LinkageError error) {
            return null;
        }
    }

    /**
     * whether the engine picks the console's region for a game itself, as it
     * does while the game has no settings, for a game made for neither the
     * USA nor Japan alone: its icon's region lockout. true where the ROM
     * can't be read for sure.
     */
    private static boolean picksRegion(File rom) {
        try (RandomAccessFile in = new RandomAccessFile(rom, "r")) {
            byte[] magic = new byte[4];
            in.seek(0x100);
            in.readFully(magic);
            long ncch = u32(in, 0x120) * 0x200;
            if (!"NCSD".equals(new String(magic, StandardCharsets.US_ASCII)) || ncch == 0) {
                return true;
            }
            in.seek(ncch + 0x100);
            in.readFully(magic);
            if (!"NCCH".equals(new String(magic, StandardCharsets.US_ASCII))) {
                return true;
            }
            long exefs = ncch + u32(in, ncch + 0x1A0) * 0x200;
            for (int entry = 0; entry < 10; entry++) {
                byte[] name = new byte[8];
                in.seek(exefs + entry * 16);
                in.readFully(name);
                int end = 0;
                while (end < 8 && name[end] != 0) {
                    end++;
                }
                if (!"icon".equals(new String(name, 0, end, StandardCharsets.US_ASCII))) {
                    continue;
                }
                if (u32(in, exefs + entry * 16 + 12) < 0x201C) {
                    return false;
                }
                long regions = u32(in, exefs + 0x200 + u32(in, exefs + entry * 16 + 8) + 0x2018);
                return (regions & 2) == 0 && ((regions & 0xC) != 0 || (regions & 1) == 0 && (regions & 0x70) != 0);
            }
            return false;
        } catch (IOException error) {
            return true;
        }
    }

    /** a setting of many choices: its name, and a button with the one chosen, which opens the list. */
    private View pick(String title, String help, String[] labels, int chosen, Pick pick) {
        LinearLayout section = new LinearLayout(this);
        section.setOrientation(LinearLayout.VERTICAL);
        section.setPadding(dp(16), dp(16), dp(16), 0);
        LinearLayout line = new LinearLayout(this);
        line.setOrientation(LinearLayout.HORIZONTAL);
        line.setGravity(Gravity.CENTER_VERTICAL);
        TextView name = new TextView(this);
        name.setText(title);
        name.setTextColor(Color.WHITE);
        name.setTextSize(TypedValue.COMPLEX_UNIT_SP, 17);
        line.addView(name, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        int[] now = {chosen >= 0 && chosen < labels.length ? chosen : -1};
        Button value = button(now[0] < 0 ? "Automatic" : labels[now[0]], null);
        value.setOnClickListener(v -> new AlertDialog.Builder(this).setTitle(title)
                .setSingleChoiceItems(labels, now[0], (dialog, which) -> {
                    dialog.dismiss();
                    now[0] = which;
                    value.setText(labels[which]);
                    pick.picked(which);
                })
                .show());
        line.addView(value, new LinearLayout.LayoutParams(dp(160), dp(48)));
        section.addView(line);
        if (!help.isEmpty()) {
            TextView about = new TextView(this);
            about.setText(help);
            about.setTextColor(0xFF999999);
            about.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
            section.addView(about);
        }
        return section;
    }

    // ---- adding a game

    private void addGame() {
        new AlertDialog.Builder(this)
                .setTitle("Add game")
                .setItems(new String[] {"A folder the kit built", "A pack file"}, (dialog, which) -> {
                    if (which == 0) {
                        startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE), ADD_FOLDER);
                    } else {
                        startActivityForResult(openable(), ADD_PACK);
                    }
                })
                .show();
    }

    private static Intent openable() {
        Intent pick = new Intent(Intent.ACTION_OPEN_DOCUMENT);
        pick.addCategory(Intent.CATEGORY_OPENABLE);
        pick.setType("*/*");
        return pick;
    }

    // ---- building games on the phone

    private static final String[] ROM_KINDS = {".3ds", ".cci", ".cia", ".zcci", ".zcia"};
    private static final int PROGRESS = 1, GAME_DONE = 2, FINISHED = 3;
    private ScrollView buildPage;
    /** the phone check passed, or built on anyway, not asked again. */
    private boolean buildChecked;
    /** how many files a build compiles at once, from the phone check. */
    private int buildJobs = 1;
    private boolean building;
    private Uri buildFolder;
    private final List<Document> foundRoms = new ArrayList<>();
    /** each found game's updates and mods beside it, ticked or not. */
    private final Map<Document, List<Extra>> foundExtras = new HashMap<>();

    /** an update or mod, the kit's line for it with its document in place of a path. */
    private static final class Extra {
        String line, name, detail;
        boolean on;
    }
    private final List<CheckBox> romChecks = new ArrayList<>();
    private LinearLayout romList, progressBox;
    /** how long the builds are at it. */
    private android.widget.Chronometer buildTime;
    private TextView folderLabel, keysLabel, currentLabel, totalLabel, noteLabel, failuresLabel, listHelp;
    /** the list shows the games built already, to build again, not a folder's. */
    private boolean updating;
    private final List<File> rebuilding = new ArrayList<>();
    private Button updateButton;
    private ProgressBar currentBar, totalBar;
    private Button folderButton, selectAll, startButton;

    /** the phone check, then the build page: refused on a phone too weak, warned on one that may struggle. */
    private void buildGames() {
        if (tab == BUILD) {
            return;
        }
        if (buildChecked || building || busyBuilding()) {
            showBuild();
            return;
        }
        String[] verdict;
        try {
            verdict = Builder.judge().split("\n", 3);
        } catch (LinkageError error) {
            android.util.Log.w("PocketNative", "no building", error);
            new AlertDialog.Builder(this).setTitle("Building isn't in this version of the app").setMessage(String.valueOf(error)).setPositiveButton("OK", null).show();
            return;
        }
        buildJobs = Integer.parseInt(verdict[1]);
        if ("blocked".equals(verdict[0])) {
            new AlertDialog.Builder(this).setTitle("This phone can't build games")
                    .setMessage(verdict[2] + ".\n\nBuild them on a PC with Pocket Native's kit, with \"Build games only\" ticked, then use Add game.")
                    .setPositiveButton("OK", null).show();
        } else if ("warned".equals(verdict[0])) {
            new AlertDialog.Builder(this).setTitle("This phone may struggle to build games").setMessage(verdict[2] + ".")
                    .setPositiveButton("Build anyway", (dialog, which) -> {
                        buildChecked = true;
                        showBuild();
                    })
                    .setNegativeButton("Cancel", null).show();
        } else {
            buildChecked = true;
            showBuild();
        }
    }

    private void showBuild() {
        showTab(BUILD);
        if (romList == null) {
            makeBuildPage();
            showList();
        }
        keysLabel.setText(keysFile().isFile() ? "Console keys: added" : "Console keys: none, needed only for encrypted games");
        if (!building && busyBuilding()) {
            currentLabel.setText("Games are building in the background, their progress is in the notification");
            progressBox.setVisibility(View.VISIBLE);
        }
    }

    private TextView text(String words, int sp, int color) {
        TextView view = new TextView(this);
        view.setText(words);
        view.setTextSize(TypedValue.COMPLEX_UNIT_SP, sp);
        view.setTextColor(color);
        view.setPadding(0, dp(6), 0, dp(6));
        return view;
    }

    private ProgressBar bar() {
        ProgressBar bar = new ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal);
        bar.setMax(1000);
        return bar;
    }

    private void makeBuildPage() {
        LinearLayout page = new LinearLayout(this);
        page.setOrientation(LinearLayout.VERTICAL);
        page.setPadding(dp(16), dp(8), dp(16), dp(24));
        LinearLayout title = new LinearLayout(this);
        title.setOrientation(LinearLayout.HORIZONTAL);
        title.setGravity(Gravity.CENTER_VERTICAL);
        title.addView(text("Build games", 22, Color.WHITE), new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        updateButton = button("Update games", v -> {
            updating = !updating;
            showList();
        });
        title.addView(updateButton);
        page.addView(title);
        listHelp = text("", 15, 0xFFBBBBBB);
        page.addView(listHelp);
        folderButton = button("Choose a folder", v -> startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE), BUILD_FOLDER));
        page.addView(folderButton);
        folderLabel = text("No folder chosen yet", 15, 0xFFBBBBBB);
        page.addView(folderLabel);
        CheckBox precache = new CheckBox(this);
        precache.setText("Precache shaders");
        precache.setTextColor(Color.WHITE);
        precache.setTextSize(TypedValue.COMPLEX_UNIT_SP, 16);
        precache.setChecked(prefs().getBoolean("build_precache", true));
        precache.setOnCheckedChangeListener((box, checked) -> prefs().edit().putBoolean("build_precache", checked).apply());
        page.addView(precache);
        page.addView(text("Works out the shaders a game's 3D models need, for it to build them the first time it starts instead of while you play. That first start takes longer.", 13, 0xFF999999));
        keysLabel = text("", 15, 0xFFBBBBBB);
        page.addView(keysLabel);
        page.addView(button("Add console keys (aes_keys.txt)", v -> startActivityForResult(openable(), PICK_KEYS)));
        selectAll = button("Select all", v -> {
            boolean all = romChecks.stream().allMatch(CheckBox::isChecked);
            romChecks.forEach(check -> check.setChecked(!all));
        });
        selectAll.setVisibility(View.GONE);
        page.addView(selectAll);
        romList = new LinearLayout(this);
        romList.setOrientation(LinearLayout.VERTICAL);
        page.addView(romList);
        startButton = button("Start", v -> startBuilds());
        startButton.setEnabled(false);
        page.addView(startButton);
        progressBox = new LinearLayout(this);
        progressBox.setOrientation(LinearLayout.VERTICAL);
        progressBox.setVisibility(View.GONE);
        currentLabel = text("", 16, Color.WHITE);
        currentBar = bar();
        totalLabel = text("", 16, Color.WHITE);
        totalBar = bar();
        buildTime = new android.widget.Chronometer(this);
        buildTime.setTextSize(13);
        buildTime.setTextColor(0xFF999999);
        buildTime.setFormat("Time: %s");
        buildTime.setVisibility(View.GONE);
        noteLabel = text("", 13, 0xFF999999);
        failuresLabel = text("", 14, 0xFFE07070);
        for (View view : new View[] {currentLabel, currentBar, totalLabel, totalBar, buildTime, noteLabel, failuresLabel}) {
            progressBox.addView(view);
        }
        page.addView(progressBox);
        buildPage.addView(page);
        // the folder chosen last time, while the app may still read it
        String last = prefs().getString("build_folder", null);
        if (last != null) {
            Uri folder = Uri.parse(last);
            for (android.content.UriPermission granted : getContentResolver().getPersistedUriPermissions()) {
                if (granted.getUri().equals(folder) && granted.isReadPermission()) {
                    scanFolder(folder);
                }
            }
        }
    }

    /** the games in a chosen folder and the folders in it, listed with a box each. */
    private void scanFolder(Uri tree) {
        buildFolder = tree;
        folderLabel.setText("Looking for games...");
        new Thread(() -> {
            List<Document> found = new ArrayList<>();
            Map<String, List<Document>> listed = new HashMap<>();
            findRoms(tree, DocumentsContract.getTreeDocumentId(tree), "", 0, found, listed);
            Map<Document, List<Extra>> extras = findExtras(tree, found, listed);
            Collections.sort(found, (a, b) -> a.name.compareToIgnoreCase(b.name));
            runOnUiThread(() -> {
                foundRoms.clear();
                foundRoms.addAll(found);
                foundExtras.clear();
                foundExtras.putAll(extras);
                String name = DocumentsContract.getTreeDocumentId(tree);
                name = name.substring(name.lastIndexOf(':') + 1);
                folderLabel.setText(found.isEmpty() ? "No 3DS games in " + name : found.size() + (found.size() == 1 ? " game" : " games") + " in " + name + ". Tick the ones to build.");
                showList();
            });
        }).start();
    }

    /** the list as the mode has it: a folder's games to build, or the ones built already to build again. */
    private void showList() {
        romChecks.clear();
        romList.removeAllViews();
        folderButton.setVisibility(updating ? View.GONE : View.VISIBLE);
        folderLabel.setVisibility(updating ? View.GONE : View.VISIBLE);
        updateButton.setText(updating ? "New games" : "Update games");
        updateButton.setSelected(updating);
        List<String> labels = new ArrayList<>();
        List<Boolean> ticked = new ArrayList<>();
        if (updating) {
            // the games an older Pocket Native built first, ticked
            String now = version();
            rebuilding.clear();
            // Download Play's children build again with the games they came from
            games.stream().filter(folder -> !downloadPlay(folder)).forEach(rebuilding::add);
            Collections.sort(rebuilding, (a, b) -> Boolean.compare(now.equals(builtWith(a)), now.equals(builtWith(b))));
            for (File folder : rebuilding) {
                String with = builtWith(folder);
                labels.add(name(folder) + "  (" + (with.isEmpty() ? "version not known" : "built with " + with) + ")");
                ticked.add(!now.equals(with));
            }
            listHelp.setText(rebuilding.isEmpty() ? "No games yet: build some first."
                    : "Your games, built again with this version of Pocket Native, for its fixes and with what each learned while you played: the shaders it built and the places it interpreted. Saves stay.");
        } else {
            for (Document rom : foundRoms) {
                labels.add(rom.name + "  (" + String.format("%.1f GB", rom.size / 1e9) + ")");
                ticked.add(false);
            }
            listHelp.setText("Choose a folder with your 3DS games (.3ds, .cci, .cia, .zcci, .zcia). The folders inside it are searched too.");
        }
        for (int i = 0; i < labels.size(); i++) {
            CheckBox check = new CheckBox(this);
            check.setText(labels.get(i));
            check.setTextColor(Color.WHITE);
            check.setTextSize(TypedValue.COMPLEX_UNIT_SP, 15);
            check.setChecked(ticked.get(i));
            check.setOnCheckedChangeListener((box, checked) -> updateStart());
            romChecks.add(check);
            romList.addView(check);
            for (Extra extra : updating ? Collections.<Extra>emptyList() : foundExtras.getOrDefault(foundRoms.get(i), Collections.emptyList())) {
                CheckBox box = new CheckBox(this);
                box.setText(extra.name + "  (" + extra.detail + ")");
                box.setTextColor(0xFFBBBBBB);
                box.setTextSize(TypedValue.COMPLEX_UNIT_SP, 14);
                box.setChecked(extra.on);
                box.setOnCheckedChangeListener((view, checked) -> extra.on = checked);
                LinearLayout.LayoutParams indent = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
                indent.leftMargin = dp(32);
                romList.addView(box, indent);
            }
        }
        selectAll.setVisibility(labels.size() > 1 ? View.VISIBLE : View.GONE);
        updateStart();
    }

    /** the version of Pocket Native that built a game here, empty when it wasn't noted. */
    private static String builtWith(File folder) {
        try {
            return new String(readAll(new File(folder, "built.txt")), StandardCharsets.UTF_8).trim();
        } catch (IOException error) {
            return "";
        }
    }

    private void findRoms(Uri tree, String parent, String path, int depth, List<Document> found, Map<String, List<Document>> listed) {
        List<Document> here = children(tree, parent);
        listed.put(parent, here);
        for (Document document : here) {
            String name = document.name.toLowerCase();
            document.path = path + "/" + document.name;
            if (document.folder) {
                if (depth < 4) {
                    findRoms(tree, document.id, document.path, depth + 1, found, listed);
                }
            } else if (java.util.Arrays.stream(ROM_KINDS).anyMatch(name::endsWith)) {
                document.parent = parent;
                found.add(document);
            }
        }
    }

    /**
     * the updates and mods in the games' folders and the folders in those, as
     * the kit finds them. An update or DLC taken for a game is taken out of the
     * games.
     */
    private Map<Document, List<Extra>> findExtras(Uri tree, List<Document> roms, Map<String, List<Document>> listed) {
        Map<Document, List<Extra>> extras = new HashMap<>();
        List<Document> all = new ArrayList<>();
        Set<String> added = new HashSet<>(), folders = new HashSet<>();
        for (Document rom : roms) {
            if (folders.add(rom.parent)) {
                listAll(tree, rom.parent, rom.path.substring(0, rom.path.lastIndexOf('/')), 0, listed, all, added);
            }
        }
        List<ParcelFileDescriptor> opened = new ArrayList<>();
        Map<String, Document> byPath = new HashMap<>();
        try {
            List<String> entries = new ArrayList<>();
            for (Document document : all) {
                byPath.put(document.path, document);
                String name = document.name.toLowerCase(java.util.Locale.ROOT), opener = "";
                if (!document.folder && (name.endsWith(".zip") || name.endsWith(".cxi") || java.util.Arrays.stream(ROM_KINDS).anyMatch(name::endsWith))) {
                    try {
                        ParcelFileDescriptor fd = getContentResolver().openFileDescriptor(DocumentsContract.buildDocumentUriUsingTree(tree, document.id), "r");
                        if (fd != null) {
                            opened.add(fd);
                            opener = "/proc/self/fd/" + fd.getFd();
                        }
                    } catch (IOException | RuntimeException ignored) {
                        // left out, as one it can't read
                    }
                }
                entries.add(document.path + (document.folder ? "\tD" : "\tF\t" + opener));
            }
            String[] paths = roms.stream().map(rom -> rom.path).toArray(String[]::new);
            String answer = all.isEmpty() ? null : Builder.extras(paths, entries.toArray(new String[0]));
            Set<String> skipped = new HashSet<>();
            for (String line : answer == null ? new String[0] : answer.split("\n")) {
                String[] parts = line.split("\t", -1);
                if (parts.length == 2 && parts[0].equals("skip")) {
                    skipped.add(parts[1]);
                    continue;
                }
                Document rom = byPath.get(parts[0]), file = parts.length < 6 ? null : byPath.get(parts[3]);
                if (rom == null || file == null) {
                    continue;
                }
                Extra extra = new Extra();
                String uri = DocumentsContract.buildDocumentUriUsingTree(tree, file.id).toString();
                extra.line = parts[1] + "\t" + parts[2] + "\t" + uri + "\t" + parts[4] + "\t" + parts[5];
                extra.name = parts[5];
                extra.on = parts[2].startsWith("update") || parts[2].startsWith("dlc");
                extra.detail = extra.on ? file.name : "Mod \u00b7 " + file.name;
                extras.computeIfAbsent(rom, key -> new ArrayList<>()).add(extra);
            }
            roms.removeIf(rom -> skipped.contains(rom.path));
            extras.values().forEach(list -> list.sort((a, b) -> Boolean.compare(!a.on, !b.on)));
        } catch (RuntimeException | UnsatisfiedLinkError error) {
            // the games without their updates and mods
        } finally {
            for (ParcelFileDescriptor fd : opened) {
                try {
                    fd.close();
                } catch (IOException ignored) {
                }
            }
        }
        return extras;
    }

    /** a folder's entries and the ones in its folders, 9 deep at most, each once. */
    private void listAll(Uri tree, String id, String path, int depth, Map<String, List<Document>> listed, List<Document> all, Set<String> added) {
        List<Document> here = listed.get(id);
        if (here == null) {
            here = children(tree, id);
            listed.put(id, here);
            for (Document document : here) {
                document.path = path + "/" + document.name;
            }
        }
        for (Document document : here) {
            if (all.size() >= 20000 || !added.add(document.id)) {
                continue;
            }
            all.add(document);
            if (document.folder && depth < 9 && !document.name.startsWith(".")) {
                listAll(tree, document.id, document.path, depth + 1, listed, all, added);
            }
        }
    }

    private void updateStart() {
        long ticked = romChecks.stream().filter(CheckBox::isChecked).count();
        startButton.setEnabled(ticked > 0 && !building);
        startButton.setText(ticked > 1 ? "Start, " + ticked + " games" : "Start");
    }

    /** the ticked games built one after another by Builder, in its own process, its progress coming back here. */
    private void startBuilds() {
        // a game built again with the storage it is on, a new one with none
        ArrayList<String> uris = new ArrayList<>(), names = new ArrayList<>(), roots = new ArrayList<>(), picks = new ArrayList<>();
        int cia = 0;
        for (int i = 0; i < romChecks.size(); i++) {
            if (romChecks.get(i).isChecked() && updating) {
                File folder = rebuilding.get(i), root = Folders.root(folder);
                uris.add(Uri.fromFile(Folders.rom(root, folder.getName())).toString());
                names.add(name(folder));
                roots.add(root.getAbsolutePath());
                // the update beside it taken again, as the kit finds it
                picks.add(null);
            } else if (romChecks.get(i).isChecked()) {
                Document rom = foundRoms.get(i);
                uris.add(DocumentsContract.buildDocumentUriUsingTree(buildFolder, rom.id).toString());
                names.add(rom.name);
                roots.add("");
                StringBuilder ticked = new StringBuilder();
                for (Extra extra : foundExtras.getOrDefault(rom, Collections.emptyList())) {
                    if (extra.on) {
                        ticked.append(extra.line).append('\n');
                    }
                }
                picks.add(ticked.toString());
                cia += rom.name.toLowerCase().endsWith(".cia") && encrypted(Uri.parse(uris.get(uris.size() - 1))) ? 1 : 0;
            }
        }
        if (cia > 0 && !keysFile().isFile()) {
            new AlertDialog.Builder(this).setTitle("Console keys needed")
                    .setMessage(cia + (cia == 1 ? " of these is an encrypted .cia" : " of these are encrypted .cia files") + ", which can't be built without your console's keys. Add them with \"Add console keys\", or untick those games.")
                    .setPositiveButton("OK", null).show();
            return;
        }
        List<File> volumes = volumes();
        if (volumes.isEmpty()) {
            Toast.makeText(this, "No storage to put the games on", Toast.LENGTH_LONG).show();
            return;
        }
        if (Build.VERSION.SDK_INT >= 33 && checkSelfPermission("android.permission.POST_NOTIFICATIONS") != android.content.pm.PackageManager.PERMISSION_GRANTED) {
            requestPermissions(new String[] {"android.permission.POST_NOTIFICATIONS"}, 0);
        }
        Intent build = new Intent(this, Builder.class)
                .putStringArrayListExtra("roms", uris)
                .putStringArrayListExtra("names", names)
                .putStringArrayListExtra("roots", roots)
                .putStringArrayListExtra("extras", picks)
                .putExtra("keys", keysFile().isFile() ? keysFile().getPath() : null)
                .putExtra("jobs", buildJobs)
                .putExtra("precache", prefs().getBoolean("build_precache", true))
                .putExtra("root", volumes.get(0).getPath())
                .putExtra("receiver", progress)
                .addFlags(Intent.FLAG_GRANT_READ_URI_PERMISSION);
        startForegroundService(build);
        building = true;
        folderButton.setEnabled(false);
        updateStart();
        failuresLabel.setText("");
        progressBox.setVisibility(View.VISIBLE);
        currentLabel.setText("Starting...");
        buildTime.setVisibility(View.VISIBLE);
        buildTime.setBase(android.os.SystemClock.elapsedRealtime());
        buildTime.start();
        currentBar.setIndeterminate(true);
        totalLabel.setText(names.size() > 1 ? "All " + names.size() + " games" : "");
        totalBar.setVisibility(names.size() > 1 ? View.VISIBLE : View.GONE);
        totalBar.setProgress(0);
    }

    /** what Builder says as it goes: a game's progress, a game done, the queue done. */
    private final ResultReceiver progress = new ResultReceiver(new Handler(Looper.getMainLooper())) {
        @Override
        protected void onReceiveResult(int code, Bundle data) {
            if (currentLabel == null) {
                return;
            }
            int index = data.getInt("index"), count = data.getInt("count");
            String name = data.getString("name", "");
            if (code == PROGRESS) {
                int done = data.getInt("done"), of = data.getInt("of");
                currentLabel.setText("Building " + name + (count > 1 ? " (" + (index + 1) + " of " + count + ")" : ""));
                currentBar.setIndeterminate(of == 0);
                if (of > 0) {
                    currentBar.setProgress(done * 1000 / of);
                }
                totalBar.setProgress((int) ((index + (of > 0 ? (double) done / of : 0)) * 1000 / count));
                totalLabel.setText(count > 1 ? index + " of " + count + " games done" : "");
                if (data.getString("note") != null) {
                    noteLabel.setText(data.getString("note"));
                }
            } else if (code == GAME_DONE) {
                String error = data.getString("error");
                if (error != null) {
                    failuresLabel.append(name + ": " + error + "\n");
                }
                takeBuiltQuietly();
            } else if (code == FINISHED) {
                building = false;
                buildTime.stop();
                folderButton.setEnabled(true);
                int built = data.getInt("built");
                currentBar.setIndeterminate(false);
                currentBar.setProgress(1000);
                totalBar.setProgress(1000);
                currentLabel.setText(built == count ? (count == 1 ? "Built. " : "All " + count + " built. ") + "Back to games to play." : "Built " + built + " of " + count + ".");
                totalLabel.setText("");
                noteLabel.setText(failuresLabel.length() > 0 ? "The build's log is build.log beside the games." : "");
                updateStart();
            }
        }
    };

    /** whether the builder's process is up, building. */
    private boolean busyBuilding() {
        ActivityManager manager = getSystemService(ActivityManager.class);
        for (ActivityManager.RunningAppProcessInfo process : manager.getRunningAppProcesses()) {
            // a process left cached after a build isn't building
            if (process.processName.endsWith(":builder") && process.importance <= ActivityManager.RunningAppProcessInfo.IMPORTANCE_FOREGROUND_SERVICE) {
                return true;
            }
        }
        return false;
    }

    /**
     * whether a .cia needs the console's keys: its first content isn't a plain
     * NCCH.
     */
    private boolean encrypted(Uri cia) {
        try (java.io.DataInputStream in = new java.io.DataInputStream(new java.io.BufferedInputStream(getContentResolver().openInputStream(cia)))) {
            int[] sizes = new int[8];
            for (int i = 0; i < sizes.length; i++) {
                sizes[i] = Integer.reverseBytes(in.readInt());
            }
            int at = 0;
            for (int part : new int[] {0, 2, 3, 4}) {
                at = at + sizes[part] + 63 & ~63;
            }
            // far less than this in any game's, a damaged file is the build's to name
            if (at < 32 || at > 1 << 20) {
                return false;
            }
            in.readFully(new byte[at + 0x100 - 32]);
            return in.readInt() != 0x4E434348;
        } catch (IOException e) {
            return false;
        }
    }

    private File keysFile() {
        return new File(getFilesDir(), "aes_keys.txt");
    }

    @Override
    protected void onResume() {
        super.onResume();
        // a builder that died never said it finished
        if (building && !busyBuilding()) {
            building = false;
            folderButton.setEnabled(true);
            updateStart();
        }
        // while the page builds, it takes each game in as it is done
        if (!building) {
            takeBuilt();
        }
        // back from letting the app manage all files
        if (askedForFiles) {
            askedForFiles = false;
            showSettings("Games and storage");
            refresh();
            // the games from before go there at once, none left behind to be added twice
            laidOut(() -> {
                if (Environment.isExternalStorageManager() && gameProcess() == 0 && !busyBuilding()) {
                    inBackground("Moving", this::moveGames);
                }
            });
        }
    }

    /** whether the person went to let the app manage all files. */
    private boolean askedForFiles;

    /** the games built here since, taken in without a dialog, the list refreshed. */
    private void takeBuiltQuietly() {
        new Thread(() -> {
            synchronized (INCOMING) {
                layOut();
                for (File volume : volumes()) {
                    File[] found = Folders.games(volume).listFiles((dir, name) -> name.startsWith(".built-"));
                    for (File folder : found == null ? new File[0] : found) {
                        if (waits(folder)) {
                            continue;
                        }
                        File incoming = new File(folder.getParentFile(), ".incoming");
                        deleteAll(incoming);
                        try {
                            if (folder.renameTo(incoming)) {
                                settle(incoming);
                            }
                        } catch (IOException error) {
                            deleteAll(incoming);
                        }
                    }
                }
            }
            runOnUiThread(this::refresh);
        }).start();
    }

    /** the games built here since, taken in as an added one is. */
    private void takeBuilt() {
        List<File> built = new ArrayList<>();
        for (File volume : volumes()) {
            File[] found = Folders.games(volume).listFiles((dir, name) -> name.startsWith(".built-"));
            if (found != null) {
                Collections.addAll(built, found);
            }
        }
        built.removeIf(this::waits);
        if (built.isEmpty()) {
            return;
        }
        inBackground("Adding", progress -> withCleanUp(() -> {
            for (File folder : built) {
                File incoming = new File(folder.getParentFile(), ".incoming");
                deleteAll(incoming);
                if (!folder.renameTo(incoming)) {
                    throw new IOException("could not take in " + folder.getName());
                }
                settle(incoming);
            }
            return built.size() == 1 ? "Added the game built here" : "Added " + built.size() + " games built here";
        }));
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        // several files picked come as clip data, not as the data
        if (request == IMPORT_AMIIBO && result == RESULT_OK && data != null) {
            List<Uri> picked = new ArrayList<>();
            if (data.getClipData() != null) {
                for (int i = 0; i < data.getClipData().getItemCount(); i++) {
                    picked.add(data.getClipData().getItemAt(i).getUri());
                }
            } else if (data.getData() != null) {
                picked.add(data.getData());
            }
            File game = new File(prefs().getString("amiibo_for", ""));
            inBackground("Adding", progress -> importAmiibo(picked, game));
            return;
        }
        if (result != RESULT_OK || data == null || data.getData() == null) {
            return;
        }
        Uri uri = data.getData();
        if (request == ADD_FOLDER) {
            inBackground("Adding", progress -> withCleanUp(() -> added(importFolder(uri, progress))));
        } else if (request == EXPORT_FOLDER) {
            File game = new File(prefs().getString("exporting", ""));
            inBackground("Copying", progress -> exportGame(uri, game, progress));
        } else if (request == ADD_PACK) {
            inBackground("Adding", progress -> withCleanUp(() -> added(importPack(uri, progress))));
        } else if (request == BUILD_FOLDER) {
            try {
                getContentResolver().takePersistableUriPermission(uri, Intent.FLAG_GRANT_READ_URI_PERMISSION);
            } catch (SecurityException ignored) {
                // read while the app runs
            }
            prefs().edit().putString("build_folder", uri.toString()).apply();
            scanFolder(uri);
        } else if (request == IMPORT_CHEATS) {
            File game = new File(prefs().getString("cheats_for", ""));
            inBackground("Adding", progress -> {
                String said = importCheats(uri, game);
                runOnUiThread(() -> {
                    if (game.equals(shownGame)) {
                        showGame(shownGame, gamePart);
                    }
                });
                return said;
            });
        } else if (request == IMPORT_TEXTURES) {
            File game = new File(prefs().getString("textures_for", ""));
            inBackground("Adding", progress -> {
                String said = importTextures(uri, game, progress);
                runOnUiThread(() -> {
                    if (game.equals(shownGame)) {
                        showGame(shownGame, gamePart);
                    }
                });
                return said;
            });
        } else if (request == IMPORT_MOD) {
            File game = new File(prefs().getString("mod_for", ""));
            inBackground("Adding", progress -> {
                String said = importMod(uri, game, progress);
                runOnUiThread(() -> {
                    if (game.equals(shownGame)) {
                        showGame(shownGame, gamePart);
                    }
                });
                return said;
            });
        } else if (request == IMPORT_FILTERS) {
            inBackground("Adding", progress -> {
                String said = importFilters(uri, progress);
                runOnUiThread(() -> {
                    if (tab == SETTINGS && "Display".equals(category)) {
                        showSettings("Display");
                    }
                });
                return said;
            });
        } else if (request == IMPORT_SAVE) {
            File game = new File(prefs().getString("save_for", ""));
            inBackground("Adding", progress -> importSave(uri, game, progress));
        } else if (request == IMPORT_DRIVER) {
            inBackground("Adding", progress -> {
                String said;
                try {
                    Drivers.choose(this, Drivers.install(this, uri));
                    said = "Driver installed";
                } catch (Drivers.NotDriver error) {
                    said = "Not a driver";
                }
                runOnUiThread(() -> {
                    if (tab == SETTINGS && "Device".equals(category)) {
                        showSettings("Device");
                    }
                });
                return said;
            });
        } else if (request == PICK_KEYS) {
            inBackground("Adding", progress -> {
                InputStream in = getContentResolver().openInputStream(uri);
                if (in == null) {
                    throw new IOException("could not open it");
                }
                copy(in, keysFile(), "the keys", -1, null);
                return "Added your console's keys";
            });
        }
    }

    private interface Progress {
        void at(String what, long done, long total);
    }

    private interface Work {
        /** what to tell the person when it is done. */
        String run(Progress progress) throws IOException;
    }

    private static String added(int count) {
        return count == 0 ? "No game there: pick the Pocket Native folder the kit made" : count == 1 ? "Added a game" : "Added " + count + " games";
    }

    /** runs work off the main thread with a progress bar, then says how it went. */
    private void inBackground(String title, Work work) {
        LinearLayout box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setPadding(dp(24), dp(16), dp(24), dp(16));
        TextView label = new TextView(this);
        label.setText("Copying...");
        ProgressBar bar = new ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal);
        bar.setMax(1000);
        box.addView(label);
        box.addView(bar);
        AlertDialog dialog = new AlertDialog.Builder(this).setTitle(title).setView(box).setCancelable(false).show();
        new Thread(() -> {
            String outcome;
            try {
                outcome = work.run((what, done, total) -> runOnUiThread(() -> {
                    label.setText(what);
                    bar.setProgress(total > 0 ? (int) (done * 1000 / total) : 0);
                }));
            } catch (IOException error) {
                outcome = "That did not work: " + error.getMessage();
            }
            String shown = outcome;
            runOnUiThread(() -> {
                dialog.dismiss();
                if (shown != null) {
                Toast.makeText(this, shown, Toast.LENGTH_LONG).show();
            }
                refresh();
            });
        }).start();
    }

    /** a document in a picked tree: its id, name, kind and size. */
    private static final class Document {
        String id;
        String name;
        boolean folder;
        long size;
        /** where it is in the folder picked, and its folder's id. */
        String path, parent;
    }

    private List<Document> children(Uri tree, String parent) {
        List<Document> found = new ArrayList<>();
        Uri uri = DocumentsContract.buildChildDocumentsUriUsingTree(tree, parent);
        String[] columns = {
            DocumentsContract.Document.COLUMN_DOCUMENT_ID,
            DocumentsContract.Document.COLUMN_DISPLAY_NAME,
            DocumentsContract.Document.COLUMN_MIME_TYPE,
            DocumentsContract.Document.COLUMN_SIZE
        };
        try (Cursor cursor = getContentResolver().query(uri, columns, null, null, null)) {
            while (cursor != null && cursor.moveToNext()) {
                Document document = new Document();
                document.id = cursor.getString(0);
                document.name = cursor.getString(1);
                document.folder = DocumentsContract.Document.MIME_TYPE_DIR.equals(cursor.getString(2));
                document.size = cursor.isNull(3) ? -1 : cursor.getLong(3);
                found.add(document);
            }
        }
        return found;
    }

    /**
     * every game folder in a picked tree, a few levels down: the kit's whole
     * output works too, laid out as 0.7.0's kit lays it out or as before.
     */
    private int importFolder(Uri tree, Progress progress) throws IOException {
        List<List<Document>> found = new ArrayList<>();
        findGames(tree, DocumentsContract.getTreeDocumentId(tree), 0, found);
        for (List<Document> game : found) {
            Document rom = null, code = null, font = null, update = null, dlc = null;
            List<Document> mii = new ArrayList<>();
            for (Document document : game) {
                if ("game.3ds".equals(document.name)) {
                    rom = document;
                } else if ("game.update.3ds".equals(document.name)) {
                    update = document;
                } else if ("game.dlc.cia".equals(document.name)) {
                    dlc = document;
                } else if ("title.so".equals(document.name)) {
                    code = document;
                } else if ("shared_font.bin".equals(document.name)) {
                    font = document;
                } else if (miiParts(document.name)) {
                    mii.add(document);
                }
            }
            File incoming = incoming();
            copy(open(tree, rom.id), new File(incoming, "game.3ds"), "game.3ds", rom.size, progress);
            copy(open(tree, code.id), new File(incoming, "title.so"), "title.so", code.size, progress);
            if (font != null) {
                copy(open(tree, font.id), new File(new File(incoming, "sysdata"), "shared_font.bin"), "system font", font.size, progress);
            }
            if (update != null) {
                copy(open(tree, update.id), new File(incoming, "game.update.3ds"), "its update", update.size, progress);
            }
            if (dlc != null) {
                copy(open(tree, dlc.id), new File(incoming, "game.dlc.cia"), "its DLC", dlc.size, progress);
            }
            for (Document document : game) {
                if (document.name.startsWith("vertex/")) {
                    copy(open(tree, document.id), new File(incoming, document.name), "the game's shader list", document.size, progress);
                } else if (document.name.startsWith("mods/")) {
                    copy(open(tree, document.id), new File(incoming, document.name), "its mods", document.size, progress);
                }
            }
            for (Document parts : mii) {
                copy(open(tree, parts.id), new File(new File(incoming, "sysdata"), parts.name), "Mii parts", parts.size, progress);
            }
            settle(incoming);
        }
        return found.size();
    }

    private void findGames(Uri tree, String parent, int depth, List<List<Document>> found) {
        List<Document> here = children(tree, parent);
        boolean rom = false, code = false;
        Document games = null, roms = null, mods = null;
        for (Document document : here) {
            rom |= "game.3ds".equals(document.name);
            code |= "title.so".equals(document.name);
            games = document.folder && Folders.GAMES.equals(document.name) ? document : games;
            roms = document.folder && Folders.ROMS.equals(document.name) ? document : roms;
            mods = document.folder && "mods".equals(document.name) ? document : mods;
        }
        if (rom && code) {
            found.add(gameFiles(tree, here));
            return;
        }
        if (games != null && roms != null) {
            // the builds in games, Download Play's children in its folder
            // there, each one's ROM in roms as <title id>.3ds
            List<Document> builds = new ArrayList<>(), romFiles = children(tree, roms.id);
            for (Document folder : children(tree, games.id)) {
                if (folder.folder && DOWNLOAD_PLAY.equals(folder.name)) {
                    for (Document child : children(tree, folder.id)) {
                        if (child.folder && !child.name.startsWith(".")) {
                            builds.add(child);
                        }
                    }
                } else if (folder.folder && !folder.name.startsWith(".")) {
                    builds.add(folder);
                }
            }
            for (Document build : builds) {
                List<Document> inside = children(tree, build.id);
                Document image = null;
                for (Document file : romFiles) {
                    image = !file.folder && (build.name + ".3ds").equals(file.name) ? file : image;
                }
                if (image == null || inside.stream().noneMatch(file -> !file.folder && "title.so".equals(file.name))) {
                    continue;
                }
                List<Document> files = gameFiles(tree, inside);
                Document named = new Document();
                named.id = image.id;
                named.name = "game.3ds";
                named.size = image.size;
                files.add(named);
                // its update and DLC beside its ROM, and the mods it was built with
                for (Document file : romFiles) {
                    for (String kind : new String[] {".update.3ds", ".dlc.cia"}) {
                        if (!file.folder && (build.name + kind).equals(file.name)) {
                            Document extra = new Document();
                            extra.id = file.id;
                            extra.name = "game" + kind;
                            extra.size = file.size;
                            files.add(extra);
                        }
                    }
                }
                for (Document folder : mods == null ? Collections.<Document>emptyList() : children(tree, mods.id)) {
                    if (folder.folder && folder.name.equals(build.name)) {
                        packFiles(tree, folder.id, "mods/", 0, files);
                    }
                }
                found.add(files);
            }
            return;
        }
        if (depth < 4) {
            for (Document document : here) {
                if (document.folder) {
                    findGames(tree, document.id, depth + 1, found);
                }
            }
        }
    }

    /** a game's files in its folder, with the system font in sysdata beside them and the shaders the kit found in the game in vertex. */
    private List<Document> gameFiles(Uri tree, List<Document> here) {
        List<Document> files = new ArrayList<>(here);
        for (Document document : here) {
            if (document.folder && "sysdata".equals(document.name)) {
                files.addAll(children(tree, document.id));
            } else if (document.folder && "vertex".equals(document.name)) {
                for (Document shader : children(tree, document.id)) {
                    shader.name = "vertex/" + shader.name;
                    files.add(shader);
                }
            }
        }
        return files;
    }

    /**
     * a game laid out as the kit lays it out, with this version's Pocket Native
     * for handhelds: a handheld runs it from its ports, another phone adds it
     * as a folder the kit built.
     */
    private String exportGame(Uri tree, File game, Progress progress) throws IOException {
        String id = game.getName();
        File code = codeFor(id), root = Folders.root(game), rom = Folders.rom(root, id), saves = Folders.saves(root, id);
        if (!here(game) || !code.isFile()) {
            throw new IOException("the game is not all there, build it again");
        }
        File engine = handheld(progress);
        String top = folder(tree, DocumentsContract.getTreeDocumentId(tree), Folders.FOLDER);
        putTree(tree, folder(tree, top, Folders.ENGINE), engine, null, progress);
        String into = folder(tree, folder(tree, top, Folders.GAMES), id);
        put(tree, into, "title.so", new FileInputStream(code), code.length(), progress);
        // what the handheld reads, and of what playing made the saves, the
        // shaders it learned and its settings, not logs or this phone's leftovers
        List<String> kept = new ArrayList<>(java.util.Arrays.asList("sysdata", "vertex", "title.hints", "name.txt", "icon.png"));
        for (String name : GAME_FILES) {
            if (name.startsWith("banner.")) {
                kept.add(name);
            }
        }
        putTree(tree, into, game, kept, progress);
        put(tree, folder(tree, top, Folders.ROMS), id + ".3ds", new FileInputStream(rom), rom.length(), progress);
        File update = Folders.update(root, id);
        if (update.isFile()) {
            put(tree, folder(tree, top, Folders.ROMS), id + ".update.3ds", new FileInputStream(update), update.length(), progress);
        }
        File dlc = Folders.dlc(root, id);
        if (dlc.isFile()) {
            put(tree, folder(tree, top, Folders.ROMS), id + ".dlc.cia", new FileInputStream(dlc), dlc.length(), progress);
        }
        if (saves.isDirectory()) {
            putTree(tree, folder(tree, folder(tree, top, Folders.SAVES), id), saves, java.util.Arrays.asList("user", "shaders.txt", "settings.toml"), progress);
        }
        String named = name(game).replace(": ", " - ").replaceAll("[\\\\/:*?\"<>|'!$`]", "");
        byte[] launcher = ("#!/bin/bash\nd=\"$(dirname \"$0\")\"; [ -f \"$d/engine/run\" ] || d=\"$d/Pocket Native\"\nexec bash \"$d/engine/run\" " + id + "\n").getBytes(StandardCharsets.UTF_8);
        put(tree, top, (named.trim().isEmpty() ? id : named.trim()) + ".sh", new java.io.ByteArrayInputStream(launcher), launcher.length, progress);
        return "Copied, the Pocket Native folder goes in the handheld's ports";
    }

    /** Pocket Native for handhelds, of this version, its engine folder from its kit on GitHub once. */
    private File handheld(Progress progress) throws IOException {
        String version = version();
        File dir = new File(getFilesDir(), "handheld-" + version);
        if (new File(dir, Folders.ENGINE + "/pocket-native").isFile()) {
            return new File(dir, Folders.ENGINE);
        }
        File part = new File(getFilesDir(), "handheld.part");
        deleteAll(part);
        File engine = new File(part, Folders.ENGINE);
        String prefix = "pocket-native-kit-" + version + "/";
        HttpURLConnection connection = (HttpURLConnection) new URL("https://github.com/whovian64/pocket-native/releases/download/v" + version + "/pocket-native-kit-" + version + ".zip").openConnection();
        if (connection.getResponseCode() != HttpURLConnection.HTTP_OK) {
            throw new IOException("there's no Pocket Native " + version + " for handhelds to download");
        }
        String root = part.getCanonicalPath() + File.separator;
        try (ZipInputStream zip = new ZipInputStream(new java.io.BufferedInputStream(connection.getInputStream()))) {
            ZipEntry entry;
            while ((entry = zip.getNextEntry()) != null) {
                String name = entry.getName().startsWith(prefix) ? entry.getName().substring(prefix.length()) : "";
                // as the kit lays the folder out: the drivers in theirs, the scripts without .sh
                String to = name.startsWith("titles/") ? name
                        : name.startsWith("bin/aarch64/") ? name.substring("bin/aarch64/".length())
                        : name.matches("scripts/device/(run|migrate|power|3ds)\\.sh") ? name.substring("scripts/device/".length(), name.length() - ".sh".length())
                        : name.equals("LICENSE") || name.equals("CREDITS.md") || name.equals("assets/fonts/OFL.txt") ? name.substring(name.lastIndexOf('/') + 1)
                        : "";
                File file = new File(engine, to);
                if (to.isEmpty() || entry.isDirectory() || !file.getCanonicalPath().startsWith(root)) {
                    continue;
                }
                copy(zip, file, "Pocket Native for handhelds", -1, progress);
            }
        }
        // one an earlier build of this version left without its engine folder goes
        if (!new File(engine, "pocket-native").isFile() || !deleted(dir) || !part.renameTo(dir)) {
            deleteAll(part);
            throw new IOException("the kit for handhelds came without Pocket Native");
        }
        return new File(dir, Folders.ENGINE);
    }

    /** a folder's document in a picked tree, made when it isn't there. */
    private String folder(Uri tree, String parent, String name) throws IOException {
        for (Document document : children(tree, parent)) {
            if (document.folder && name.equals(document.name)) {
                return document.id;
            }
        }
        Uri made = DocumentsContract.createDocument(getContentResolver(), DocumentsContract.buildDocumentUriUsingTree(tree, parent), DocumentsContract.Document.MIME_TYPE_DIR, name);
        if (made == null) {
            throw new IOException("could not make " + name);
        }
        return DocumentsContract.getDocumentId(made);
    }

    /** a file into a picked tree, over the one by its name there. */
    private void put(Uri tree, String parent, String name, InputStream in, long size, Progress progress) throws IOException {
        Uri file = null;
        for (Document document : children(tree, parent)) {
            if (!document.folder && name.equals(document.name)) {
                file = DocumentsContract.buildDocumentUriUsingTree(tree, document.id);
            }
        }
        if (file == null) {
            file = DocumentsContract.createDocument(getContentResolver(), DocumentsContract.buildDocumentUriUsingTree(tree, parent), "application/octet-stream", name);
        }
        try (InputStream from = in; OutputStream out = file == null ? null : getContentResolver().openOutputStream(file, "wt")) {
            if (out == null) {
                throw new IOException("could not write " + name);
            }
            byte[] buffer = new byte[1 << 20];
            long done = 0, shown = 0;
            int read;
            while ((read = from.read(buffer)) > 0) {
                out.write(buffer, 0, read);
                done += read;
                if (done - shown > (8 << 20)) {
                    progress.at("Copying " + name, done, size);
                    shown = done;
                }
            }
        }
    }

    /** a folder's files into a picked tree, those kept alone when kept names them by their path in it. */
    private void putTree(Uri tree, String parent, File dir, List<String> kept, Progress progress) throws IOException {
        putTree(tree, parent, dir, "", kept, progress);
    }

    private void putTree(Uri tree, String parent, File dir, String path, List<String> kept, Progress progress) throws IOException {
        File[] inside = dir.listFiles();
        for (File file : inside == null ? new File[0] : inside) {
            String at = path + file.getName();
            // a kept folder with none of its own named in kept goes whole
            boolean within = kept == null || kept.contains(at) || kept.stream().anyMatch(name -> at.startsWith(name + "/") && kept.stream().noneMatch(other -> other.startsWith(name + "/")));
            if (!within) {
                continue;
            }
            if (file.isDirectory()) {
                putTree(tree, folder(tree, parent, file.getName()), file, at + "/", kept, progress);
            } else {
                put(tree, parent, file.getName(), new FileInputStream(file), file.length(), progress);
            }
        }
    }

    private InputStream open(Uri tree, String id) throws IOException {
        InputStream in = getContentResolver().openInputStream(DocumentsContract.buildDocumentUriUsingTree(tree, id));
        if (in == null) {
            throw new IOException("could not open it");
        }
        return in;
    }

    /**
     * a pack file: a zip of a game's folder as the kit builds it, title.so,
     * sysdata/shared_font.bin and vertex/, in any folder inside it, and its
     * ROM as game.3ds or as roms/<title id>.3ds. Download Play's children in
     * it are left out.
     */
    private int importPack(Uri uri, Progress progress) throws IOException {
        InputStream raw = getContentResolver().openInputStream(uri);
        if (raw == null) {
            throw new IOException("could not open it");
        }
        File incoming = incoming();
        boolean rom = false, code = false;
        try (ZipInputStream zip = new ZipInputStream(raw)) {
            ZipEntry entry;
            while ((entry = zip.getNextEntry()) != null) {
                String name = new File(entry.getName()).getName();
                if (("/" + entry.getName()).contains("/" + DOWNLOAD_PLAY + "/")) {
                    continue;
                }
                if ("game.3ds".equals(name) || name.matches("[0-9A-Fa-f]{16}\\.3ds") && !Folders.isChild(name)) {
                    copy(zip, new File(incoming, "game.3ds"), name, entry.getSize(), progress);
                    rom = true;
                } else if ("title.so".equals(name)) {
                    copy(zip, new File(incoming, name), name, entry.getSize(), progress);
                    code = true;
                } else if ("shared_font.bin".equals(name)) {
                    copy(zip, new File(new File(incoming, "sysdata"), name), "system font", entry.getSize(), progress);
                } else if (entry.getName().contains("/vertex/") && !entry.isDirectory()) {
                    copy(zip, new File(new File(incoming, "vertex"), name), "the game's shader list", entry.getSize(), progress);
                } else if (miiParts(name)) {
                    copy(zip, new File(new File(incoming, "sysdata"), name), "Mii parts", entry.getSize(), progress);
                }
            }
        }
        if (!rom || !code) {
            deleteAll(incoming);
            return 0;
        }
        settle(incoming);
        return 1;
    }

    /** the Mii parts the kit puts beside the system font, experimental. */
    private static boolean miiParts(String name) {
        return "CFL_Res.dat".equals(name) || "CFL_Res.placeholder.dat".equals(name);
    }

    private interface Adding {
        String run() throws IOException;
    }

    /** adding a game, the folder it was coming into gone if it failed. */
    private String withCleanUp(Adding adding) throws IOException {
        synchronized (INCOMING) {
            layOut();
            try {
                return adding.run();
            } catch (IOException error) {
                for (File volume : volumes()) {
                    deleteAll(new File(Folders.games(volume), ".incoming"));
                }
                throw error;
            }
        }
    }

    /** the one .incoming folder, a game coming in at a time. */
    private static final Object INCOMING = new Object();

    /** an empty folder to copy a game into, on the volume games go on. */
    private File incoming() throws IOException {
        List<File> volumes = volumes();
        if (volumes.isEmpty()) {
            throw new IOException("no storage to put it on");
        }
        File folder = new File(Folders.games(volumes.get(0)), ".incoming");
        deleteAll(folder);
        if (!folder.mkdirs()) {
            throw new IOException("could not make " + folder);
        }
        return folder;
    }

    /** the build folder on another storage of the game coming in to folder, null without one. */
    private File elsewhere(File folder) throws IOException {
        String id = titleId(new File(folder, "game.3ds"));
        for (File volume : volumes()) {
            File there = Folders.game(volume, id);
            if (!volume.equals(Folders.root(folder)) && here(there)) {
                return there;
            }
        }
        return null;
    }

    /** whether a game built here waits to be taken in: it runs from another storage, where its saves go. */
    private boolean waits(File folder) {
        try {
            File old = elsewhere(folder);
            return old != null && playing(old);
        } catch (IOException error) {
            // settle says what is wrong with it
            return false;
        }
    }

    /** an incoming game in its place: its folder named by its title id, its code read only in the app's own storage. */
    private void settle(File incoming) throws IOException {
        moving = true;
        try {
            if (waits(incoming)) {
                throw new IOException("close the game first, its saves move with it");
            }
            settleStill(incoming);
        } finally {
            moving = false;
        }
    }

    /** settle, once the game doesn't run and can't start. */
    private void settleStill(File incoming) throws IOException {
        String id = titleId(new File(incoming, "game.3ds"));
        File code = codeFor(id);
        code.getParentFile().mkdirs();
        // the old code stays until the new is all there
        File part = new File(code.getPath() + ".part");
        part.delete();
        File copied = new File(incoming, "title.so");
        try (InputStream in = new FileInputStream(copied)) {
            copy(in, part, "title.so", copied.length(), null);
        }
        part.setReadOnly();
        // what the engine translated beside the old code goes
        dropCode(id, ".so", ".so.part", ".hints");
        if (!part.renameTo(code)) {
            part.delete();
            throw new IOException("could not put the game's code in place");
        }
        copied.delete();
        File mark = new File(incoming, "title.whole");
        if (mark.isFile()) {
            try (InputStream in = new FileInputStream(mark)) {
                copy(in, new File(code.getParentFile(), id + ".whole"), mark.getName(), mark.length(), null);
            }
            mark.delete();
        }
        File rom = new File(incoming, "game.3ds");
        banner(rom, incoming);
        File root = Folders.root(incoming), folder = Folders.game(root, id);
        // a Download Play child, in Download Play's folder
        if (Folders.isChild(id)) {
            File shown = Folders.game(root, DOWNLOAD_PLAY);
            shown.mkdirs();
            try (OutputStream out = new FileOutputStream(new File(shown, "name.txt"))) {
                out.write("Download Play\n".getBytes(StandardCharsets.UTF_8));
            }
        }
        File roms = Folders.rom(root, id);
        roms.getParentFile().mkdirs();
        // its update and DLC beside its ROM, one from before gone with a build
        // without; the mods it was built with put in, the ones it had kept
        File update = new File(incoming, "game.update.3ds"), beside = Folders.update(root, id);
        beside.delete();
        if (update.isFile() && !update.renameTo(beside)) {
            throw new IOException("could not move its update");
        }
        File dlc = new File(incoming, "game.dlc.cia"), dlcBeside = Folders.dlc(root, id);
        dlcBeside.delete();
        if (dlc.isFile() && !dlc.renameTo(dlcBeside)) {
            throw new IOException("could not move its DLC");
        }
        File[] mods = new File(incoming, "mods").listFiles();
        for (File mod : mods == null ? new File[0] : mods) {
            File there = new File(Folders.mods(root, id), mod.getName());
            there.getParentFile().mkdirs();
            if (there.exists()) {
                new File(there, "off").delete();
            } else if (!mod.renameTo(there)) {
                throw new IOException("could not move its mod " + mod.getName());
            }
        }
        deleteAll(new File(incoming, "mods"));
        if (folder.isDirectory()) {
            // a game added again: its ROM and build replaced, what playing made stays
            if (!rom.renameTo(roms)) {
                throw new IOException("could not move its ROM");
            }
            for (String name : GAME_FILES) {
                File old = new File(folder, name);
                deleteAll(old);
                File fresh = new File(incoming, name);
                if (fresh.exists() && !fresh.renameTo(old)) {
                    throw new IOException("could not move " + name);
                }
            }
            deleteAll(incoming);
            return;
        }
        // one on another storage moves here, its saves and settings copied
        // whole before it goes: two of them would each have their own saves.
        // what this storage has of its own already stays, the old one's too
        File old = elsewhere(incoming);
        List<File> taken = new ArrayList<>();
        if (old != null) {
            File[] inside = old.listFiles();
            if (inside == null) {
                throw new IOException("could not read " + old);
            }
            for (File child : inside) {
                if (!GAME_FILES.contains(child.getName()) && !child.getName().equals("game.3ds")) {
                    place(child, new File(incoming, child.getName()), null);
                }
            }
            File[] there = Folders.played(Folders.root(old), id), here = Folders.played(root, id);
            for (int i = 0; i < there.length; i++) {
                if (there[i].exists() && !here[i].exists()) {
                    File whole = new File(here[i].getParentFile(), "." + here[i].getName() + ".part");
                    place(there[i], whole, null);
                    if (!whole.renameTo(here[i])) {
                        deleteAll(whole);
                        throw new IOException("could not move its " + here[i].getParentFile().getName());
                    }
                    taken.add(there[i]);
                }
            }
        }
        if (!rom.renameTo(roms)) {
            throw new IOException("could not move its ROM");
        }
        if (!incoming.renameTo(folder)) {
            throw new IOException("could not move it into place");
        }
        if (old != null) {
            deleteAll(old);
            Folders.rom(Folders.root(old), id).delete();
            Folders.update(Folders.root(old), id).delete();
            Folders.dlc(Folders.root(old), id).delete();
            for (File gone : taken) {
                deleteAll(gone);
            }
        }
    }

    /** in copied to a file, its folders made, for Builder. */
    static void copyFile(InputStream in, File to) throws IOException {
        copy(in, to, "", -1, null);
    }

    private static void copy(InputStream in, File to, String what, long total, Progress progress) throws IOException {
        to.getParentFile().mkdirs();
        byte[] buffer = new byte[1 << 20];
        long done = 0, shown = 0;
        try (FileOutputStream out = new FileOutputStream(to)) {
            int read;
            while ((read = in.read(buffer)) > 0) {
                out.write(buffer, 0, read);
                done += read;
                if (progress != null && done - shown > (8 << 20)) {
                    progress.at("Copying " + what, done, total);
                    shown = done;
                }
            }
            // on the storage before anything it was copied from goes
            out.getFD().sync();
        }
        if (!(in instanceof ZipInputStream)) {
            in.close();
        }
    }

    /** deleteAll, true once it is gone. */
    private static boolean deleted(File file) {
        deleteAll(file);
        return !file.exists();
    }

    static void deleteAll(File file) {
        File[] inside = file.listFiles();
        if (inside != null) {
            for (File child : inside) {
                deleteAll(child);
            }
        }
        file.delete();
    }

    /** the title id in a decrypted .3ds's header, as 16 hex digits. */
    private static String titleId(File rom) throws IOException {
        try (RandomAccessFile in = new RandomAccessFile(rom, "r")) {
            byte[] header = new byte[0x110];
            in.readFully(header);
            if (header[0x100] != 'N' || header[0x101] != 'C' || header[0x102] != 'S' || header[0x103] != 'D') {
                throw new IOException("game.3ds is not a decrypted .3ds");
            }
            long id = 0;
            for (int i = 7; i >= 0; i--) {
                id = (id << 8) | (header[0x108 + i] & 0xFF);
            }
            return String.format("%016X", id);
        }
    }

    /** name.txt and icon.png from the game's SMDH, and its 3D banner and jingle, when it has them. */
    private static void banner(File rom, File folder) {
        try (RandomAccessFile in = new RandomAccessFile(rom, "r")) {
            long first = u32(in, 0x120) * 0x200;
            byte[] magic = new byte[4];
            in.seek(first + 0x100);
            in.readFully(magic);
            if (!"NCCH".equals(new String(magic, StandardCharsets.US_ASCII))) {
                return;
            }
            long exefs = first + u32(in, first + 0x1A0) * 0x200;
            for (int entry = 0; entry < 10; entry++) {
                byte[] name = new byte[8];
                in.seek(exefs + entry * 16);
                in.readFully(name);
                long offset = u32(in, exefs + entry * 16 + 8);
                if (new String(name, StandardCharsets.US_ASCII).startsWith("banner")) {
                    byte[] cbmd = new byte[(int) u32(in, exefs + entry * 16 + 12)];
                    in.seek(exefs + 0x200 + offset);
                    in.readFully(cbmd);
                    banner3d(cbmd, folder);
                    continue;
                }
                if (!new String(name, StandardCharsets.US_ASCII).startsWith("icon")) {
                    continue;
                }
                byte[] smdh = new byte[0x36C0];
                in.seek(exefs + 0x200 + offset);
                in.readFully(smdh);
                if (smdh[0] != 'S' || smdh[1] != 'M' || smdh[2] != 'D' || smdh[3] != 'H') {
                    continue;
                }
                for (int language : new int[] {1, 0}) {
                    int at = 0x8 + language * 0x200;
                    String title = new String(smdh, at, 0x80, StandardCharsets.UTF_16LE).split("\0")[0].trim().replaceAll("\\s+", " ");
                    String full = new String(smdh, at + 0x80, 0x100, StandardCharsets.UTF_16LE).split("\0")[0].trim().replaceAll("\\s+", " ");
                    if (full.length() > title.length() && full.startsWith(title.replaceAll("\u2026$", ""))) {
                        title = full;
                    }
                    if (!title.isEmpty()) {
                        try (OutputStream out = new FileOutputStream(new File(folder, "name.txt"))) {
                            out.write(title.getBytes(StandardCharsets.UTF_8));
                        }
                        break;
                    }
                }
                // the large icon: 48x48 RGB565, in 8x8 tiles, each in Morton order
                int[] pixels = new int[48 * 48];
                for (int index = 0; index < 48 * 48; index++) {
                    int tile = index / 64, inside = index % 64;
                    int x = (tile % 6) * 8, y = (tile / 6) * 8;
                    for (int bit = 0; bit < 3; bit++) {
                        x += ((inside >> (2 * bit)) & 1) << bit;
                        y += ((inside >> (2 * bit + 1)) & 1) << bit;
                    }
                    int value = (smdh[0x24C0 + index * 2] & 0xFF) | ((smdh[0x24C0 + index * 2 + 1] & 0xFF) << 8);
                    int r = (value >> 11) & 31, g = (value >> 5) & 63, b = value & 31;
                    pixels[y * 48 + x] = Color.rgb((r << 3) | (r >> 2), (g << 2) | (g >> 4), (b << 3) | (b >> 2));
                }
                Bitmap icon = Bitmap.createBitmap(pixels, 48, 48, Bitmap.Config.ARGB_8888);
                try (OutputStream out = new FileOutputStream(new File(folder, "icon.png"))) {
                    icon.compress(Bitmap.CompressFormat.PNG, 100, out);
                }
            }
        } catch (IOException ignored) {
        }
    }

    /** banner.bin as it is, its models as .cgfx and its jingle as .bcwav and .wav. */
    private static void banner3d(byte[] cbmd, File folder) throws IOException {
        save(new File(folder, "banner.bin"), cbmd);
        if (cbmd.length < 0x88 || !"CBMD".equals(new String(cbmd, 0, 4, StandardCharsets.US_ASCII))) {
            return;
        }
        for (int index = -1; index < REGIONS.length; index++) {
            int offset = le32(cbmd, index < 0 ? 0x8 : 0xC + index * 4);
            byte[] model = offset > 0 && offset < cbmd.length ? lz11(cbmd, offset) : null;
            if (model != null) {
                save(new File(folder, index < 0 ? "banner.cgfx" : "banner." + REGIONS[index] + ".cgfx"), model);
            }
        }
        int at = le32(cbmd, 0x84);
        if (at > 0 && at + 0x40 <= cbmd.length && "CWAV".equals(new String(cbmd, at, 4, StandardCharsets.US_ASCII))) {
            byte[] cwav = java.util.Arrays.copyOfRange(cbmd, at, at + Math.min(le32(cbmd, at + 0xC), cbmd.length - at));
            save(new File(folder, "banner.bcwav"), cwav);
            try {
                wav(cwav, new File(folder, "banner.wav"));
            } catch (ArrayIndexOutOfBoundsException broken) {
                new File(folder, "banner.wav").delete();
            }
        }
    }

    private static byte[] lz11(byte[] in, int at) {
        if ((in[at] & 0xFF) != 0x11) {
            return null;
        }
        int size = le32(in, at) >>> 8;
        at += 4;
        if (size == 0) {
            size = le32(in, at);
            at += 4;
        }
        byte[] out = new byte[size];
        int done = 0;
        try {
            while (done < size) {
                int flags = in[at++] & 0xFF;
                for (int bit = 0x80; bit != 0 && done < size; bit >>= 1) {
                    if ((flags & bit) == 0) {
                        out[done++] = in[at++];
                        continue;
                    }
                    int first = in[at] & 0xFF, second = in[at + 1] & 0xFF, length, distance;
                    if (first >> 4 == 0) {
                        length = ((first & 0xF) << 4 | second >> 4) + 0x11;
                        distance = ((second & 0xF) << 8 | (in[at + 2] & 0xFF)) + 1;
                        at += 3;
                    } else if (first >> 4 == 1) {
                        int third = in[at + 2] & 0xFF;
                        length = ((first & 0xF) << 12 | second << 4 | third >> 4) + 0x111;
                        distance = ((third & 0xF) << 8 | (in[at + 3] & 0xFF)) + 1;
                        at += 4;
                    } else {
                        length = (first >> 4) + 1;
                        distance = ((first & 0xF) << 8 | second) + 1;
                        at += 2;
                    }
                    for (int i = 0; i < length && done < size; i++, done++) {
                        out[done] = out[done - distance];
                    }
                }
            }
        } catch (ArrayIndexOutOfBoundsException broken) {
            return null;
        }
        return out;
    }

    /** the jingle as 16-bit PCM: DSP-ADPCM, PCM16 or PCM8. */
    private static void wav(byte[] cwav, File path) throws IOException {
        int info = -1, data = -1, end = -1;
        for (int entry = 0; entry < Math.min(le16(cwav, 0x10), 4); entry++) {
            int kind = le16(cwav, 0x14 + entry * 12), offset = le32(cwav, 0x18 + entry * 12);
            if (kind == 0x7000) {
                info = offset + 8;
            } else if (kind == 0x7001) {
                data = offset + 8;
                end = Math.min(offset + le32(cwav, 0x1C + entry * 12), cwav.length);
            }
        }
        if (info < 0 || data < 0) {
            return;
        }
        int encoding = cwav[info] & 0xFF, rate = le32(cwav, info + 4), count = le32(cwav, info + 12), table = info + 0x14, channels = le32(cwav, table);
        if (encoding > 2 || channels < 1 || channels > 2 || rate <= 0 || count <= 0) {
            return;
        }
        short[][] decoded = new short[channels][count];
        int frames = count;
        for (int channel = 0; channel < channels; channel++) {
            int about = table + le32(cwav, table + 8 + channel * 8), start = data + le32(cwav, about + 4), made = 0;
            if (encoding == 2) {
                int coefficients = about + le32(cwav, about + 0xC);
                long old = 0, older = 0;
                for (int frame = start; frame < end && made < count; frame += 8) {
                    int scale = 1 << (cwav[frame] & 0xF), index = cwav[frame] >> 4 & 7;
                    long first = (short) le16(cwav, coefficients + index * 4), second = (short) le16(cwav, coefficients + index * 4 + 2);
                    for (int at = frame + 1; at < frame + 8 && at < end; at++) {
                        for (int shift = 4; shift >= 0 && made < count; shift -= 4) {
                            int nibble = cwav[at] >> shift & 0xF;
                            long sample = Math.max(-32768, Math.min(32767, ((nibble >= 8 ? nibble - 16 : nibble) * (long) scale * 2048 + first * old + second * older) >> 11));
                            older = old;
                            old = sample;
                            decoded[channel][made++] = (short) sample;
                        }
                    }
                }
            } else {
                for (int at = start; made < count && at + encoding < end; at += encoding + 1) {
                    decoded[channel][made++] = encoding == 1 ? (short) le16(cwav, at) : (short) (cwav[at] * 256);
                }
            }
            frames = Math.min(frames, made);
        }
        java.nio.ByteBuffer out = java.nio.ByteBuffer.allocate(44 + frames * channels * 2).order(java.nio.ByteOrder.LITTLE_ENDIAN);
        out.put("RIFF".getBytes(StandardCharsets.US_ASCII)).putInt(36 + frames * channels * 2).put("WAVEfmt ".getBytes(StandardCharsets.US_ASCII));
        out.putInt(16).putShort((short) 1).putShort((short) channels).putInt(rate).putInt(rate * channels * 2).putShort((short) (channels * 2)).putShort((short) 16);
        out.put("data".getBytes(StandardCharsets.US_ASCII)).putInt(frames * channels * 2);
        for (int i = 0; i < frames; i++) {
            for (short[] samples : decoded) {
                out.putShort(samples[i]);
            }
        }
        save(path, out.array());
    }

    private static int le16(byte[] bytes, int at) {
        return (bytes[at] & 0xFF) | (bytes[at + 1] & 0xFF) << 8;
    }

    private static int le32(byte[] bytes, int at) {
        return le16(bytes, at) | le16(bytes, at + 2) << 16;
    }

    private static void save(File file, byte[] bytes) throws IOException {
        try (OutputStream out = new FileOutputStream(file)) {
            out.write(bytes);
        }
    }

    private static long u32(RandomAccessFile in, long at) throws IOException {
        in.seek(at);
        byte[] bytes = new byte[4];
        in.readFully(bytes);
        return (bytes[0] & 0xFFL) | ((bytes[1] & 0xFFL) << 8) | ((bytes[2] & 0xFFL) << 16) | ((bytes[3] & 0xFFL) << 24);
    }

    /** the profiles in the app, unpacked into its own storage once a version. */
    private void unpackProfiles() {
        File titles = new File(getFilesDir(), "titles");
        String version = version();
        if (version.equals(prefs().getString("profiles", "")) && titles.isDirectory()) {
            return;
        }
        deleteAll(titles);
        try {
            unpackAssets("titles", titles);
            prefs().edit().putString("profiles", version).apply();
        } catch (IOException ignored) {
        }
    }

    /** the assets in path, folders and all, into to. */
    private void unpackAssets(String path, File to) throws IOException {
        String[] inside = getAssets().list(path);
        if (inside == null || inside.length == 0) {
            try (InputStream in = getAssets().open(path)) {
                copy(in, to, path, -1, null);
            }
            return;
        }
        for (String name : inside) {
            unpackAssets(path + "/" + name, new File(to, name));
        }
    }

    // ---- settings

    private SharedPreferences prefs() {
        return getSharedPreferences("launcher", Context.MODE_PRIVATE);
    }

    private File oneScreen() {
        return new File(new File(getFilesDir(), "config"), "one-screen");
    }

    private interface Fill {
        void fill(LinearLayout page);
    }

    /** a page in Settings: its name, a line on what's in it, and what fills it. */
    private static final class Category {
        final String name, about;
        final Fill fill;

        Category(String name, String about, Fill fill) {
            this.name = name;
            this.about = about;
            this.fill = fill;
        }
    }

    /** Settings' pages, as listed. Device holds what goes for every game on this device. */
    private List<Category> categories() {
        return java.util.Arrays.asList(
                new Category("Display", "Orientation, aspect ratio, resolution, smooth scaling, screens, filters", this::display),
                new Category("Device", "Touch controls and graphics", this::device),
                new Category("Games and storage", "Where games are kept, the games' logs", this::storage),
                new Category("About", "Pocket Native " + version() + (updateOut == null ? ", updates" : ", " + updateOut + " is out"), this::about));
    }

    /** Settings, the list of its pages, or the one named. */
    private void showSettings(String name) {
        int y = tab == SETTINGS && name != null && name.equals(category) ? settingsPage.getScrollY() : 0;
        Category shown = KEYBOARD.equals(name) ? new Category(KEYBOARD, "", this::keyboard) : null;
        for (Category each : categories()) {
            if (each.name.equals(name)) {
                shown = each;
            }
        }
        category = shown == null ? null : name;
        showTab(SETTINGS);
        LinearLayout page = page();
        if (shown == null) {
            page.addView(title("Settings", null));
            for (Category each : categories()) {
                page.addView(row(each.name, each.about, v -> showSettings(each.name)));
            }
        } else {
            page.addView(title(shown.name, v -> showSettings(KEYBOARD.equals(name) ? "Device" : null)));
            shown.fill.fill(page);
        }
        settingsPage.removeAllViews();
        settingsPage.addView(page);
        settingsPage.post(() -> settingsPage.scrollTo(0, y));
    }

    private void display(LinearLayout page) {
        String[] orientations = {"auto", "landscape", "portrait"};
        page.addView(choice("Orientation", "How games are held. Auto turns with the device.",
                new String[] {"Auto", "Landscape", "Portrait"},
                indexOf(orientations, prefs().getString("orientation", "auto")), true,
                which -> prefs().edit().putString("orientation", orientations[which]).apply()));
        String[] aspects = {"Original", "Integer", "FourThree", "SixteenTen", "SixteenNine", "Stretch"};
        page.addView(choice("Aspect ratio", "The screens' shape: as on the 3DS, scaled by whole pixels, the top one wider or narrower, or both stretched to fill.",
                new String[] {"Original", "Integer scale", "4:3", "16:10", "16:9", "Stretch"},
                indexOf(aspects, setting("aspect", "\"Original\"").replace("\"", "")), true,
                which -> putSetting("aspect", "\"" + aspects[which] + "\"")));
        String[] resolutions = {"0.5x", "0.75x", "Native", "2x", "3x", "4x", "5x", "6x", "7x", "8x", "9x", "10x"};
        String[] times = {"0.5", "0.75", "1.0", "2.0", "3.0", "4.0", "5.0", "6.0", "7.0", "8.0", "9.0", "10.0"};
        int resolution = 2;
        try {
            double set = Double.parseDouble(setting("resolution", "1.0"));
            resolution = set < 0.625 ? 0 : set < 1 ? 1 : (int) Math.min(Math.round(set) + 1, times.length - 1);
        } catch (NumberFormatException ignored) {
        }
        page.addView(choice("Resolution", "How sharp the 3D is drawn, times the 3DS's own. Higher takes more of the GPU.",
                resolutions, resolution, true, which -> putSetting("resolution", times[which])));
        page.addView(choice("Smooth scaling", "Blends the pixels as the screens are scaled to fit. Off is sharper, with uneven pixels.",
                new String[] {"On", "Off"}, "false".equals(setting("smooth", "true")) ? 1 : 0, true,
                which -> putSetting("smooth", which == 0 ? "true" : "false")));
        boolean second = getSystemService(DisplayManager.class).getDisplays(DisplayManager.DISPLAY_CATEGORY_PRESENTATION).length > 0;
        page.addView(choice("Screens", second ? "With a second display, the bottom screen can go on it by itself." : "For handhelds with a second display. This one has one.",
                new String[] {"Bottom on the second", "Both on this one"}, oneScreen().exists() ? 1 : 0, second,
                which -> {
                    File flag = oneScreen();
                    if (which == 0) {
                        flag.delete();
                    } else {
                        flag.getParentFile().mkdirs();
                        try {
                            new FileOutputStream(flag).close();
                        } catch (IOException ignored) {
                        }
                    }
                }));
        page.addView(heading("Filters"));
        page.addView(button("Import filters", v -> startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE), IMPORT_FILTERS)), across());
        page.addView(help("Pick a folder of RetroArch, Dolphin, Citra or Azahar shaders (.glsl, .glslp, .slang, .slangp). Choose one in game: Menu > Settings > Filter."));
        List<File> added = importedFilters();
        boolean any = !added.isEmpty();
        Button delete = button("Delete filters", v -> deleteFilters(added));
        delete.setEnabled(any);
        delete.setAlpha(any ? 1f : 0.4f);
        page.addView(delete, across());
        page.addView(help(any ? "Remove a folder you imported." : "No filters imported yet."));
        page.addView(note("Changes take effect the next time a game starts. More settings are in the menu in game, the Menu button or Back."));
    }

    private void deleteFilters(List<File> added) {
        String[] names = new String[added.size()];
        for (int i = 0; i < names.length; i++) {
            names[i] = added.get(i).getName();
        }
        new AlertDialog.Builder(this).setTitle("Delete filters")
                .setItems(names, (list, which) -> new AlertDialog.Builder(this).setTitle("Delete " + names[which] + "?")
                        .setMessage("Games using a filter from it show without one.")
                        .setPositiveButton("Delete", (dialog, button) -> {
                            deleteAll(added.get(which));
                            showSettings("Display");
                        })
                        .setNegativeButton("Cancel", null).show())
                .setNegativeButton("Cancel", null).show();
    }

    private void device(LinearLayout page) {
        page.addView(choice("Touch controls", "Buttons and a circle pad on the screen. They hide while a gamepad is used.",
                new String[] {"On", "Off"}, "false".equals(setting("touch_controls", "true")) ? 1 : 0, true,
                which -> putSetting("touch_controls", which == 0 ? "true" : "false")));
        String[] solid = {"10%", "20%", "40%", "60%", "80%", "100%"};
        page.addView(choice("Controls opacity", "How solid the on-screen buttons look.", solid, indexOf(solid, setting("touch_solid", "20") + "%"), true,
                which -> putSetting("touch_solid", solid[which].replace("%", ""))));
        page.addView(help("To move and size them, Edit touch controls is in the menu in game, the Menu button or Back, for the way the phone is held then."));
        page.addView(button(KEYBOARD, v -> showSettings(KEYBOARD)), across());
        page.addView(heading("Graphics"));
        boolean turnip = turnip();
        boolean vulkan = Drivers.vulkan(this, turnip);
        String why = Drivers.crashedHere(this, turnip) ? "Vulkan crashed last time, using OpenGL ES." : "Vulkan may be faster on some devices.";
        page.addView(choice("Graphics API", why, new String[] {"OpenGL ES", "Vulkan"}, vulkan ? 1 : 0, true,
                which -> {
                    try {
                        Drivers.useRenderer(this, which == 1 ? "vulkan" : "gles");
                    } catch (IOException error) {
                        Toast.makeText(this, "That did not work: " + error.getMessage(), Toast.LENGTH_LONG).show();
                    }
                    showSettings("Device");
                }));
        if (adreno()) {
            List<String> drivers = Drivers.list(this);
            if (vulkan) {
                String[] labels = new String[drivers.size()];
                for (int i = 0; i < labels.length; i++) {
                    labels[i] = Drivers.label(this, drivers.get(i));
                }
                page.addView(pick("GPU driver", "Vulkan driver to use.", labels, drivers.indexOf(Drivers.chosen(this, turnip)), which -> {
                    try {
                        Drivers.choose(this, drivers.get(which));
                    } catch (IOException error) {
                        Toast.makeText(this, "That did not work: " + error.getMessage(), Toast.LENGTH_LONG).show();
                    }
                }));
            }
            page.addView(button("Import driver", v -> startActivityForResult(openable(), IMPORT_DRIVER)), across());
            page.addView(help("Pick a driver .zip or .so file."));
            boolean added = drivers.size() > 2;
            Button delete = button("Delete driver", v -> deleteDriver());
            delete.setEnabled(added);
            delete.setAlpha(added ? 1f : 0.4f);
            page.addView(delete, across());
            page.addView(help(added ? "Remove a driver you added." : "No drivers added yet."));
        }
        page.addView(note("Changes take effect the next time a game starts. More settings are in the menu in game."));
    }

    private static final String KEYBOARD = "Keyboard keys";

    /** the inputs a keyboard's keys press, by keyboard.txt's names and the page's. */
    private static final String[] INPUTS = {"A", "B", "X", "Y", "L", "R", "ZL", "ZR", "Start", "Select",
            "Up", "Down", "Left", "Right", "CircleUp", "CircleDown", "CircleLeft", "CircleRight", "Menu"};
    private static final String[] INPUT_NAMES = {"A", "B", "X", "Y", "L", "R", "ZL", "ZR", "Start", "Select",
            "D-pad up", "D-pad down", "D-pad left", "D-pad right",
            "Circle Pad up", "Circle Pad down", "Circle Pad left", "Circle Pad right", "Menu"};

    /** keycode and input without the file, as the game takes them then. */
    private static final int[][] KEYBOARD_DEFAULTS = {
            {android.view.KeyEvent.KEYCODE_A, 0}, {android.view.KeyEvent.KEYCODE_S, 1},
            {android.view.KeyEvent.KEYCODE_Z, 2}, {android.view.KeyEvent.KEYCODE_X, 3},
            {android.view.KeyEvent.KEYCODE_Q, 4}, {android.view.KeyEvent.KEYCODE_W, 5},
            {android.view.KeyEvent.KEYCODE_1, 6}, {android.view.KeyEvent.KEYCODE_2, 7},
            {android.view.KeyEvent.KEYCODE_M, 8}, {android.view.KeyEvent.KEYCODE_ENTER, 8},
            {android.view.KeyEvent.KEYCODE_N, 9},
            {android.view.KeyEvent.KEYCODE_DPAD_UP, 10}, {android.view.KeyEvent.KEYCODE_DPAD_DOWN, 11},
            {android.view.KeyEvent.KEYCODE_DPAD_LEFT, 12}, {android.view.KeyEvent.KEYCODE_DPAD_RIGHT, 13}};

    private File keyboardFile() {
        return new File(new File(getFilesDir(), "config"), "keyboard.txt");
    }

    /** keycode to input, the file's or the defaults. */
    private java.util.TreeMap<Integer, Integer> keyboardKeys() {
        java.util.TreeMap<Integer, Integer> keys = new java.util.TreeMap<>();
        File file = keyboardFile();
        if (!file.exists()) {
            for (int[] pair : KEYBOARD_DEFAULTS) {
                keys.put(pair[0], pair[1]);
            }
            return keys;
        }
        try {
            for (String line : new String(java.nio.file.Files.readAllBytes(file.toPath()), StandardCharsets.UTF_8).split("\n")) {
                String[] parts = line.split("=", 2);
                int input = parts.length == 2 ? java.util.Arrays.asList(INPUTS).indexOf(parts[1].trim()) : -1;
                if (input >= 0 && parts[0].trim().matches("\\d{1,9}")) {
                    keys.put(Integer.parseInt(parts[0].trim()), input);
                }
            }
        } catch (IOException ignored) {
        }
        return keys;
    }

    private void saveKeyboard(java.util.TreeMap<Integer, Integer> keys) {
        StringBuilder text = new StringBuilder();
        for (int input = 0; input < INPUTS.length; input++) {
            for (java.util.Map.Entry<Integer, Integer> key : keys.entrySet()) {
                if (key.getValue() == input) {
                    text.append(key.getKey()).append('=').append(INPUTS[input]).append('\n');
                }
            }
        }
        File file = keyboardFile();
        file.getParentFile().mkdirs();
        try (FileOutputStream out = new FileOutputStream(file)) {
            out.write(text.toString().getBytes(StandardCharsets.UTF_8));
        } catch (IOException error) {
            Toast.makeText(this, "Could not save the setting: " + error.getMessage(), Toast.LENGTH_LONG).show();
        }
    }

    private static String keyName(int code) {
        switch (code) {
            case android.view.KeyEvent.KEYCODE_DPAD_UP:
                return "Up arrow";
            case android.view.KeyEvent.KEYCODE_DPAD_DOWN:
                return "Down arrow";
            case android.view.KeyEvent.KEYCODE_DPAD_LEFT:
                return "Left arrow";
            case android.view.KeyEvent.KEYCODE_DPAD_RIGHT:
                return "Right arrow";
            case android.view.KeyEvent.KEYCODE_ESCAPE:
                return "Esc";
            default:
                String words = android.view.KeyEvent.keyCodeToString(code).replaceFirst("^KEYCODE_", "").replace('_', ' ').toLowerCase(java.util.Locale.ROOT);
                return words.isEmpty() ? "?" : Character.toUpperCase(words.charAt(0)) + words.substring(1);
        }
    }

    /** from a keyboard, not a gamepad, whose keys come with the keyboard's bit too. */
    private static boolean typed(android.view.KeyEvent event) {
        int source = event.getSource();
        return (source & 0x100) != 0 && (source & 0x400) == 0;
    }

    private void keyboard(LinearLayout page) {
        java.util.TreeMap<Integer, Integer> keys = keyboardKeys();
        for (int i = 0; i < INPUTS.length; i++) {
            int input = i;
            List<String> names = new ArrayList<>();
            for (java.util.Map.Entry<Integer, Integer> key : keys.entrySet()) {
                if (key.getValue() == input) {
                    names.add(keyName(key.getKey()));
                }
            }
            if (INPUTS[i].equals("Menu")) {
                names.add(keyName(android.view.KeyEvent.KEYCODE_ESCAPE));
            }
            LinearLayout line = new LinearLayout(this);
            line.setOrientation(LinearLayout.HORIZONTAL);
            line.setGravity(Gravity.CENTER_VERTICAL);
            line.setPadding(dp(16), dp(12), dp(16), 0);
            line.addView(text(INPUT_NAMES[i], 17, Color.WHITE), new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
            line.addView(button(names.isEmpty() ? "None" : String.join(", ", names), v -> pressKey(keys, input)), new LinearLayout.LayoutParams(dp(160), dp(48)));
            page.addView(line);
        }
        page.addView(button("Reset to defaults", v -> {
            keyboardFile().delete();
            showSettings(KEYBOARD);
        }), across());
        page.addView(note("Changes take effect the next time a game starts."));
    }

    /** the next key from a keyboard onto the input, taken off any other; Back or Esc cancels. */
    private void pressKey(java.util.TreeMap<Integer, Integer> keys, int input) {
        AlertDialog dialog = new AlertDialog.Builder(this).setTitle("Press a key").setMessage(INPUT_NAMES[input])
                .setNegativeButton("Cancel", null).create();
        dialog.setOnKeyListener((shown, code, event) -> {
            if (code == android.view.KeyEvent.KEYCODE_ESCAPE) {
                if (event.getAction() == android.view.KeyEvent.ACTION_UP) {
                    dialog.cancel();
                }
                return true;
            }
            if (!typed(event) || event.isSystem() || android.view.KeyEvent.isGamepadButton(code) || code == android.view.KeyEvent.KEYCODE_UNKNOWN) {
                return false;
            }
            if (event.getAction() == android.view.KeyEvent.ACTION_DOWN && event.getRepeatCount() == 0) {
                keys.values().removeIf(each -> each == input);
                keys.put(code, input);
                saveKeyboard(keys);
                dialog.dismiss();
                showSettings(KEYBOARD);
            }
            return true;
        });
        dialog.show();
    }

    /** an added driver gone, picked from a list and asked about first; the built-in one stays. */
    private void deleteDriver() {
        List<String> added = new ArrayList<>(Drivers.list(this));
        added.remove("system");
        added.remove(Drivers.BUILT_IN);
        String[] labels = new String[added.size()];
        for (int i = 0; i < labels.length; i++) {
            labels[i] = Drivers.label(this, added.get(i));
        }
        new AlertDialog.Builder(this).setTitle("Delete driver")
                .setItems(labels, (list, which) -> new AlertDialog.Builder(this).setTitle("Delete " + labels[which] + "?")
                        .setMessage("Games using it switch to the system driver.")
                        .setPositiveButton("Delete", (dialog, button) -> {
                            try {
                                Drivers.delete(this, added.get(which));
                            } catch (IOException error) {
                                Toast.makeText(this, "That did not work: " + error.getMessage(), Toast.LENGTH_LONG).show();
                            }
                            showSettings("Device");
                        })
                        .setNegativeButton("Cancel", null).show())
                .setNegativeButton("Cancel", null).show();
    }

    /** whether the GPU is an Adreno, as GL names it to the game, asked once. */
    private static Boolean adreno;

    private static boolean adreno() {
        if (adreno == null) {
            String renderer = glRenderer();
            adreno = renderer.contains("Adreno");
            turnip = Drivers.turnipDraws(renderer);
        }
        return adreno;
    }

    /** whether Turnip draws on the GPU, which makes Vulkan with it the default. */
    private static Boolean turnip;

    private static boolean turnip() {
        adreno();
        return turnip;
    }

    /** GL_RENDERER, from a context made for it and let go. */
    private static String glRenderer() {
        EGLDisplay display = EGL14.eglGetDisplay(EGL14.EGL_DEFAULT_DISPLAY);
        int[] version = new int[2];
        if (display == EGL14.EGL_NO_DISPLAY || !EGL14.eglInitialize(display, version, 0, version, 1)) {
            return "";
        }
        int[] wanted = {EGL14.EGL_RENDERABLE_TYPE, EGL14.EGL_OPENGL_ES2_BIT, EGL14.EGL_SURFACE_TYPE, EGL14.EGL_PBUFFER_BIT, EGL14.EGL_NONE};
        EGLConfig[] configs = new EGLConfig[1];
        int[] found = new int[1];
        if (!EGL14.eglChooseConfig(display, wanted, 0, configs, 0, 1, found, 0) || found[0] < 1) {
            return "";
        }
        EGLContext context = EGL14.eglCreateContext(display, configs[0], EGL14.EGL_NO_CONTEXT, new int[] {EGL14.EGL_CONTEXT_CLIENT_VERSION, 2, EGL14.EGL_NONE}, 0);
        EGLSurface surface = EGL14.eglCreatePbufferSurface(display, configs[0], new int[] {EGL14.EGL_WIDTH, 1, EGL14.EGL_HEIGHT, 1, EGL14.EGL_NONE}, 0);
        String renderer = null;
        if (context != EGL14.EGL_NO_CONTEXT && surface != EGL14.EGL_NO_SURFACE && EGL14.eglMakeCurrent(display, surface, surface, context)) {
            renderer = GLES20.glGetString(GLES20.GL_RENDERER);
            EGL14.eglMakeCurrent(display, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_SURFACE, EGL14.EGL_NO_CONTEXT);
        }
        if (surface != EGL14.EGL_NO_SURFACE) {
            EGL14.eglDestroySurface(display, surface);
        }
        if (context != EGL14.EGL_NO_CONTEXT) {
            EGL14.eglDestroyContext(display, context);
        }
        return renderer == null ? "" : renderer;
    }

    private void storage(LinearLayout page) {
        List<File> volumes = volumes();
        List<String> keys = new ArrayList<>(), labels = new ArrayList<>();
        for (android.os.storage.StorageVolume volume : getSystemService(android.os.storage.StorageManager.class).getStorageVolumes()) {
            String key = volume.isPrimary() ? "primary" : String.valueOf(volume.getUuid());
            for (File dir : volumes) {
                if (key.equals(volumeOf(dir)) && !keys.contains(key)) {
                    keys.add(key);
                    labels.add(volume.isPrimary() ? "Internal storage" : volume.getDescription(this));
                }
            }
        }
        String copied = "Added games are copied there, so the files you added them from can be deleted.";
        if (keys.size() > 1) {
            page.addView(choice("Storage for new games", copied, labels.toArray(new String[0]), Math.max(0, keys.indexOf(volumeOf(volumes.get(0)))), true,
                    which -> prefs().edit().putString("games_on", keys.get(which)).apply()));
        } else {
            page.addView(help(volumes.isEmpty() ? "There's no storage to put games on." : "New games go in " + volumes.get(0).getPath() + ". " + copied));
        }
        page.addView(Environment.isExternalStorageManager()
                ? button("Move games into the PocketNative folder", v -> {
                    if (gameProcess() != 0 || busyBuilding()) {
                        Toast.makeText(this, gameProcess() != 0 ? "Close the game first, its saves move too" : "Wait for the build to finish", Toast.LENGTH_LONG).show();
                    } else {
                        inBackground("Moving", this::moveGames);
                    }
                })
                : button("Keep games in a PocketNative folder", v -> new AlertDialog.Builder(this).setTitle("A PocketNative folder")
                        .setMessage("Games and their saves go in a PocketNative folder on your storage, where a file manager can reach them. Android asks you to let Pocket Native manage all files for that.")
                        .setPositiveButton("Continue", (dialog, which) -> {
                            askedForFiles = true;
                            startActivity(new Intent(android.provider.Settings.ACTION_MANAGE_APP_ALL_FILES_ACCESS_PERMISSION, Uri.parse("package:" + getPackageName())));
                        })
                        .setNegativeButton("Cancel", null).show()), across());
        page.addView(help("Games and their saves in a PocketNative folder on your storage, where a file manager can reach them."));
        page.addView(button("Copy game logs to Downloads", v -> copyLogs()), across());
        page.addView(help("The last played game's logs, as pocket-native-logs.txt, to send with a report."));
    }

    private void about(LinearLayout page) {
        TextView name = text("Pocket Native " + version(), 17, Color.WHITE);
        name.setPadding(dp(16), dp(16), dp(16), 0);
        page.addView(name);
        if (updateOut != null) {
            page.addView(help("Pocket Native " + updateOut + " is out."));
            Button update = button("Update", v -> update());
            update.setBackground(highlight(BLUE, LIGHT_BLUE));
            page.addView(update, across());
        } else {
            page.addView(button("Look for an update", v -> update()), across());
        }
        page.addView(help("Downloads the newest release from GitHub and installs it, after asking. Your games and saves stay."));
    }

    // ---- the pages' parts

    private LinearLayout page() {
        LinearLayout page = new LinearLayout(this);
        page.setOrientation(LinearLayout.VERTICAL);
        page.setPadding(0, 0, 0, dp(24));
        return page;
    }

    /** a page's name, with Back before it on a page under another. */
    private View title(String words, View.OnClickListener back) {
        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setPadding(dp(16), dp(8), dp(16), dp(4));
        if (back != null) {
            LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(dp(88), dp(40));
            params.setMargins(0, 0, dp(12), 0);
            row.addView(button("Back", back), params);
        }
        TextView name = text(words, 22, Color.WHITE);
        name.setMaxLines(2);
        name.setEllipsize(android.text.TextUtils.TruncateAt.END);
        row.addView(name, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        return row;
    }

    /** a line that opens a page: its name, and what's there under it. */
    private View row(String name, String about, View.OnClickListener open) {
        LinearLayout box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.VERTICAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setPadding(dp(16), dp(10), dp(16), dp(10));
        row.setMinimumHeight(dp(64));
        row.setBackground(highlight(Color.TRANSPARENT));
        row.setFocusable(true);
        row.setClickable(true);
        row.setOnClickListener(open);
        TextView title = text(name, 18, Color.WHITE);
        title.setPadding(0, 0, 0, 0);
        row.addView(title);
        if (!about.isEmpty()) {
            TextView under = text(about, 13, 0xFF999999);
            under.setPadding(0, dp(2), 0, 0);
            row.addView(under);
        }
        box.addView(row);
        View line = new View(this);
        line.setBackgroundColor(0xFF202020);
        box.addView(line, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 1));
        return box;
    }

    /** a button across the page, in from its edges. */
    private LinearLayout.LayoutParams across() {
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(48));
        params.setMargins(dp(16), dp(16), dp(16), 0);
        return params;
    }

    /** what a button or a page is for, small and grey. */
    private TextView help(String words) {
        TextView view = text(words, 13, 0xFF999999);
        view.setPadding(dp(16), dp(6), dp(16), 0);
        return view;
    }

    private TextView note(String words) {
        TextView view = text(words, 13, 0xFF777777);
        view.setPadding(dp(16), dp(20), dp(16), 0);
        return view;
    }

    /** a group of settings' name. */
    private TextView heading(String words) {
        TextView view = text(words, 15, LIGHT_BLUE);
        view.setPadding(dp(16), dp(24), dp(16), 0);
        return view;
    }

    /**
     * the last game's logs, shader list and missing code, and why Android ended
     * the app lately, into Downloads as pocket-native-logs.txt.
     */
    private void copyLogs() {
        new Thread(() -> {
            StringBuilder text = new StringBuilder("Pocket Native " + version() + ", " + Build.MANUFACTURER + " " + Build.MODEL + ", Android " + Build.VERSION.RELEASE + "\n");
            for (android.app.ApplicationExitInfo exit : getSystemService(ActivityManager.class).getHistoricalProcessExitReasons(null, 0, 10)) {
                text.append(exit.getProcessName()).append(" ended ").append(new java.util.Date(exit.getTimestamp())).append(", reason ").append(exit.getReason())
                        .append(", status ").append(exit.getStatus()).append(", ").append(exit.getDescription()).append('\n');
            }
            // each game's saves, Download Play's and its children's among them
            File last = null;
            for (File volume : volumes()) {
                File[] folders = new File(volume, Folders.SAVES).listFiles();
                for (File folder : folders == null ? new File[0] : folders) {
                    if (new File(folder, "log.txt").lastModified() > (last == null ? 0 : new File(last, "log.txt").lastModified())) {
                        last = folder;
                    }
                }
            }
            List<File> kept = new ArrayList<>();
            if (last != null) {
                for (String name : new String[] {"panic.txt", "log.prev.txt", "log.txt", "child-log.txt", "shaders.txt"}) {
                    kept.add(new File(last, name));
                }
                kept.add(new File(Folders.game(last.getParentFile().getParentFile(), last.getName()), "title.hints"));
            }
            for (File file : kept) {
                if (!file.isFile()) {
                    continue;
                }
                text.append("\n== ").append(last.getName()).append('/').append(file.getName()).append('\n');
                // the end of a long one, where a crash is
                try (RandomAccessFile in = new RandomAccessFile(file, "r")) {
                    long start = Math.max(0, in.length() - (1 << 20));
                    byte[] bytes = new byte[(int) (in.length() - start)];
                    in.seek(start);
                    in.readFully(bytes);
                    text.append(new String(bytes, StandardCharsets.UTF_8));
                } catch (IOException e) {
                    text.append(e).append('\n');
                }
            }
            String said;
            try {
                android.content.ContentResolver resolver = getContentResolver();
                Uri downloads = android.provider.MediaStore.Downloads.EXTERNAL_CONTENT_URI;
                try {
                    resolver.delete(downloads, android.provider.MediaStore.MediaColumns.DISPLAY_NAME + "=?", new String[] {"pocket-native-logs.txt"});
                } catch (SecurityException ignored) {
                    // one an earlier install left, which stays beside the new one
                }
                android.content.ContentValues values = new android.content.ContentValues();
                values.put(android.provider.MediaStore.MediaColumns.DISPLAY_NAME, "pocket-native-logs.txt");
                values.put(android.provider.MediaStore.MediaColumns.MIME_TYPE, "text/plain");
                Uri copy = resolver.insert(downloads, values);
                if (copy == null) {
                    throw new IOException("Downloads took no new file");
                }
                try (OutputStream out = resolver.openOutputStream(copy)) {
                    out.write(text.toString().getBytes(StandardCharsets.UTF_8));
                }
                said = last == null ? "No game log yet, Android's notes copied to Downloads" : "Logs copied to Downloads as pocket-native-logs.txt";
            } catch (IOException e) {
                said = "Could not copy the logs, " + e.getMessage();
            }
            String shown = said;
            runOnUiThread(() -> Toast.makeText(this, shown, Toast.LENGTH_LONG).show());
        }).start();
    }

    private interface Pick {
        void picked(int which);
    }

    /**
     * a setting: its name, what it does, and a button for each choice, three
     * to a row, the one chosen lit.
     */
    private View choice(String title, String help, String[] labels, int chosen, boolean enabled, Pick pick) {
        LinearLayout section = new LinearLayout(this);
        section.setOrientation(LinearLayout.VERTICAL);
        section.setPadding(dp(16), dp(16), dp(16), 0);
        TextView name = new TextView(this);
        name.setText(title);
        name.setTextColor(Color.WHITE);
        name.setTextSize(TypedValue.COMPLEX_UNIT_SP, 17);
        section.addView(name);
        TextView about = new TextView(this);
        about.setText(help);
        about.setTextColor(0xFF999999);
        about.setTextSize(TypedValue.COMPLEX_UNIT_SP, 13);
        if (!help.isEmpty()) {
            section.addView(about);
        }
        List<Button> buttons = new ArrayList<>();
        // as many to a row as fit at 110dp each, the rows even
        int fit = Math.max(2, (getResources().getConfiguration().screenWidthDp - 32) / 110);
        int rows = (labels.length + fit - 1) / fit;
        int across = (labels.length + rows - 1) / rows;
        LinearLayout row = null;
        for (int i = 0; i < labels.length; i++) {
            if (i % across == 0) {
                row = new LinearLayout(this);
                row.setPadding(0, dp(8), 0, 0);
                section.addView(row);
            }
            final int which = i;
            Button button = button(labels[i], v -> {
                for (Button other : buttons) {
                    other.setSelected(other == v);
                }
                pick.picked(which);
            });
            button.setSelected(i == chosen);
            button.setEnabled(enabled);
            button.setAlpha(enabled ? 1f : 0.4f);
            buttons.add(button);
            row.addView(button, weight());
        }
        return section;
    }

    private static int indexOf(String[] values, String value) {
        for (int i = 0; i < values.length; i++) {
            if (values[i].equals(value)) {
                return i;
            }
        }
        return 0;
    }

    /** the settings every game shares, which the menu in game sets too. */
    private File settingsFile() {
        return new File(new File(getFilesDir(), "config"), "settings.toml");
    }

    /** a setting's value as settings.toml has it, quotes and all. */
    private String setting(String key, String fallback) {
        try {
            for (String line : new String(readAll(settingsFile()), StandardCharsets.UTF_8).split("\n")) {
                String[] parts = line.split("=", 2);
                if (parts.length == 2 && parts[0].trim().equals(key)) {
                    return parts[1].trim();
                }
            }
        } catch (IOException ignored) {
        }
        return fallback;
    }

    /** a setting's value into settings.toml, at the top, where no table holds it. */
    private void putSetting(String key, String value) {
        File file = settingsFile();
        List<String> lines = new ArrayList<>();
        try {
            for (String line : new String(readAll(file), StandardCharsets.UTF_8).split("\n")) {
                String[] parts = line.split("=", 2);
                if (!line.isEmpty() && !(parts.length == 2 && parts[0].trim().equals(key))) {
                    lines.add(line);
                }
            }
        } catch (IOException ignored) {
            // none yet, the games' defaults hold
        }
        lines.add(0, key + " = " + value);
        file.getParentFile().mkdirs();
        try (FileOutputStream out = new FileOutputStream(file)) {
            out.write((String.join("\n", lines) + "\n").getBytes(StandardCharsets.UTF_8));
        } catch (IOException error) {
            Toast.makeText(this, "Could not save the setting: " + error.getMessage(), Toast.LENGTH_LONG).show();
        }
    }

    @Override
    public void onConfigurationChanged(Configuration changed) {
        super.onConfigurationChanged(changed);
        // turned: the choices laid out again for the new width
        if (tab == SETTINGS) {
            showSettings(category);
        } else if (tab == GAMES && shownGame != null) {
            showGame(shownGame, gamePart);
        }
    }

    @Override
    public void onBackPressed() {
        if (tab == GAMES && shownGame != null && gamePart != null) {
            showGame(shownGame, null);
        } else if (tab == SETTINGS && category != null) {
            showSettings(KEYBOARD.equals(category) ? "Device" : null);
        } else if (tab != GAMES || shownGame != null) {
            shownGame = null;
            showTab(GAMES);
            refresh();
        } else {
            super.onBackPressed();
        }
    }

    // ---- updating

    private String version() {
        try {
            return getPackageManager().getPackageInfo(getPackageName(), 0).versionName;
        } catch (Exception error) {
            return "0";
        }
    }

    /** whether release version a, as 1.2.3, is newer than b. */
    private static boolean newer(String a, String b) {
        String[] x = a.split("\\."), y = b.split("\\.");
        for (int i = 0; i < Math.max(x.length, y.length); i++) {
            int p = i < x.length ? parse(x[i]) : 0, q = i < y.length ? parse(y[i]) : 0;
            if (p != q) {
                return p > q;
            }
        }
        return false;
    }

    private static int parse(String number) {
        try {
            return Integer.parseInt(number.replaceAll("[^0-9]", ""));
        } catch (NumberFormatException error) {
            return 0;
        }
    }

    /** the latest release on GitHub: its version, and its app's address, null when it has none. */
    private static String[] latestRelease() throws Exception {
        HttpURLConnection connection = (HttpURLConnection) new URL(RELEASES).openConnection();
        connection.setRequestProperty("Accept", "application/vnd.github+json");
        JSONObject release;
        try (InputStream in = connection.getInputStream()) {
            java.io.ByteArrayOutputStream text = new java.io.ByteArrayOutputStream();
            byte[] buffer = new byte[8192];
            int read;
            while ((read = in.read(buffer)) > 0) {
                text.write(buffer, 0, read);
            }
            release = new JSONObject(text.toString("UTF-8"));
        }
        String latest = release.getString("tag_name").replaceFirst("^v", "");
        String apk = null;
        JSONArray assets = release.getJSONArray("assets");
        for (int i = 0; i < assets.length(); i++) {
            JSONObject asset = assets.getJSONObject(i);
            if (asset.getString("name").endsWith(".apk")) {
                apk = asset.getString("browser_download_url");
            }
        }
        return new String[] {latest, apk};
    }

    /** a newer release with an app looked for as the launcher opens, Update in the bar when there is one. */
    private void lookForUpdate() {
        new Thread(() -> {
            try {
                String[] release = latestRelease();
                if (release[1] != null && newer(release[0], version())) {
                    runOnUiThread(() -> {
                        updateOut = release[0];
                        updateBar.setVisibility(View.VISIBLE);
                        if (tab == SETTINGS) {
                            showSettings(category);
                        }
                    });
                }
            } catch (Exception ignored) {
                // offline: Settings, About looks again
            }
        }).start();
    }

    private void update() {
        Toast.makeText(this, "Looking for a new version...", Toast.LENGTH_SHORT).show();
        new Thread(() -> {
            String message = null;
            try {
                String[] release = latestRelease();
                String latest = release[0], apk = release[1];
                if (!newer(latest, version())) {
                    message = "Pocket Native " + version() + " is the latest";
                } else if (apk == null) {
                    message = "Pocket Native " + latest + " is out, but has no Android app yet";
                } else {
                    String url = apk;
                    runOnUiThread(() -> new AlertDialog.Builder(this)
                            .setTitle("Pocket Native " + latest)
                            .setMessage("Download and install it? Your games and saves stay.")
                            .setPositiveButton("Update", (dialog, which) -> download(url))
                            .setNegativeButton("Not now", null)
                            .show());
                }
            } catch (Exception error) {
                message = "Could not reach GitHub: " + error.getMessage();
            }
            String shown = message;
            if (shown != null) {
                runOnUiThread(() -> Toast.makeText(this, shown, Toast.LENGTH_LONG).show());
            }
        }).start();
    }

    private void download(String url) {
        inBackground("Updating", progress -> {
            HttpURLConnection connection = (HttpURLConnection) new URL(url).openConnection();
            File apk = new File(getCacheDir(), "update.apk");
            try (InputStream in = connection.getInputStream()) {
                copy(in, apk, "the update", connection.getContentLengthLong(), progress);
            }
            PackageInstaller installer = getPackageManager().getPackageInstaller();
            int id = installer.createSession(new PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL));
            try (PackageInstaller.Session session = installer.openSession(id)) {
                try (OutputStream out = session.openWrite("pocket-native.apk", 0, apk.length()); InputStream in = new FileInputStream(apk)) {
                    byte[] buffer = new byte[1 << 20];
                    int read;
                    while ((read = in.read(buffer)) > 0) {
                        out.write(buffer, 0, read);
                    }
                    session.fsync(out);
                }
                Intent done = new Intent(this, Launcher.class).setAction("installed");
                PendingIntent pending = PendingIntent.getActivity(this, 0, done, PendingIntent.FLAG_MUTABLE | PendingIntent.FLAG_UPDATE_CURRENT);
                session.commit(pending.getIntentSender());
            }
            return null;
        });
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        laidOut(() -> playShortcut(intent));
        // the installer asks the person first, through the intent it sends back
        if ("installed".equals(intent.getAction())
                && intent.getIntExtra(PackageInstaller.EXTRA_STATUS, 0) == PackageInstaller.STATUS_PENDING_USER_ACTION) {
            Intent confirm = (Intent) intent.getParcelableExtra(Intent.EXTRA_INTENT);
            if (confirm != null) {
                startActivity(confirm);
            }
        }
    }
}
