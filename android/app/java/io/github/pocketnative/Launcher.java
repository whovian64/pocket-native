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
import android.graphics.drawable.Drawable;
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
import android.widget.GridView;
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
    /** what the deck says while there are no games. */
    private String emptyText = "";
    private int tab = GAMES;
    /** the tabs along the foot, and the pages they open side by side: the games', Build's, Settings'. */
    private TabBar tabs;
    private FrameLayout body, gamesHolder;
    private View[] pages;
    /** the going from tab to tab, for all that moves with it. */
    private Glide glide;
    /** a tab gone to past the one between: that one is left out, the two are side by side. */
    private int skipFrom = -1, skipTo = -1;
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
    /**
     * the screen as a 3DS's two: the deck, what the controls are about, on the
     * other display while the launcher is up, else beside the controls on a
     * wide screen or over them on a narrow one; and the controls, the page over
     * the tabs.
     */
    private LinearLayout root, controls;
    private FrameLayout deckHolder;
    private Deck deck;
    /** the deck on the other display, while it's there. */
    private android.app.Presentation deckScreen;
    private GridView grid;
    private TextView playSub;
    private View playButton, optionsButton;
    /** the game chosen on the grid, played by Play or a second tap. */
    private File chosen;

    @Override
    protected void onCreate(Bundle state) {
        SharedPreferences kept = prefs();
        boolean light = kept.getBoolean("light", false);
        if (light) {
            // the dialogs' too
            setTheme(android.R.style.Theme_DeviceDefault_Light_NoActionBar);
        }
        super.onCreate(state);
        Theme.load(this);
        Theme.light(light);
        Theme.accent(kept.contains("accent_hue") ? Accent.of(kept.getFloat("accent_hue", Accent.HUE), kept.getFloat("accent_strength", Accent.STRENGTH)) : ownBlue());
        // with a second screen built in, the sensor is in the other half
        if (getSystemService(DisplayManager.class).getDisplays(DisplayManager.DISPLAY_CATEGORY_PRESENTATION).length > 0) {
            setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE);
        }
        unpackProfiles();
        root = new LinearLayout(this);
        root.setBackground(Theme.background());
        root.setFitsSystemWindows(true);
        deckHolder = new FrameLayout(this);
        deck = new Deck(this);
        deckHolder.addView(deck);
        controls = new LinearLayout(this);
        controls.setOrientation(LinearLayout.VERTICAL);

        updateBar = new Button(this);
        Theme.mono(updateBar, Theme.LABEL, Theme.SIGNAL, true);
        updateBar.setText("Update");
        updateBar.setBackground(Theme.signal(this));
        updateBar.setOnClickListener(v -> update());
        updateBar.setVisibility(View.GONE);
        updateBar.setStateListAnimator(null);
        updateBar.setMinHeight(0);
        updateBar.setMinimumHeight(0);
        updateBar.setPadding(dp(12), 0, dp(12), 0);
        body = new FrameLayout(this);
        body.setPadding(0, dp(6), 0, 0);
        gamesHolder = new FrameLayout(this);
        LinearLayout page = new LinearLayout(this);
        page.setOrientation(LinearLayout.VERTICAL);
        gamesPage = page;
        gamesHolder.addView(page);
        gamePage = scroller();
        gamesHolder.addView(gamePage);
        body.addView(gamesHolder);
        buildPage = scroller();
        buildTab = new LinearLayout(this);
        buildTab.setOrientation(LinearLayout.VERTICAL);
        buildTab.addView(buildPage, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));
        buildFooter = new FrameLayout(this);
        LinearLayout.LayoutParams footerParams = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(56));
        footerParams.setMargins(dp(10), dp(4), dp(10), dp(10));
        buildTab.addView(buildFooter, footerParams);
        body.addView(buildTab);
        settingsPage = scroller();
        body.addView(settingsPage);
        controls.addView(body, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));
        pages = new View[] {gamesHolder, buildTab, settingsPage};
        glide = new Glide(GAMES, this::place);
        body.addOnLayoutChangeListener((view, l, t, r, b, wasL, wasT, wasR, wasB) -> {
            if (r - l != wasR - wasL) {
                place(glide.at(), glide.going());
            }
        });
        // the tabs along the foot, an update's button after them
        tabs = new TabBar(this, new String[] {"Games", "Build", "Settings"}, this::openTab);
        Glide.motion = prefs().getBoolean("motion", true);
        LinearLayout foot = new LinearLayout(this);
        foot.setGravity(Gravity.CENTER_VERTICAL);
        foot.addView(tabs, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1));
        foot.addView(updateBar, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, dp(38)));
        controls.addView(foot, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(38)));
        root.addView(deckHolder);
        root.addView(controls);

        makeGamesPage(page);
        setContentView(root);
        root.getViewTreeObserver().addOnGlobalFocusChangeListener((was, now) -> focusOn(now));
        if (light && getWindow().getInsetsController() != null) {
            int dark = android.view.WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS | android.view.WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS;
            getWindow().getInsetsController().setSystemBarsAppearance(dark, dark);
        }
        showTab(GAMES);
        refresh();
        if (reopen != null) {
            // made anew in the other colours: back where they were changed
            String back = reopen;
            reopen = null;
            showSettings(back);
        }
        Intent shortcut = getIntent();
        laidOut(() -> playShortcut(shortcut));
        lookForUpdate();
    }

    /**
     * a page that scrolls: its edges fade where there's more, which also keeps
     * what the D-pad is on whole and clear of them, and a thin bar says how far.
     */
    private ScrollView scroller() {
        ScrollView view = new ScrollView(this);
        view.setVerticalFadingEdgeEnabled(true);
        view.setFadingEdgeLength(dp(28));
        view.setVerticalScrollBarEnabled(true);
        view.setScrollbarFadingEnabled(false);
        view.setScrollBarSize(dp(4));
        view.setVerticalScrollbarThumbDrawable(Theme.box(this, Theme.OUTLINE, 2));
        return view;
    }

    // ---- the deck

    /**
     * where the deck goes for the screen's shape: the other display when
     * there's one and the games don't keep both screens on this one; beside
     * the controls when the screen is wide enough to give it a third and keep
     * four tiles across; over the controls on a tall one; else a strip over
     * the games, and none on the other tabs, where the room is the controls'.
     */
    private void arrange() {
        Configuration config = getResources().getConfiguration();
        int wide = config.screenWidthDp, high = config.screenHeightDp;
        boolean other = deckScreen != null;
        boolean beside = !other && wide >= 560 && wide > high * 1.15f;
        root.setOrientation(beside ? LinearLayout.HORIZONTAL : LinearLayout.VERTICAL);
        int deckWide, deckHigh;
        // both displays as one tall window: the deck has the upper one
        boolean stacked = !other && stacked();
        if (other) {
            deckHolder.setVisibility(View.GONE);
            controls.setLayoutParams(new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));
            return;
        } else if (beside) {
            deckWide = Math.max(220, Math.min(340, Math.round(wide * 0.36f)));
            deckHigh = high;
            deckHolder.setLayoutParams(new LinearLayout.LayoutParams(dp(deckWide), ViewGroup.LayoutParams.MATCH_PARENT));
            controls.setLayoutParams(new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1));
        } else {
            deckWide = wide;
            deckHigh = stacked ? high / 2 : high >= 640 ? Math.min(270, Math.round(high * 0.3f)) : Math.max(96, Math.min(160, Math.round(high * 0.26f)));
            deckHolder.setLayoutParams(new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(deckHigh)));
            controls.setLayoutParams(new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));
        }
        // a short screen keeps its room for the controls on the other tabs
        deckHolder.setVisibility(beside || high >= 640 || tab == GAMES ? View.VISIBLE : View.GONE);
    }

    /** the deck on the other display, while the launcher is up. */
    private void showDeckScreen() {
        if (deckScreen != null || oneScreen().exists()) {
            return;
        }
        int own = getWindowManager().getDefaultDisplay().getDisplayId();
        Display other = null;
        for (Display display : getSystemService(DisplayManager.class).getDisplays()) {
            // a built-in screen: not this one, not off, not a private one an app made
            if (display.getDisplayId() != own && display.getState() != Display.STATE_OFF && (display.getFlags() & Display.FLAG_PRIVATE) == 0) {
                other = display;
                break;
            }
        }
        if (other == null) {
            return;
        }
        android.app.Presentation screen = new android.app.Presentation(this, other);
        Deck shown = new Deck(screen.getContext());
        screen.setContentView(shown);
        screen.setCancelable(false);
        android.view.Window window = screen.getWindow();
        if (window != null) {
            // never taking the buttons from the launcher
            window.addFlags(android.view.WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE
                    | android.view.WindowManager.LayoutParams.FLAG_FULLSCREEN);
            window.getDecorView().setSystemUiVisibility(View.SYSTEM_UI_FLAG_FULLSCREEN
                    | View.SYSTEM_UI_FLAG_HIDE_NAVIGATION
                    | View.SYSTEM_UI_FLAG_IMMERSIVE_STICKY);
        }
        try {
            screen.show();
        } catch (android.view.WindowManager.InvalidDisplayException error) {
            android.util.Log.w("PocketNative", "no deck on the other display", error);
            return;
        }
        deckScreen = screen;
        deck = shown;
        place(glide.at(), glide.going());
        arrange();
        updateDeck();
        redrawForDeck();
    }

    /** the other display given back, for a game: the deck back in the launcher. */
    private void hideDeckScreen() {
        if (deckScreen == null) {
            return;
        }
        deckScreen.dismiss();
        deckScreen = null;
        deck = new Deck(this);
        place(glide.at(), glide.going());
        deckHolder.removeAllViews();
        deckHolder.addView(deck);
        arrange();
        updateDeck();
        redrawForDeck();
    }

    /** the pages again for where the deck now is: their help here, or on it. */
    private void redrawForDeck() {
        root.post(() -> {
            buildClutter();
            if (tab == SETTINGS) {
                showSettings(category);
            } else if (tab == GAMES && shownGame != null) {
                showGame(shownGame, gamePart);
            }
        });
    }

    /** a touch tells the deck what it's on, as the D-pad does. */
    @Override
    public boolean dispatchTouchEvent(android.view.MotionEvent event) {
        if (event.getActionMasked() == android.view.MotionEvent.ACTION_DOWN && root != null && deckShown()) {
            View hit = hit(root, Math.round(event.getRawX()), Math.round(event.getRawY()));
            if (hit != null) {
                focusOn(hit);
            }
        }
        return super.dispatchTouchEvent(event);
    }

    /** the innermost shown view at a point on the screen. */
    private static View hit(View view, int x, int y) {
        if (view.getVisibility() != View.VISIBLE) {
            return null;
        }
        int[] at = new int[2];
        view.getLocationOnScreen(at);
        if (x < at[0] || y < at[1] || x >= at[0] + view.getWidth() || y >= at[1] + view.getHeight()) {
            return null;
        }
        if (view instanceof ViewGroup) {
            ViewGroup group = (ViewGroup) view;
            for (int i = group.getChildCount() - 1; i >= 0; i--) {
                View inside = hit(group.getChildAt(i), x, y);
                if (inside != null) {
                    return inside;
                }
            }
        }
        return view;
    }

    @Override
    protected void onPause() {
        super.onPause();
        hideDeckScreen();
    }

    /** a control's story for the deck: what it's about, which of its choices it is, and what it does in a line. */
    private static final class Story {
        String title, text, label = "";
        /** the choice, counted as the setting lists them; -1 for the setting itself. */
        int choice = -1;
        /** the game to build a card is for. */
        Object of;

        Story(String title, String text) {
            this.title = title == null ? "" : title;
            this.text = text == null ? "" : text;
        }
    }

    private final java.util.WeakHashMap<View, Story> details = new java.util.WeakHashMap<>();
    /** what the D-pad is on, or was last touched, and the control itself; null for nothing told. */
    private Story focused;
    private View focusedView;
    /** the last time the deck followed a build's progress, so that it isn't redrawn for every step. */
    private long deckDrawn;

    /** a control's story, for the deck. */
    private <T extends View> T describe(T view, String title, String text) {
        details.put(view, new Story(title, text));
        return view;
    }

    /** one choice's story: its picture is shown when the D-pad is on it, before it's set. */
    private void describeChoice(View view, String title, String text, String label, int choice) {
        Story story = new Story(title, text);
        story.label = label;
        story.choice = choice;
        details.put(view, story);
    }

    /** whether the deck is up to tell what the controls don't. */
    private boolean deckShown() {
        return deckScreen != null || deckHolder.getVisibility() == View.VISIBLE && (root.getOrientation() == LinearLayout.HORIZONTAL || stacked());
    }

    /** whether the deck has room for a picture on this tab, wherever it is. */
    private boolean deckUp() {
        return deckScreen != null || deckHolder.getVisibility() == View.VISIBLE;
    }

    /** the size of a display, sideways. */
    private static int[] sizeOf(Display display) {
        android.graphics.Point size = new android.graphics.Point();
        display.getRealSize(size);
        return new int[] {Math.max(size.x, size.y), Math.min(size.x, size.y)};
    }

    /** both of a handheld's displays given as one window, one over the other, as GammaOS does. */
    private boolean stacked() {
        android.graphics.Point size = new android.graphics.Point();
        getWindowManager().getDefaultDisplay().getRealSize(size);
        return size.y * 2 == size.x * 3;
    }

    /** the width the controls have, in dp. */
    private int controlsWide() {
        int wide = getResources().getConfiguration().screenWidthDp;
        boolean beside = deckScreen == null && deckHolder.getVisibility() == View.VISIBLE && root.getOrientation() == LinearLayout.HORIZONTAL;
        return beside ? wide - Math.round(deckHolder.getLayoutParams().width / getResources().getDisplayMetrics().density) : wide;
    }

    /** the D-pad moved, or a control was touched: the deck shows what it's on. */
    private void focusOn(View view) {
        if (view != null && !within(view, pages[tab])) {
            // a page on its way out, or the tabs: nothing of this page's
            return;
        }
        Story found = null;
        View on = null;
        for (View at = view; at != null && found == null; at = at.getParent() instanceof View ? (View) at.getParent() : null) {
            found = details.get(at);
            on = at;
        }
        if (found == null && view != null && !(view instanceof GridView)) {
            return;
        }
        if (found != focused) {
            focused = found;
            focusedView = on;
            updateDeck();
        }
    }

    /** a page opened: nothing on it told yet. */
    private void newPage() {
        focused = null;
        focusedView = null;
    }

    /** the games' icons, read once each and again when they change. */
    private final Map<String, Bitmap> iconsRead = new HashMap<>();

    private Bitmap iconOf(File game) {
        File file = new File(game, "icon.png");
        String key = file.getPath() + file.lastModified();
        if (!iconsRead.containsKey(key)) {
            iconsRead.put(key, BitmapFactory.decodeFile(file.getPath()));
        }
        return iconsRead.get(key);
    }

    /** when a game was last played: when its log was last written. */
    private String lastPlayed(File game) {
        long at = new File(Folders.saves(Folders.root(game), game.getName()), "log.txt").lastModified();
        if (at == 0) {
            return "Never";
        }
        long days = (System.currentTimeMillis() - at) / 86_400_000L;
        return days < 1 ? "Today" : days < 2 ? "Yesterday" : days < 30 ? days + " days ago" : days < 365 ? days / 30 + " mo ago" : days / 365 + " yr ago";
    }

    /** the storage a file is on, as Android names it. */
    private String storageOf(File file) {
        try {
            android.os.storage.StorageVolume volume = getSystemService(android.os.storage.StorageManager.class).getStorageVolume(file);
            return volume == null ? "This device" : volume.isPrimary() ? "Internal" : volume.getDescription(this);
        } catch (RuntimeException error) {
            return "This device";
        }
    }

    /** a game's own figures: what's added to it and when it was played. */
    private void gameStats(Scene.Model c, File game) {
        int on = 0, all = 0;
        try {
            for (Cheats.Cheat cheat : cheats(game).list) {
                all++;
                on += cheat.enabled ? 1 : 0;
            }
        } catch (IOException | RuntimeException ignored) {
            // none to count
        }
        File[] mods = mods(game).listFiles((java.io.FileFilter) folder -> folder.isDirectory() && !folder.getName().startsWith("."));
        int modsOn = 0;
        for (File mod : mods == null ? new File[0] : mods) {
            modsOn += new File(mod, "off").exists() ? 0 : 1;
        }
        String none = String.valueOf(Theme.QUIET);
        c.stats.add(new String[] {"Last played", lastPlayed(game)});
        c.stats.add(all == 0 ? new String[] {"Cheats", "None", none} : new String[] {"Cheats", on + " of " + all});
        c.stats.add(textures(game).isDirectory() ? new String[] {"Textures", "On", String.valueOf(Theme.OK)} : new String[] {"Textures", "None", none});
        c.stats.add(mods == null || mods.length == 0 ? new String[] {"Mods", "None", none} : new String[] {"Mods", modsOn + " of " + mods.length});
    }

    private void updateDeck() {
        if (deck != null) {
            deck.show(tab, picture());
            deckDrawn = android.os.SystemClock.uptimeMillis();
        }
    }

    /** a setting that's a word, without its quotes. */
    private String word(String key, String fallback) {
        return setting(key, "\"" + fallback + "\"").replace("\"", "");
    }

    /** this device and the settings as they are, for the deck's drawings of it. */
    private Scene.Model deviceNow() {
        Scene.Model m = new Scene.Model();
        DisplayManager manager = getSystemService(DisplayManager.class);
        Display main = manager.getDisplay(Display.DEFAULT_DISPLAY), other = null;
        for (Display display : manager.getDisplays()) {
            if (display.getDisplayId() != Display.DEFAULT_DISPLAY && (display.getFlags() & Display.FLAG_PRIVATE) == 0) {
                other = display;
                break;
            }
        }
        int[] size = sizeOf(main);
        m.mainW = size[0];
        m.mainH = size[1];
        if (stacked()) {
            // the window is both displays, each half of it a display's
            m.mode = Scene.STACKED;
            m.mainW = m.secondW = size[1];
            m.mainH = m.secondH = size[0] / 2;
        } else if (other != null) {
            m.mode = Scene.TWO;
            int[] second = sizeOf(other);
            m.secondW = second[0];
            m.secondH = second[1];
        }
        m.oneScreen = oneScreen().exists();
        m.orientation = Math.max(0, indexOf(ORIENTATIONS, prefs().getString("orientation", "auto")));
        m.aspect = word("aspect", "Original");
        m.layout = screensValue("layout", "BigTop");
        m.corner = screensValue("small_corner", "BottomRight");
        m.smallSize = (int) figure(screensValue("small_size", "35"), 35);
        m.smallSolid = (int) figure(screensValue("small_solid", "75"), 75);
        m.widescreen = word("widescreen", "Auto");
        m.stretched = word("stretched", "Off");
        m.swapped = "true".equals(screensValue("swapped", "false"));
        m.smooth = !"false".equals(setting("smooth", "true"));
        m.touch = !"false".equals(setting("touch_controls", "true"));
        m.solid = (int) figure(setting("touch_solid", "20"), 20);
        m.resolution = figure(setting("resolution", "1.0"), 1);
        return m;
    }

    private static float figure(String raw, float fallback) {
        try {
            return Float.parseFloat(raw);
        } catch (NumberFormatException error) {
            return fallback;
        }
    }

    /** the storages games can go on and how full each is, the one new ones go on picked. */
    private void storages(Scene.Model m) {
        String now = volumes().isEmpty() ? null : volumeOf(volumes().get(0));
        for (android.os.storage.StorageVolume volume : getSystemService(android.os.storage.StorageManager.class).getStorageVolumes()) {
            String key = volume.isPrimary() ? "primary" : String.valueOf(volume.getUuid());
            for (File dir : volumes()) {
                if (key.equals(volumeOf(dir))) {
                    if (key.equals(now)) {
                        m.disk = m.disks.size();
                    }
                    m.disks.add(volume.isPrimary() ? "Internal storage" : volume.getDescription(this));
                    m.room.add(new long[] {dir.getTotalSpace() - dir.getUsableSpace(), dir.getTotalSpace()});
                    break;
                }
            }
        }
    }

    /** the picture for where the controls are. */
    private Scene.Model picture() {
        Scene.Model m = deviceNow();
        if (tab == GAMES) {
            gamePicture(m);
        } else if (tab == BUILD) {
            buildPicture(m);
        } else {
            settingPicture(m);
        }
        return m;
    }

    private void gamePicture(Scene.Model m) {
        File game = shownGame != null ? shownGame : chosen;
        int count = Math.max(0, games.size() - 1);
        m.kind = shownGame != null ? "game" : "games";
        m.kicker = shownGame != null ? "Game options" : count + (count == 1 ? " game" : " games");
        m.hints = shownGame == null ? new String[] {"*A=Play", "Y=Options", "L R=Tab"} : new String[] {"*A=Choose", "B=Back", "L R=Tab"};
        if (game == null) {
            m.title = "Nothing in the pocket yet";
            m.text = emptyText;
            return;
        }
        for (File each : games) {
            if (each.equals(game)) {
                m.at = m.icons.size();
            }
            m.icons.add(iconOf(each));
            m.names.add(name(each));
        }
        m.title = name(game);
        m.icon = iconOf(game);
        if (downloadPlay(game)) {
            m.text = "Plays games a nearby 3DS shares. The ones it gets are kept.";
            return;
        }
        if (shownGame != null && focused != null && !focused.title.isEmpty()) {
            m.line = focused.title + (focused.label.isEmpty() ? "" : "  \u00B7  " + focused.label);
            m.text = focused.text;
            return;
        }
        String with = builtWith(game);
        m.line = game.getName() + "  \u00B7  " + (with.isEmpty() ? "built with a version not known" : "built " + with) + "  \u00B7  " + storageOf(game);
        gameStats(m, game);
    }

    /** a setting drawn doing what it does, with the choice the D-pad is on, set or not yet. */
    private void settingPicture(Scene.Model m) {
        m.kicker = category == null ? "Settings" : "Settings \u203A " + category;
        m.hints = category == null ? new String[] {"*A=Open", "L R=Tab"} : new String[] {"*A=Set", "B=Back", "L R=Tab"};
        String title = focused == null ? "" : focused.title;
        int pick = focused == null ? -1 : focused.choice;
        if (title.isEmpty()) {
            title = category == null ? "Settings" : category;
            title = "Display".equals(title) ? "Aspect ratio" : "Graphics".equals(title) ? "Resolution" : "Filters and overlay".equals(title) ? "Filter" : "Controls".equals(title) ? "Touch controls"
                    : "API/driver".equals(title) ? "GPU driver" : "Storage".equals(title) ? "Storage for new games" : "Personalisation".equals(title) ? "Accent colour" : title;
        }
        m.title = title;
        m.text = focused == null ? "" : focused.text;
        m.preview = pick >= 0 && focusedView instanceof Button && !focusedView.isSelected();
        boolean one = m.mode == Scene.ONE || m.oneScreen;
        switch (title) {
            case "Orientation":
                m.kind = "orientation";
                m.orientation = pick < 0 ? m.orientation : pick;
                m.value = new String[] {"Auto", "Landscape", "Portrait"}[m.orientation];
                m.text = new String[] {"Turns as you turn the device.", "Always held sideways.", "Always held upright."}[m.orientation];
                break;
            case "Aspect ratio": {
                m.kind = "aspect";
                m.aspect = pick < 0 ? m.aspect : ASPECTS[pick];
                int at = java.util.Arrays.asList(ASPECTS).indexOf(m.aspect);
                m.value = at < 0 ? m.aspect : ASPECT_NAMES[at];
                boolean widened = m.mode != Scene.TWO || m.oneScreen;
                m.text = "Crop".equals(m.aspect) && widened ? "The top screen's sides cut off, so it fills a 4:3 display." : "Stretch".equals(m.aspect) ? "Both screens pulled out to every edge."
                        : !widened ? "With a display for each screen they keep the 3DS's shapes. Only Stretch fills the display."
                        : "Original".equals(m.aspect) ? "The shape the 3DS has, as big as fits."
                        : "Integer".equals(m.aspect) ? "Whole pixels only: the sharpest, with wider bars."
                        : at < 0 ? "Set in the menu in game." : "The top screen made " + ASPECT_NAMES[at] + ".";
                break;
            }
            case "Graphics":
            case "Resolution":
                m.kind = "resolution";
                m.value = m.resolution == 1 ? "Native" : (m.resolution < 1 ? String.valueOf(m.resolution) : String.valueOf(Math.round(m.resolution))) + "x";
                m.text = m.resolution < 1 ? "Softer than the 3DS, for a GPU that struggles." : m.resolution == 1 ? "As the 3DS draws it." : "Sharper 3D, and more for the GPU to do.";
                if ("Graphics".equals(title)) {
                    m.value = "";
                    m.text = "How sharp and how fast games draw.";
                }
                break;
            case "Smooth scaling":
                m.kind = "smooth";
                m.smooth = pick < 0 ? m.smooth : pick == 0;
                m.value = m.smooth ? "On" : "Off";
                m.text = m.smooth ? "Pixels blended where they don't fit the display evenly." : "Hard edges, some pixels wider than others.";
                break;
            case "Screens":
                m.kind = "screens";
                m.oneScreen = pick < 0 ? m.oneScreen : pick == 1;
                m.value = m.mode == Scene.ONE ? "One display" : m.oneScreen ? "Both on one" : "One each";
                m.text = m.mode == Scene.ONE ? "For handhelds with a second display." : m.oneScreen ? "Both of the 3DS's screens on the main display." : "As on a 3DS: a display for each screen.";
                break;
            case "Layout":
                m.kind = "layout";
                if (pick >= 0 && pick < LAYOUTS.length) {
                    m.layout = LAYOUTS[pick][0];
                    m.swapped = "true".equals(LAYOUTS[pick][1]);
                }
                for (String[] each : LAYOUTS) {
                    m.value = each[0].equals(m.layout) && each[1].equals(String.valueOf(m.swapped)) ? each[2] : m.value;
                }
                if (!one) {
                    m.text = "With a display for each screen, only swapping them shows. The rest is for Both on one.";
                }
                break;
            case "Small screen position":
            case "Small screen size":
            case "Small screen opacity":
                m.kind = "layout";
                m.oneScreen = m.mode == Scene.TWO || m.oneScreen;
                m.corner = pick >= 0 ? new String[] {"TopLeft", "TopRight", "BottomLeft", "BottomRight"}[pick] : m.corner;
                m.value = title.endsWith("size") ? m.smallSize + "%" : title.endsWith("opacity") ? m.smallSolid + "%" : "";
                break;
            case "Widescreen":
                m.kind = "settings";
                m.widescreen = pick < 0 ? m.widescreen : new String[] {"Auto", "On", "Off"}[pick];
                m.value = m.widescreen;
                break;
            case "Fill the display":
                m.kind = "settings";
                m.stretched = pick < 0 ? m.stretched : new String[] {"Off", "Top", "Bottom", "Both"}[pick];
                m.value = m.stretched;
                break;
            case "Filters and overlay":
            case "Filter":
            case "Your filters":
            case "Import filters":
            case "Delete filters": {
                m.kind = "filters";
                String filter = screensValue("filter", "");
                m.filter = pick >= 0 ? new String[] {"", "LCD grid", "Scanlines"}[pick] : filterName(filter);
                boolean known = m.filter.isEmpty() || "LCD grid".equals(m.filter) || "Scanlines".equals(m.filter);
                if ("Filters and overlay".equals(title)) {
                    m.filter = m.filter.isEmpty() || !known ? "LCD grid" : m.filter;
                    m.text = "What's laid over a game: a filter, the clock, the frame rate.";
                } else if ("Filter".equals(title) || "Your filters".equals(title)) {
                    m.value = m.filter.isEmpty() ? "Off" : m.filter;
                    m.text = m.filter.isEmpty() ? "The picture as it is." : "LCD grid".equals(m.filter) ? "The lines between a handheld screen's pixels." : "Scanlines".equals(m.filter) ? "The dark lines of an old TV." : "One of your own: a game shows what it does.";
                }
                m.filter = known || "Filters and overlay".equals(title) ? m.filter : "";
                break;
            }
            case "Frame cap": {
                m.kind = "cap";
                String[] caps = {"20", "30", "60", "90", "120", "1000"};
                String cap = pick >= 0 ? focused.label : setting("frame_cap", "");
                boolean none = "Unlimited".equals(cap) || "1000".equals(cap);
                m.cap = none ? 0 : (int) figure(cap, 60);
                m.value = none ? "Unlimited" : cap.isEmpty() ? "By device" : m.cap + " fps";
                break;
            }
            case "Frame interpolation":
                m.kind = "between";
                m.between = pick < 0 ? "true".equals(setting("interpolation", "false")) : pick == 1;
                m.cap = m.between ? 60 : 30;
                m.value = m.between ? "On" : "Off";
                break;
            case "Fast forward speed":
                m.kind = "fast";
                m.fast = pick < 0 ? (int) figure(setting("fast_forward", "2"), 2) : new int[] {2, 3, 4, 0}[pick];
                m.fast = m.fast >= 1000 ? 0 : m.fast;
                m.value = m.fast == 0 ? "Unlimited" : m.fast + "x";
                break;
            case "Show fps":
            case "Clock and battery":
            case "Shader popup":
            case "Saving popup": {
                m.kind = "overlay";
                m.fps = "true".equals(setting("show_fps", "false"));
                m.clock = !"false".equals(setting("show_clock", "true"));
                m.shaders = !"false".equals(setting("show_building", "true"));
                m.saving = !"false".equals(setting("show_saving", "true"));
                boolean on = pick == 1;
                if ("Show fps".equals(title)) {
                    m.mark = "fps";
                    m.fps = on = pick < 0 ? m.fps : on;
                } else if ("Clock and battery".equals(title)) {
                    m.mark = "clock";
                    m.clock = on = pick < 0 ? m.clock : on;
                } else if ("Shader popup".equals(title)) {
                    m.mark = "shaders";
                    m.shaders = on = pick < 0 ? m.shaders : on;
                } else if ("Saving popup".equals(title)) {
                    m.mark = "saving";
                    m.saving = on = pick < 0 ? m.saving : on;
                }
                m.value = m.mark.isEmpty() ? "" : on ? "On" : "Off";
                break;
            }
            case "Left stick":
            case "Right stick":
            case "D-pad": {
                m.kind = "stick";
                m.mark = title;
                String raw = word("Left stick".equals(title) ? "left_stick" : "Right stick".equals(title) ? "right_stick" : "dpad", "Left stick".equals(title) ? "CirclePad" : "D-pad".equals(title) ? "Dpad" : "Cursor");
                m.role = pick >= 0 ? focused.label : "CirclePad".equals(raw) ? "Circle pad" : "Dpad".equals(raw) ? "D-pad" : "CStick".equals(raw) ? "C-stick" : "Off".equals(raw) ? "Off" : "Touch cursor";
                m.value = m.role;
                break;
            }
            case "Left stick dead zone":
            case "Right stick dead zone":
                m.kind = "dead";
                m.percent = (int) figure(setting(title.startsWith("Left") ? "left_dead_zone" : "right_dead_zone", "11"), 11);
                m.value = m.percent + "%";
                break;
            case "Invert left stick":
            case "Invert right stick":
                m.kind = "stick";
                m.role = "Invert: " + (pick >= 0 ? focused.label : word(title.contains("left") ? "left_invert" : "right_invert", "Off"));
                break;
            case "Mode":
            case "Personalisation":
            case "Accent colour":
            case "Colour strength":
            case "Back to blue":
                m.kind = "accent";
                m.value = "Mode".equals(title) ? Accent.light ? "Light" : "Dark" : "Accent colour".equals(title) ? String.format("#%06X", Theme.LIT & 0xFFFFFF) : "";
                break;
            case "A/B layout":
                m.kind = "letters";
                m.role = pick >= 0 ? focused.label : "Xbox".equals(word("buttons", "Nintendo")) ? "Inverted" : "Default";
                m.value = m.role;
                break;
            case "Touch cursor speed":
            case "Touch cursor":
                m.kind = "cursor";
                m.role = pick >= 0 ? focused.label : word("Touch cursor".equals(title) ? "cursor" : "touch_speed", "Normal");
                m.value = m.role;
                break;
            case "Touch controls":
            case "Controls opacity":
            case "Controls":
                m.kind = "touch";
                if ("Touch controls".equals(title)) {
                    m.touch = pick < 0 ? m.touch : pick == 0;
                    m.value = m.touch ? "On" : "Off";
                    m.text = "They hide by themselves while a gamepad is used.";
                } else if ("Controls opacity".equals(title)) {
                    m.touch = true;
                    m.value = m.solid + "%";
                }
                break;
            case KEYBOARD:
                m.kind = "keyboard";
                m.text = "The keys lit are the ones Pocket Native starts with.";
                break;
            case "API/driver":
            case "GPU driver":
            case "Import driver":
            case "Delete driver":
                m.kind = "driver";
                m.gpu = gpuName();
                m.api = Drivers.vulkan(this, turnip()) ? "Vulkan" : "OpenGL ES";
                m.driver = driverNow();
                m.trial = mali() && Drivers.vulkan(this, turnip());
                m.value = "API/driver".equals(title) ? "" : m.value;
                break;
            case "Graphics API":
                m.kind = "api";
                m.vulkan = "Graphics API".equals(title) && pick >= 0 ? pick == 1 : Drivers.vulkan(this, turnip());
                m.value = "Graphics API".equals(title) ? m.vulkan ? "Vulkan" : "OpenGL ES" : "";
                break;
            case "Storage for new games":
            case "Storage":
                m.kind = "storage";
                storages(m);
                m.disk = pick >= 0 && pick < m.disks.size() ? pick : m.disk;
                m.value = "Storage".equals(title) || m.disks.isEmpty() ? "" : m.disks.get(m.disk);
                break;
            case "About":
            case "Look for an update":
            case "Update": {
                m.kind = "about";
                int logo = getResources().getIdentifier("ic_launcher_foreground", "mipmap", getPackageName());
                m.icon = logo == 0 ? null : BitmapFactory.decodeResource(getResources(), logo);
                m.line = version();
                m.title = "Pocket Native";
                m.text = updateOut == null ? "Your own 3DS games, run natively." : updateOut + " is out. Your games and saves stay.";
                break;
            }
            case "Copy game logs to downloads":
                m.kind = "logs";
                m.title = "Copy game logs";
                break;
            case "Keep games in a pocketnative folder":
            case "Move games into the pocketnative folder":
                m.kind = "folder";
                m.title = "PocketNative folder";
                for (File each : games) {
                    if (!downloadPlay(each)) {
                        m.icons.add(iconOf(each));
                        m.names.add(name(each));
                    }
                }
                break;
            default:
                // the device as it's set, a game on it
                m.kind = "settings";
                if ("Settings".equals(title)) {
                    m.title = "This device";
                    m.text = "How your games will look on it.";
                }
                break;
        }
        if (("touch".equals(m.kind)) && !one && m.mode == Scene.TWO) {
            // drawn on the display they're on
            m.text = m.text.isEmpty() ? "On the main display." : m.text;
        }
    }

    /** the build going on, how it came out, the game a card is for, or everything found. */
    private void buildPicture(Scene.Model m) {
        m.kicker = "Build";
        m.hints = updating ? new String[] {"*START=Build", "A=Tick", "X=All", "L R=Tab"} : new String[] {"*START=Build", "A=Tick", "X=All", "Y=Folder"};
        boolean told = focused != null && !focused.title.isEmpty();
        if (building || queueDone && !told) {
            m.kind = building ? "building" : "built";
            m.hints = building ? new String[] {"L R=Tab"} : m.hints;
            for (int i = 0; i < queueNames.size(); i++) {
                m.icons.add(queueIcons.get(i));
                m.names.add(queueNames.get(i));
                m.marks.add(queueMarks.get(i));
            }
            int at = Math.max(0, Math.min(queueAt, queueNames.size() - 1));
            int count = queueNames.size();
            m.icon = queueIcons.isEmpty() ? null : queueIcons.get(at);
            if (building) {
                m.title = queueNames.isEmpty() ? "" : queueNames.get(at);
                m.queue = "Building" + (count > 1 ? " " + (at + 1) + " of " + count : "");
                m.step = buildStep;
                m.permille = buildPermille;
                m.text = buildSays;
                m.since = buildSince;
            } else {
                int built = 0;
                for (int mark : queueMarks) {
                    built += mark == 2 ? 1 : 0;
                }
                m.title = built == count && count == 1 ? queueNames.get(0) : built + " of " + count + " built";
                m.queue = "Done in " + Scene.clock(buildTook);
                m.failed = failuresLabel.getText().toString().trim();
                m.text = "They're on the games page, ready to play.";
            }
            return;
        }
        int ticked = 0;
        long inside = 0, most = 0, made = 0;
        File work = getNoBackupFilesDir();
        boolean onInside = volumes().isEmpty() || "primary".equals(volumeOf(volumes().get(0)));
        for (int i = 0; i < romChecks.size(); i++) {
            Rom rom = shownRoms.get(i);
            boolean on = romChecks.get(i).isChecked();
            m.icons.add(rom.icon);
            m.names.add(rom.title);
            m.marks.add(on ? 1 : 0);
            if (on) {
                ticked++;
                most = Math.max(most, made + roomFor(rom, onInside));
                made += onInside && !updating ? rom.size : 0;
            }
        }
        m.found = foundRoms.size();
        m.ticked = ticked;
        m.needs = most;
        m.disks.add("inside");
        m.room.add(new long[] {work.getTotalSpace() - work.getUsableSpace(), work.getTotalSpace()});
        if (told && focused.of instanceof Rom) {
            Rom rom = (Rom) focused.of;
            int at = shownRoms.indexOf(rom);
            m.kind = "rom";
            m.icon = rom.icon;
            m.title = rom.title;
            m.value = Scene.gb(rom.size);
            m.on = at >= 0 && at < romChecks.size() && romChecks.get(at).isChecked();
            m.needs = roomFor(rom, onInside);
            m.text = rom.about();
            return;
        }
        if (told) {
            m.title = focused.title;
            m.text = focused.text;
            switch (focused.title) {
                case "Folder":
                    m.kind = "source";
                    m.value = folderName();
                    return;
                case "Console keys":
                    m.kind = "keys";
                    m.on = keysFile().isFile();
                    m.value = m.on ? "Added" : "None";
                    return;
                case "Precache shaders":
                    m.kind = "precache";
                    m.on = prefs().getBoolean("build_precache", true);
                    m.value = m.on ? "On" : "Off";
                    return;
                default:
            }
        }
        m.kind = "shelf";
        m.title = ticked > 0 ? ticked + " of " + m.icons.size() + " ticked" : updating ? "Your games, built again" : m.icons.isEmpty() ? "Build your own games" : "Tick the ones to build";
        m.text = buildElsewhere ? "Games are building in the background. The notification shows how far." : updating ? "For this version's fixes, and what each learned while you played. Saves stay."
                : ticked > 0 ? "They build one after another, in the background." : m.icons.isEmpty() ? "Pick a folder with your 3DS games: Y." : "Each becomes a game that runs natively here.";
    }

    private static final String[] ORIENTATIONS = {"auto", "landscape", "portrait"};
    private static final String[] ASPECTS = {"Original", "Integer", "FourThree", "SixteenTen", "SixteenNine", "Stretch", "Crop"};
    private static final String[] ASPECT_NAMES = {"Original", "Integer", "4:3", "16:10", "16:9", "Stretch", "Crop"};

    private static String cap(String word) {
        return word.isEmpty() ? word : Character.toUpperCase(word.charAt(0)) + word.substring(1);
    }

    /** a tab by its place on the bar; one past either end is the other end's. */
    private void openTab(int which) {
        which = (which + pages.length) % pages.length;
        if (which == GAMES) {
            shownGame = null;
            showTab(GAMES);
            refresh();
        } else if (which == BUILD) {
            buildGames();
        } else if (tab != SETTINGS || category != null) {
            showSettings(null);
        }
    }

    /** a tab's page opened: the mark on the bar, the pages and the deck go to it together. */
    private void showTab(int which) {
        boolean inGame = gamePage.getVisibility() == View.VISIBLE, toGame = shownGame != null;
        boolean fresh = body.getWidth() == 0;
        if (which != tab) {
            focused = null;
            boolean far = !glide.going() && Math.abs(which - tab) > 1;
            if (far) {
                skipFrom = tab;
                skipTo = which;
            } else if (which != skipFrom && which != skipTo) {
                skipFrom = skipTo = -1;
            }
        }
        if (which == GAMES) {
            gamesPage.setVisibility(toGame ? View.GONE : View.VISIBLE);
            gamePage.setVisibility(toGame ? View.VISIBLE : View.GONE);
            if (tab == GAMES && inGame != toGame && !fresh) {
                enter(toGame ? gamePage : gamesPage, toGame ? 1 : -1);
            }
        }
        tab = which;
        tabs.open(which);
        arrange();
        updateDeck();
        glide.go(which, !fresh);
        place(glide.at(), glide.going());
        // the D-pad goes along to the page, once it's filled
        body.post(() -> {
            View on = getCurrentFocus();
            if (!body.isInTouchMode() && on != tabs && on != updateBar && !within(on, pages[tab])) {
                pages[tab].requestFocus();
            }
        });
    }

    /** all that moves with the tabs, put where they're at. */
    private void place(float at, boolean going) {
        if (!going) {
            skipFrom = skipTo = -1;
        }
        float[] off = new float[pages.length];
        for (int i = 0; i < pages.length; i++) {
            off[i] = i - at;
            if (skipTo >= 0) {
                float along = (at - skipFrom) / (skipTo - skipFrom);
                int way = Integer.signum(skipTo - skipFrom);
                off[i] = i == skipFrom ? -way * along : i == skipTo ? way * (1 - along) : 9;
            }
            boolean seen = Math.abs(off[i]) < 1 || i == tab;
            // drawn once and moved whole, while it's moving
            int layer = going && seen ? View.LAYER_TYPE_HARDWARE : View.LAYER_TYPE_NONE;
            if (pages[i].getLayerType() != layer) {
                pages[i].setLayerType(layer, null);
            }
            pages[i].setTranslationX(off[i] * body.getWidth());
            int show = seen ? View.VISIBLE : View.INVISIBLE;
            if (pages[i].getVisibility() != show) {
                pages[i].setVisibility(show);
            }
        }
        tabs.place(at);
        deck.place(off, going);
    }

    /** a page within a tab coming in, from the right going into it, from the left coming back. */
    private void enter(View page, int way) {
        Glide.in(page, way * dp(72));
    }

    private static boolean within(View view, View page) {
        for (View at = view; at != null; at = at.getParent() instanceof View ? (View) at.getParent() : null) {
            if (at == page) {
                return true;
            }
        }
        return false;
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

    /** a group of cells in one outline, hairlines between them, the lit one clipped to its corners. */
    private LinearLayout group() {
        LinearLayout group = new LinearLayout(this);
        group.setOrientation(LinearLayout.HORIZONTAL);
        group.setBackground(Theme.group(this));
        group.setClipToOutline(true);
        group.setDividerDrawable(Theme.divider(this));
        group.setShowDividers(LinearLayout.SHOW_DIVIDER_MIDDLE);
        int edge = Math.max(1, dp(1));
        group.setPadding(edge, edge, edge, edge);
        return group;
    }

    /** a cell of a group: a tab or a choice, lit while it's the one. */
    private Button segment(String label, View.OnClickListener action) {
        Button button = new Button(this);
        Theme.wide(button, 15, true);
        button.setText(label);
        button.setTextColor(Theme.quietOnControl());
        button.setBackground(Theme.segment(this));
        button.setMaxLines(1);
        button.setPadding(dp(6), 0, dp(6), 0);
        button.setMinHeight(0);
        button.setMinimumHeight(0);
        button.setMinWidth(0);
        button.setMinimumWidth(0);
        button.setStateListAnimator(null);
        button.setAutoSizeTextTypeUniformWithConfiguration(Theme.LABEL + 2, 15, 1, TypedValue.COMPLEX_UNIT_SP);
        button.setOnClickListener(action);
        return button;
    }

    /** a button: the hairline outline, lit when chosen or pressed, the focus ring round it. */
    private Button button(String label, View.OnClickListener action) {
        Button button = new Button(this);
        Theme.wide(button, 15, true);
        button.setText(label);
        button.setTextColor(Theme.onControl());
        // on one line, the text smaller where the button is narrow, never under the floor
        button.setMaxLines(1);
        int room = dp((int) Theme.ROOM);
        button.setPadding(room + dp(12), room, room + dp(12), room);
        button.setMinHeight(dp(54));
        button.setMinimumHeight(dp(54));
        button.setAutoSizeTextTypeUniformWithConfiguration(Theme.LABEL + 2, 15, 1, TypedValue.COMPLEX_UNIT_SP);
        button.setBackground(Theme.control(this));
        button.setStateListAnimator(null);
        button.setOnClickListener(action);
        return button;
    }

    /**
     * the split button: the controller's key and the label in one outline, a
     * hairline between them, all of it lit for the main action. The line under
     * the label, if any, says what it acts on, cut short rather than shrunk.
     */
    private LinearLayout split(String key, String label, boolean primary, View.OnClickListener action) {
        LinearLayout frame = new LinearLayout(this);
        frame.setOrientation(LinearLayout.HORIZONTAL);
        frame.setGravity(Gravity.CENTER_VERTICAL);
        frame.setBackground(primary ? Theme.primary(this) : Theme.control(this));
        int room = dp((int) Theme.ROOM);
        frame.setPadding(room, room, room, room);
        frame.setFocusable(true);
        frame.setClickable(true);
        frame.setOnClickListener(action);
        int ink = primary ? Theme.ON_LIT : Theme.TEXT;
        LinearLayout keyZone = new LinearLayout(this);
        keyZone.setGravity(Gravity.CENTER);
        keyZone.addView(Theme.glyph(this, key, false, ink), new LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, dp(20)));
        keyZone.setPadding(dp(10), 0, dp(10), 0);
        frame.addView(keyZone, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.MATCH_PARENT));
        View rule = new View(this);
        rule.setBackgroundColor(primary ? Theme.ON_LIT & 0xFFFFFF | 0x2E000000 : Theme.OUTLINE);
        frame.addView(rule, new LinearLayout.LayoutParams(Math.max(1, dp(1)), ViewGroup.LayoutParams.MATCH_PARENT));
        LinearLayout plate = new LinearLayout(this);
        plate.setOrientation(LinearLayout.VERTICAL);
        plate.setGravity(Gravity.CENTER_VERTICAL);
        plate.setPadding(dp(12), 0, dp(10), 0);
        TextView name = Theme.wide(new TextView(this), 16, true);
        name.setText(label);
        name.setTextColor(ink);
        name.setMaxLines(1);
        name.setEllipsize(android.text.TextUtils.TruncateAt.END);
        plate.addView(name);
        frame.addView(plate, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1));
        return frame;
    }

    /** the line under a split button's label. */
    private TextView splitLine(LinearLayout split) {
        LinearLayout plate = (LinearLayout) split.getChildAt(2);
        if (plate.getChildCount() > 1) {
            return (TextView) plate.getChildAt(1);
        }
        TextView line = Theme.mono(new Crawl(this, 1), Theme.LABEL, Theme.ON_LIT, true);
        line.setAlpha(0.8f);
        line.setLetterSpacing(0.04f);
        plate.addView(line);
        return line;
    }

    // ---- the games page

    /** the tiles' icons, in pixels: the whole multiple of 48 nearest 72dp, between 56dp and 104dp. */
    private int tilePixels() {
        float density = getResources().getDisplayMetrics().density;
        int best = 0;
        for (int times = 1; times <= 6; times++) {
            float size = 48 * times / density;
            if (size >= 56 && size <= 104 && (best == 0 || Math.abs(size - 72) < Math.abs(48 * best / density - 72))) {
                best = times;
            }
        }
        // a density no multiple suits: 72dp, drawn smooth
        return best == 0 ? dp(72) : 48 * best;
    }

    /** the games page: the grid of icons, Options and Play under it; the game itself is on the deck. */
    private void makeGamesPage(LinearLayout page) {
        page.setPadding(dp(10), dp(4), dp(10), dp(10));
        grid = new GridView(this);
        grid.setNumColumns(GridView.AUTO_FIT);
        grid.setColumnWidth(tilePixels() + 2 * dp((int) Theme.ROOM));
        grid.setStretchMode(GridView.STRETCH_SPACING_UNIFORM);
        grid.setHorizontalSpacing(dp(4));
        grid.setVerticalSpacing(dp(4));
        // the tiles draw their own ring
        grid.setSelector(new ColorDrawable(0));
        grid.setClipToPadding(false);
        list = new GameList();
        grid.setAdapter(list);
        grid.setOnItemClickListener((parent, tile, position, id) -> {
            if (position >= games.size()) {
                addGame();
            } else if (games.get(position).equals(chosen)) {
                play(chosen);
            } else {
                choose(games.get(position));
            }
        });
        grid.setOnItemSelectedListener(new android.widget.AdapterView.OnItemSelectedListener() {
            @Override
            public void onItemSelected(android.widget.AdapterView<?> parent, View tile, int position, long id) {
                if (position < games.size()) {
                    choose(games.get(position));
                }
            }

            @Override
            public void onNothingSelected(android.widget.AdapterView<?> parent) {
            }
        });
        grid.setOnItemLongClickListener((parent, tile, position, id) -> {
            if (position >= games.size() || downloadPlay(games.get(position))) {
                return false;
            }
            showGame(games.get(position), null);
            return true;
        });
        page.addView(grid, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, 0, 1));
        LinearLayout footer = new LinearLayout(this);
        footer.setOrientation(LinearLayout.HORIZONTAL);
        optionsButton = split("Y", "Options", false, v -> {
            if (chosen != null && !downloadPlay(chosen)) {
                showGame(chosen, null);
            }
        });
        footer.addView(optionsButton, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1));
        LinearLayout play = split("A", "Play", true, v -> {
            if (chosen != null) {
                play(chosen);
            }
        });
        playSub = splitLine(play);
        playButton = play;
        LinearLayout.LayoutParams playParams = new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1.7f);
        playParams.setMargins(dp(2), 0, 0, 0);
        footer.addView(play, playParams);
        LinearLayout.LayoutParams footerParams = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(56));
        footerParams.setMargins(0, dp(6), 0, 0);
        page.addView(footer, footerParams);
    }

    /** the game shown on the deck and ringed on the grid; null for none. */
    private void choose(File game) {
        if (game != null && game.equals(chosen)) {
            return;
        }
        chosen = game;
        boolean none = game == null;
        boolean shared = !none && downloadPlay(game);
        playSub.setText(none ? "" : name(game));
        playButton.setEnabled(!none);
        playButton.setAlpha(none ? 0.4f : 1f);
        optionsButton.setEnabled(!none && !shared);
        optionsButton.setAlpha(!none && !shared ? 1f : 0.4f);
        list.notifyDataSetChanged();
        updateDeck();
    }

    /** the shoulder buttons step through the tabs; Y opens the chosen game's options. */
    @Override
    public boolean onKeyDown(int keyCode, android.view.KeyEvent event) {
        if (keyCode == android.view.KeyEvent.KEYCODE_BUTTON_L1 || keyCode == android.view.KeyEvent.KEYCODE_BUTTON_R1) {
            openTab(tab + (keyCode == android.view.KeyEvent.KEYCODE_BUTTON_R1 ? 1 : -1));
            return true;
        }
        // A on the grid, where the handheld doesn't already send it as the confirm key
        if (keyCode == android.view.KeyEvent.KEYCODE_BUTTON_A && tab == GAMES && shownGame == null && grid.hasFocus()) {
            int at = grid.getSelectedItemPosition();
            if (at >= games.size()) {
                addGame();
            } else if (at >= 0) {
                choose(games.get(at));
                play(chosen);
            }
            return true;
        }
        if (keyCode == android.view.KeyEvent.KEYCODE_BUTTON_START && tab == BUILD && startButton != null) {
            if (startButton.isEnabled()) {
                startButton.performClick();
            }
            return true;
        }
        if (keyCode == android.view.KeyEvent.KEYCODE_BUTTON_X && tab == BUILD && selectAll != null && selectAll.isEnabled()) {
            selectAll.performClick();
            return true;
        }
        if (keyCode == android.view.KeyEvent.KEYCODE_BUTTON_Y && tab == BUILD && folderSplit != null) {
            if (!updating && folderSplit.isEnabled()) {
                folderSplit.performClick();
            }
            return true;
        }
        if (keyCode == android.view.KeyEvent.KEYCODE_BUTTON_Y && tab == GAMES && shownGame == null) {
            optionsButton.performClick();
            return true;
        }
        return super.onKeyDown(keyCode, event);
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
        if (keysChip != null) {
            keysChip.setSelected(keysFile().isFile());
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
        emptyText = (!Environment.isExternalStorageManager() && prefs().getBoolean("pocket_native_folder", false)
                ? "Your games are in the PocketNative folder. To see them again, let Pocket Native manage all files: Settings, Storage, Keep games in a PocketNative folder."
                : "No games yet. Build makes one on this device from your own game, and the + tile adds a folder or pack file that Pocket Native's kit built on a PC.");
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
        if (chosen == null || !games.contains(chosen)) {
            chosen = null;
            choose(games.isEmpty() || (games.size() == 1 && downloadPlay(games.get(0))) ? null : games.get(0));
        }
        list.notifyDataSetChanged();
        // the build page's cards say what's built now
        shownRoms.forEach(this::dress);
        countBuilt();
        updateDeck();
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

    /** the grid: a tile per game, then Add game, stitched. */
    private final class GameList extends BaseAdapter {
        @Override
        public int getCount() {
            return games.size() + 1;
        }

        @Override
        public Object getItem(int position) {
            return position < games.size() ? games.get(position) : null;
        }

        @Override
        public long getItemId(int position) {
            return position;
        }

        @Override
        public View getView(int position, View reused, ViewGroup parent) {
            Square tile = new Square(Launcher.this);
            int room = dp((int) Theme.ROOM);
            tile.setPadding(room, room, room, room);
            FrameLayout.LayoutParams fill = new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT);
            if (position >= games.size()) {
                tile.setBackground(Theme.tile(Launcher.this, false));
                TextView plus = Theme.body(new TextView(Launcher.this), 26, Theme.LIT);
                plus.setText("+");
                plus.setGravity(Gravity.CENTER);
                plus.setBackground(Theme.dashed(Launcher.this, 7));
                tile.addView(plus, fill);
                tile.setContentDescription("Add game");
                return tile;
            }
            File folder = games.get(position);
            tile.setBackground(Theme.tile(Launcher.this, folder.equals(chosen)));
            tile.setContentDescription(name(folder));
            Bitmap bitmap = BitmapFactory.decodeFile(new File(folder, "icon.png").getPath());
            if (bitmap != null) {
                // the icon edge to edge, its pixels whole where the size allows
                ImageView icon = new ImageView(Launcher.this);
                Drawable drawable = Theme.crisp(Launcher.this, bitmap);
                ((BitmapDrawable) drawable).setFilterBitmap(tilePixels() % 48 != 0);
                icon.setImageDrawable(drawable);
                icon.setScaleType(ImageView.ScaleType.FIT_XY);
                icon.setBackground(Theme.box(Launcher.this, Theme.CELL, 7));
                icon.setClipToOutline(true);
                tile.addView(icon, fill);
            } else {
                // no icon: the name's first letters, as on a blank cartridge label
                TextView label = Theme.wide(new TextView(Launcher.this), 17, true);
                label.setText(downloadPlay(folder) ? "DL" : initials(name(folder)));
                label.setTextColor(Theme.QUIET);
                label.setGravity(Gravity.CENTER);
                label.setBackground(Theme.outline(Launcher.this, 0, Theme.OUTLINE, 1, 7));
                tile.addView(label, fill);
            }
            return tile;
        }
    }

    private static String initials(String name) {
        StringBuilder out = new StringBuilder();
        for (String word : name.split("[\\s:\\-]+")) {
            if (!word.isEmpty() && Character.isLetterOrDigit(word.charAt(0)) && out.length() < 2) {
                out.append(Character.toUpperCase(word.charAt(0)));
            }
        }
        return out.length() == 0 ? "?" : out.toString();
    }

    /** a grid tile, as tall as it is wide. */
    private static final class Square extends FrameLayout {
        Square(android.content.Context context) {
            super(context);
        }

        @Override
        protected void onMeasure(int widthSpec, int heightSpec) {
            super.onMeasure(widthSpec, widthSpec);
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
        boolean turned = tab == GAMES && game.equals(shownGame) && !java.util.Objects.equals(part, gamePart);
        shownGame = game;
        gamePart = part;
        newPage();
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
        tellOnDeck(page);
        gamePage.removeAllViews();
        gamePage.addView(page);
        if (turned) {
            enter(page, part == null ? -1 : 1);
        }
        updateDeck();
        gamePage.post(() -> gamePage.scrollTo(0, y));
    }

    /**
     * a game's page: Play first, then what changes how it plays, then what can
     * be added to it, then what can be done with it. Each a row that says what
     * it does under its name: the deck shows the game itself.
     */
    private void firstPage(LinearLayout page, File game) {
        page.addView(title(name(game), v -> {
            shownGame = null;
            showTab(GAMES);
            refresh();
        }));
        LinearLayout playGame = split("A", "Play", true, v -> play(game));
        splitLine(playGame).setText(name(game));
        LinearLayout.LayoutParams playParams = across();
        playParams.height = dp(58);
        page.addView(playGame, playParams);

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
            page.addView(row("Advanced settings", file.table("advanced") != null ? "Changed for this game" : "Speed hacks, and switches for games that don't run right",
                    v -> showGame(game, "advanced")));
            page.addView(row("Button mapping", buttons != null && !buttons.entries.isEmpty() ? "Changed for this game" : "As the controls set them", v -> showGame(game, "buttons")));
            if (!cheats.isEmpty()) {
                page.addView(row("Cheats", on + " of " + cheats.size() + " on", v -> showGame(game, "cheats")));
            }
        }

        page.addView(heading("Add-ons"));
        page.addView(row("Import cheats", "A Citra or Azahar cheat file", v -> {
            prefs().edit().putString("cheats_for", game.getPath()).apply();
            startActivityForResult(openable(), IMPORT_CHEATS);
        }));
        page.addView(row("Add cheats", "Type or paste Gateway codes", v -> addCheats(game)));
        page.addView(row("Import amiibo", "amiibo .bin dumps, for all games; pick one in the game's menu", v -> {
            prefs().edit().putString("amiibo_for", game.getPath()).apply();
            startActivityForResult(openable().putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true), IMPORT_AMIIBO);
        }));
        boolean textured = textures(game).isDirectory();
        page.addView(row(textured ? "Replace texture pack" : "Import texture pack",
                textured ? "A new one replaces the one this game has" : "A Citra or Azahar texture pack folder", v -> {
            if (gameProcess() != 0) {
                Toast.makeText(this, "Close the game first", Toast.LENGTH_LONG).show();
                return;
            }
            prefs().edit().putString("textures_for", game.getPath()).apply();
            startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE), IMPORT_TEXTURES);
        }));
        if (textured) {
            page.addView(row("Remove texture pack", "The game's own textures come back", v -> new AlertDialog.Builder(this).setTitle("Remove the texture pack?")
                    .setPositiveButton("Remove", (picked, button) -> {
                        if (gameProcess() != 0) {
                            Toast.makeText(this, "Close the game first", Toast.LENGTH_LONG).show();
                            return;
                        }
                        deleteAll(textures(game));
                        showGame(game, gamePart);
                    })
                    .setNegativeButton("Cancel", null).show()));
        }
        File[] mods = mods(game).listFiles((java.io.FileFilter) folder -> folder.isDirectory() && !folder.getName().startsWith("."));
        if (mods != null) {
            java.util.Arrays.sort(mods);
            for (File mod : mods) {
                page.addView(row(mod.getName(), "Mod, " + (new File(mod, "off").exists() ? "off" : "on"), v -> modMenu(game, mod)));
            }
        }
        page.addView(row("Import mod", "A mod folder with a romfs folder, code.ips or code.bps inside", v -> {
            if (gameProcess() != 0) {
                Toast.makeText(this, "Close the game first", Toast.LENGTH_LONG).show();
                return;
            }
            prefs().edit().putString("mod_for", game.getPath()).apply();
            startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE), IMPORT_MOD);
        }));
        page.addView(row("Import save", "A save folder from Checkpoint, JKSM or Citra; it replaces this game's", v -> {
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
        }));

        page.addView(heading("This game"));
        page.addView(row("Add to the home screen", "A shortcut that starts it straight away", v -> pin(game)));
        page.addView(row("Copy to a handheld or another phone", "With its saves, to a folder or a storage you pick", v -> copyGame(game)));
        page.addView(row("Delete", "From this device, its saves too", v -> deleteGame(game)));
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
        {"Unlock frame rate", "unlock_frame_rate", "Off", "On", "Lets the game draw up to the frame cap. Games that count frames run faster."},
    };
    private static final int FRAME_SKIP = -1, LANGUAGE = -2, REGION = -3;
    /** the groups the menu in game puts them in, by their place in TOGGLES. */
    private static final String[] GROUPS = {"Frames", "Speed hacks", "Graphics", "CPU", "Loading", "System"};
    private static final int[][] GROUPED = {
        {39, 0, 29, 30, FRAME_SKIP},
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
        for (String key : new String[] {"unlock_frame_rate", "generic_shaders", "generic_lighting", "realtime_gpu", "exact_events", "shared_shaders", "separable_shaders", "new3ds", "third_core", "second_core", "aa_cap"}) {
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
        TextView name = Theme.name(new TextView(this), Theme.NAME);
        name.setText(title);
        line.addView(name, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        int[] now = {chosen >= 0 && chosen < labels.length ? chosen : -1};
        describe(section, title, help);
        Button value = button(now[0] < 0 ? title.startsWith("Your") ? "Choose" : "Automatic" : labels[now[0]], null);
        value.setOnClickListener(v -> new AlertDialog.Builder(this).setTitle(title)
                .setSingleChoiceItems(labels, now[0], (dialog, which) -> {
                    dialog.dismiss();
                    now[0] = which;
                    value.setText(labels[which]);
                    pick.picked(which);
                    updateDeck();
                })
                .show());
        // room for a long name where there is any
        line.addView(value, new LinearLayout.LayoutParams(dp(Math.max(168, Math.min(340, controlsWide() / 2))), dp(56)));
        section.addView(line);
        if (!help.isEmpty() && !deckShown()) {
            TextView about = Theme.body(new TextView(this), Theme.HELP, Theme.QUIET);
            about.setText(help);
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
    /** how many threads a build takes, from the phone check. */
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
    private TextView folderLabel, currentLabel, totalLabel, noteLabel, failuresLabel, listHelp;
    /** the list shows the games built already, to build again, not a folder's. */
    private boolean updating;
    private final List<File> rebuilding = new ArrayList<>();
    private Button newTab, againTab;
    private ProgressBar currentBar, totalBar;
    private Button selectAll;
    /** the build tab: its page, and Folder and Build pinned under it. */
    private LinearLayout buildTab, startButton, folderSplit, progressHolder;
    private Button keysChip, precacheChip;
    /** the cards shown: a game each, in the order of romChecks. */
    private final List<Rom> shownRoms = new ArrayList<>();
    /** what the files say of themselves, by their documents' ids. */
    private final Map<String, Rom> romsRead = new HashMap<>();

    /** a game to build: its file or, built again, its folder, and what's known of it. */
    private static final class Rom {
        Document file;
        File folder;
        String title, id = "";
        Bitmap icon;
        long size;
        /** the version it was built with here, null for not built. */
        String built;
        boolean current;
        int extras;
        ImageView iconView;
        TextView letters, name, tag;

        /** where it's from and what goes in with it, in a line. */
        String about() {
            if (file == null) {
                return current ? "Built with this version already." : "Built " + (built == null || built.isEmpty() ? "with a version not known" : "with " + built) + ". Its saves stay.";
            }
            return (built != null ? "Built already; this replaces it, saves stay. " : "") + (extras > 0 ? "Goes in with the " + (extras == 1 ? "update or mod" : extras + " updates and mods") + " ticked under it."
                    : built != null ? "" : "A tick builds it, and it joins your games.");
        }
    }

    // the build going on, or the one just done, for the deck
    private final List<Bitmap> queueIcons = new ArrayList<>();
    private final List<String> queueNames = new ArrayList<>();
    private final List<Integer> queueMarks = new ArrayList<>();
    private int queueAt, buildStep, buildPermille = -1;
    private long buildSince, buildTook;
    private boolean queueDone;
    /** a build the app started before it was closed goes on without telling this page. */
    private boolean buildElsewhere;
    private String buildSays = "";
    private FrameLayout buildFooter;
    private TextView startSub, buildName;

    /** the build page. */
    private void buildGames() {
        if (tab == BUILD) {
            return;
        }
        try {
            buildJobs = Integer.parseInt(Builder.judge().split("\n", 2)[1]);
        } catch (LinkageError error) {
            android.util.Log.w("PocketNative", "no building", error);
            new AlertDialog.Builder(this).setTitle("Building isn't in this version of the app").setMessage(String.valueOf(error)).setPositiveButton("OK", null).show();
            return;
        }
        showBuild();
    }

    private void showBuild() {
        showTab(BUILD);
        if (romList == null) {
            makeBuildPage();
            showList();
        }
        keysChip.setSelected(keysFile().isFile());
        buildClutter();
        buildElsewhere = !building && busyBuilding();
        if (buildElsewhere) {
            currentLabel.setText("Games are building in the background, their progress is in the notification");
            progressBox.setVisibility(View.VISIBLE);
        }
    }

    private TextView text(String words, int sp, int color) {
        TextView view = Theme.body(new TextView(this), sp, palette(color));
        view.setText(words);
        view.setPadding(dp(6), dp(6), dp(6), dp(6));
        return view;
    }

    /** the old greys and white as Graphite's colours. */
    private static int palette(int color) {
        switch (color) {
            case Color.WHITE:
                return Theme.TEXT;
            case 0xFFBBBBBB:
                return Theme.QUIET;
            case 0xFF999999:
            case 0xFF777777:
                return Theme.QUIET;
            case 0xFFE07070:
                return Theme.ALERT;
            default:
                return color;
        }
    }

    private ProgressBar bar() {
        ProgressBar bar = new ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal);
        bar.setMax(1000);
        Theme.bar(bar);
        return bar;
    }

    /** the help and the progress here only while the deck isn't up to show them. */
    private void buildClutter() {
        if (listHelp == null) {
            return;
        }
        listHelp.setVisibility(deckShown() ? View.GONE : View.VISIBLE);
        progressHolder.setVisibility(deckUp() ? View.GONE : View.VISIBLE);
    }

    /** the folder the games are looked for in, by its own name. */
    private String folderName() {
        String folder = prefs().getString("build_folder", null);
        if (folder == null) {
            return "";
        }
        String name = DocumentsContract.getTreeDocumentId(Uri.parse(folder));
        name = name.substring(name.lastIndexOf(':') + 1);
        return name.isEmpty() ? "Whole storage" : name.substring(name.lastIndexOf('/') + 1);
    }

    /** a small button of the build page's bar: a pictogram and a word, lit while it's on. */
    private Button chip(String label, String picture, View.OnClickListener action) {
        Button chip = button(label, action);
        chip.setCompoundDrawablesWithIntrinsicBounds(picture == null ? null : Theme.pictogram(this, picture, 18, Theme.QUIET), null, null, null);
        chip.setCompoundDrawablePadding(dp(6));
        chip.setMinHeight(0);
        chip.setMinimumHeight(0);
        chip.setMinWidth(0);
        chip.setMinimumWidth(0);
        int room = dp((int) Theme.ROOM);
        chip.setPadding(room + dp(10), room, room + dp(10), room);
        return chip;
    }

    /**
     * the build page: a bar with new games or the ones built already, and what
     * goes for all of them; the games as cards with their own covers, ticked to
     * be built; Folder and Build pinned under them.
     */
    private void makeBuildPage() {
        LinearLayout page = new LinearLayout(this);
        page.setOrientation(LinearLayout.VERTICAL);
        page.setPadding(dp(8), dp(4), dp(8), dp(12));

        LinearLayout group = group();
        newTab = segment("New", v -> mode(false));
        againTab = segment("Built", v -> mode(true));
        group.addView(newTab, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1));
        group.addView(againTab, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1));
        precacheChip = chip("Precache", null, v -> {
            boolean on = !prefs().getBoolean("build_precache", true);
            prefs().edit().putBoolean("build_precache", on).apply();
            v.setSelected(on);
            updateStart();
            updateDeck();
        });
        precacheChip.setSelected(prefs().getBoolean("build_precache", true));
        describe(precacheChip, "Precache shaders", "Works the shaders out ahead: the first start takes longer, play doesn't stutter.");
        keysChip = chip("Keys", "key", v -> startActivityForResult(openable(), PICK_KEYS));
        describe(keysChip, "Console keys", "aes_keys.txt from your own 3DS, for encrypted games only. Most dumps aren't.");
        selectAll = chip("All", null, v -> {
            boolean all = romChecks.stream().allMatch(CheckBox::isChecked);
            romChecks.forEach(check -> check.setChecked(!all));
        });
        LinearLayout bar = new LinearLayout(this);
        bar.setGravity(Gravity.CENTER_VERTICAL);
        LinearLayout chips = bar;
        LinearLayout.LayoutParams groupParams = new LinearLayout.LayoutParams(0, dp(40), 1);
        groupParams.setMargins(dp(4), 0, dp(4), 0);
        bar.addView(group, groupParams);
        page.addView(bar);
        boolean narrow = controlsWide() < 470;
        if (narrow) {
            // the chips on a line of their own, an even share each
            chips = new LinearLayout(this);
            page.addView(chips);
        }
        for (Button chip : new Button[] {precacheChip, keysChip, selectAll}) {
            chips.addView(chip, narrow ? new LinearLayout.LayoutParams(0, dp(48), 1) : new LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, dp(48)));
        }

        folderLabel = Theme.mono(new Crawl(this, 1), Theme.LABEL, Theme.QUIET, true);
        folderLabel.setPadding(dp(6), dp(8), dp(6), dp(4));
        page.addView(folderLabel);
        listHelp = text("", 14, 0xFF999999);
        listHelp.setPadding(dp(6), 0, dp(6), dp(6));
        page.addView(listHelp);
        romList = new LinearLayout(this);
        romList.setOrientation(LinearLayout.VERTICAL);
        page.addView(romList);

        // Folder and Build, pinned under the page, Y and Start on the controller
        folderSplit = split("Y", "Folder", false, v -> startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE), BUILD_FOLDER));
        describe(folderSplit, "Folder", "Where your .3ds, .cci, .cia, .zcci and .zcia files are. The folders inside it are searched too.");
        startButton = split("START", "Build", true, v -> startBuilds());
        buildName = (TextView) ((LinearLayout) startButton.getChildAt(2)).getChildAt(0);
        startSub = splitLine(startButton);
        startButton.setEnabled(false);
        buildFooter.removeAllViews();
        LinearLayout foot = new LinearLayout(this);
        foot.addView(folderSplit, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1));
        foot.addView(startButton, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1.7f));
        buildFooter.addView(foot, new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT));

        // the progress, here while there's no deck to show it
        progressHolder = new LinearLayout(this);
        progressHolder.setOrientation(LinearLayout.VERTICAL);
        progressHolder.setPadding(dp(6), dp(12), dp(6), 0);
        progressBox = new LinearLayout(this);
        progressBox.setOrientation(LinearLayout.VERTICAL);
        progressBox.setVisibility(View.GONE);
        currentLabel = text("", 16, Color.WHITE);
        currentBar = bar();
        totalLabel = text("", 16, Color.WHITE);
        totalBar = bar();
        buildTime = new android.widget.Chronometer(this);
        buildTime.setTextSize(13);
        buildTime.setTextColor(Theme.QUIET);
        buildTime.setFormat("Time: %s");
        buildTime.setVisibility(View.GONE);
        noteLabel = text("", 13, 0xFF999999);
        failuresLabel = text("", 14, 0xFFE07070);
        for (View view : new View[] {currentLabel, currentBar, totalLabel, totalBar, buildTime, noteLabel, failuresLabel}) {
            progressBox.addView(view);
        }
        progressHolder.addView(progressBox);
        page.addView(progressHolder);
        buildClutter();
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

    /** the games of a folder to build, or the ones built already to build again. */
    private void mode(boolean again) {
        if (updating != again) {
            updating = again;
            queueDone = false;
            focused = null;
            showList();
            updateDeck();
        }
    }

    /** the storage a build takes while it goes: copies to work on, and the game made. */
    private long roomFor(Rom rom, boolean onInside) {
        return (1L << 30) + rom.size * (updating ? 1 : 2) + (onInside ? rom.size : 0);
    }

    /** a file's name as a title: no ending, no brackets, "Name, The - Rest" the right way round. */
    private static String titleOf(String file) {
        String name = file.replaceFirst("\\.[^.]+$", "").replaceAll("\\s*[(\\[][^)\\]]*[)\\]]", "").trim();
        java.util.regex.Matcher the = java.util.regex.Pattern.compile("^(.+?), (The|A|An)\\b(.*)$").matcher(name);
        if (the.matches()) {
            name = the.group(2) + " " + the.group(1) + the.group(3);
        }
        name = name.replace(" - ", ": ").replace('_', ' ').trim();
        return name.isEmpty() ? file : name;
    }

    /** a game's own title, id and icon from its file, where it isn't encrypted or compressed; the rest is left as it is. */
    private static void readRom(java.nio.channels.FileChannel in, Rom rom) throws IOException {
        byte[] head = bytes(in, 0, 0x200);
        long game;
        if (head[0x100] == 'N' && head[0x101] == 'C' && head[0x102] == 'S' && head[0x103] == 'D') {
            game = (le32(head, 0x120) & 0xFFFFFFFFL) * 0x200;
        } else if (le32(head, 0) == 0x2020) {
            // a .cia: its header, certificates, ticket and title's list, each to 64 bytes
            long at = 0;
            for (int part : new int[] {0, 8, 12, 16}) {
                at = at + (le32(head, part) & 0xFFFFFFFFL) + 63 & ~63L;
            }
            game = at;
        } else {
            return;
        }
        byte[] ncch = bytes(in, game, 0x200);
        if (ncch[0x100] != 'N' || ncch[0x101] != 'C' || ncch[0x102] != 'C' || ncch[0x103] != 'H') {
            return;
        }
        long id = 0;
        for (int i = 7; i >= 0; i--) {
            id = id << 8 | ncch[0x118 + i] & 0xFF;
        }
        rom.id = String.format(java.util.Locale.ROOT, "%016X", id);
        long exefs = game + (le32(ncch, 0x1A0) & 0xFFFFFFFFL) * 0x200;
        byte[] files = bytes(in, exefs, 0x200);
        for (int entry = 0; entry < 10; entry++) {
            if (!new String(files, entry * 16, 8, StandardCharsets.US_ASCII).startsWith("icon")) {
                continue;
            }
            byte[] smdh = bytes(in, exefs + 0x200 + (le32(files, entry * 16 + 8) & 0xFFFFFFFFL), 0x36C0);
            if (smdh[0] == 'S' && smdh[1] == 'M' && smdh[2] == 'D' && smdh[3] == 'H') {
                String title = smdhTitle(smdh);
                rom.title = title.isEmpty() ? rom.title : title;
                rom.icon = smdhIcon(smdh);
            }
            return;
        }
    }

    private static byte[] bytes(java.nio.channels.FileChannel in, long at, int count) throws IOException {
        java.nio.ByteBuffer read = java.nio.ByteBuffer.allocate(count);
        while (read.hasRemaining()) {
            if (in.read(read, at + read.position()) < 0) {
                throw new IOException("the file ends early");
            }
        }
        return read.array();
    }

    /** the cards' covers, titles and whether they're built, read off the UI thread, each put in as it comes. */
    private void readRoms(Uri tree, List<Rom> roms) {
        new Thread(() -> {
            for (Rom rom : roms) {
                String title = rom.title;
                try (ParcelFileDescriptor fd = getContentResolver().openFileDescriptor(DocumentsContract.buildDocumentUriUsingTree(tree, rom.file.id), "r")) {
                    if (fd != null) {
                        try (FileInputStream in = new FileInputStream(fd.getFileDescriptor())) {
                            readRom(in.getChannel(), rom);
                        }
                    }
                } catch (IOException | RuntimeException error) {
                    // its file's name and letters stay
                    rom.title = title;
                }
                runOnUiThread(() -> {
                    dress(rom);
                    countBuilt();
                    if (tab == BUILD && !building && android.os.SystemClock.uptimeMillis() - deckDrawn > 120) {
                        updateDeck();
                    }
                });
            }
            runOnUiThread(() -> {
                if (tab == BUILD && !building) {
                    updateDeck();
                }
            });
        }, "covers").start();
    }

    /** over a folder's games: how many of them are in the app already. */
    private void countBuilt() {
        if (againTab == null) {
            return;
        }
        int all = (int) games.stream().filter(folder -> !downloadPlay(folder)).count();
        againTab.setText(all == 0 ? "Built" : "Built (" + all + ")");
        if (!updating && !shownRoms.isEmpty()) {
            long built = shownRoms.stream().filter(rom -> rom.built != null).count();
            folderLabel.setText(shownRoms.size() + " found, " + built + " built");
        }
    }

    /** a card's parts as its game is known now. */
    private void dress(Rom rom) {
        if (rom.file != null) {
            rom.built = null;
            for (File game : games) {
                if (game.getName().equalsIgnoreCase(rom.id)) {
                    rom.built = builtWith(game);
                }
            }
        } else {
            rom.built = builtWith(rom.folder);
            rom.current = version().equals(rom.built);
        }
        if (rom.name == null) {
            return;
        }
        rom.name.setText(rom.title);
        rom.letters.setText(Scene.letters(rom.title));
        rom.letters.setVisibility(rom.icon == null ? View.VISIBLE : View.GONE);
        if (rom.icon != null) {
            Drawable icon = Theme.crisp(this, rom.icon);
            ((BitmapDrawable) icon).setFilterBitmap(dp(48) % 48 != 0);
            rom.iconView.setImageDrawable(icon);
        }
        boolean fresh = rom.file != null && rom.built == null, good = rom.file == null ? rom.current : rom.built != null;
        rom.tag.setText(rom.file == null ? rom.current ? "Current" : "Older" : fresh ? "New" : "Built");
        rom.tag.setTextColor(good ? Theme.OK : rom.file == null ? Theme.SIGNAL : Theme.QUIET);
    }

    /** a game as a card: its cover, its title, its size, how it stands, and a tick. */
    private View card(Rom rom, boolean ticked) {
        LinearLayout card = new LinearLayout(this);
        card.setOrientation(LinearLayout.HORIZONTAL);
        card.setGravity(Gravity.CENTER_VERTICAL);
        card.setBackground(Theme.card(this));
        card.setPadding(dp(12), dp(12), dp(8), dp(12));
        card.setFocusable(true);
        card.setClickable(true);
        FrameLayout cover = new FrameLayout(this);
        cover.setBackground(Theme.box(this, Theme.CELL, 5));
        cover.setClipToOutline(true);
        FrameLayout.LayoutParams fill = new FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT);
        rom.letters = Theme.wide(new TextView(this), 17, true);
        rom.letters.setTextColor(Theme.QUIET);
        rom.letters.setGravity(Gravity.CENTER);
        cover.addView(rom.letters, fill);
        rom.iconView = new ImageView(this);
        rom.iconView.setScaleType(ImageView.ScaleType.FIT_XY);
        cover.addView(rom.iconView, fill);
        card.addView(cover, new LinearLayout.LayoutParams(dp(48), dp(48)));
        LinearLayout words = new LinearLayout(this);
        words.setOrientation(LinearLayout.VERTICAL);
        words.setPadding(dp(12), 0, dp(4), 0);
        rom.name = Theme.name(new Crawl(this, 2), Theme.BODY);
        words.addView(rom.name);
        LinearLayout facts = new LinearLayout(this);
        TextView size = Theme.mono(new TextView(this), 12, Theme.QUIET, false);
        size.setText(Scene.gb(rom.size));
        size.setMaxLines(1);
        facts.addView(size);
        rom.tag = Theme.mono(new TextView(this), Theme.LABEL, Theme.QUIET, true);
        rom.tag.setPadding(dp(10), 0, 0, 0);
        rom.tag.setMaxLines(1);
        facts.addView(rom.tag);
        facts.setGravity(Gravity.CENTER_VERTICAL);
        words.addView(facts);
        card.addView(words, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        // the tick is the card's own: it shows it, the card takes the press
        CheckBox check = new CheckBox(this);
        Theme.check(check, Theme.TEXT, 15);
        check.setClickable(false);
        check.setFocusable(false);
        check.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
        check.setChecked(ticked);
        card.setSelected(ticked);
        check.setOnCheckedChangeListener((box, checked) -> {
            card.setSelected(checked);
            card.setContentDescription(rom.title + (checked ? ", ticked" : ", not ticked"));
            queueDone = false;
            updateStart();
            updateDeck();
        });
        card.addView(check);
        card.setContentDescription(rom.title + (ticked ? ", ticked" : ", not ticked"));
        card.setOnClickListener(v -> check.toggle());
        romChecks.add(check);
        shownRoms.add(rom);
        Story story = new Story(rom.title, "");
        story.of = rom;
        details.put(card, story);
        dress(rom);
        return card;
    }

    /** the games in a chosen folder and the folders in it, a card each. */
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
                showList();
                updateDeck();
            });
        }).start();
    }

    /** the cards as the mode has them: a folder's games to build, or the ones built already to build again. */
    private void showList() {
        romChecks.clear();
        shownRoms.clear();
        romList.removeAllViews();
        newTab.setSelected(!updating);
        againTab.setSelected(updating);
        newTab.setText(foundRoms.isEmpty() ? "New" : "New (" + foundRoms.size() + ")");
        folderSplit.setVisibility(updating ? View.GONE : View.VISIBLE);
        buildClutter();
        List<Rom> roms = new ArrayList<>();
        if (updating) {
            // the games an older Pocket Native built first, ticked
            String now = version();
            rebuilding.clear();
            // Download Play's children build again with the games they came from
            games.stream().filter(folder -> !downloadPlay(folder)).forEach(rebuilding::add);
            Collections.sort(rebuilding, (a, b) -> Boolean.compare(now.equals(builtWith(a)), now.equals(builtWith(b))));
            for (File folder : rebuilding) {
                Rom rom = new Rom();
                rom.folder = folder;
                rom.title = name(folder);
                rom.icon = iconOf(folder);
                rom.size = Folders.rom(Folders.root(folder), folder.getName()).length();
                rom.built = builtWith(folder);
                rom.current = now.equals(rom.built);
                roms.add(rom);
            }
            listHelp.setText("Your games, built again with this version of Pocket Native, for its fixes and with what each learned while you played: the shaders it built and the places it interpreted. Saves stay.");
            folderLabel.setText(roms.isEmpty() ? "No games built yet" : roms.stream().allMatch(rom -> rom.current) ? "All built with this version" : "Older ones first");
        } else {
            for (Document file : foundRoms) {
                Rom rom = romsRead.get(file.id);
                if (rom == null) {
                    rom = new Rom();
                    rom.title = titleOf(file.name);
                    rom.size = file.size;
                }
                rom.file = file;
                rom.extras = (int) foundExtras.getOrDefault(file, Collections.emptyList()).stream().filter(extra -> extra.on).count();
                roms.add(rom);
            }
            listHelp.setText("Tick games to build them for this device. They're your own dumps: .3ds, .cci, .cia, .zcci or .zcia, in the folder or the ones inside it. Precache works their shaders out ahead, so the first start takes longer and play doesn't stutter. Keys are for encrypted games only.");
            folderLabel.setText(buildFolder == null ? "No folder chosen" : roms.isEmpty() ? "No 3DS games in " + folderName() : "");
        }
        // side by side where there's room, a game's updates and mods under its row
        int across = controlsWide() >= 520 ? 2 : 1;
        for (int i = 0; i < roms.size(); i += across) {
            LinearLayout line = new LinearLayout(this);
            List<Rom> here = roms.subList(i, Math.min(roms.size(), i + across));
            for (Rom rom : here) {
                line.addView(card(rom, updating && !rom.current), new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1));
            }
            if (here.size() < across) {
                // as tall as the row, like the cards: one of its own height would have the row take that, and squash the card
                line.addView(new android.widget.Space(this), new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1));
            }
            romList.addView(line);
            for (Rom rom : here) {
                for (Extra extra : rom.file == null ? Collections.<Extra>emptyList() : foundExtras.getOrDefault(rom.file, Collections.emptyList())) {
                    CheckBox box = new CheckBox(this);
                    box.setText((across > 1 ? rom.title + ": " : "") + extra.name + "  (" + extra.detail + ")");
                    Theme.check(box, Theme.QUIET, 14);
                    box.setChecked(extra.on);
                    box.setOnCheckedChangeListener((view, checked) -> {
                        extra.on = checked;
                        rom.extras += checked ? 1 : -1;
                        updateDeck();
                    });
                    LinearLayout.LayoutParams indent = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT);
                    indent.leftMargin = dp(24);
                    romList.addView(box, indent);
                }
            }
        }
        List<Rom> unread = new ArrayList<>(roms);
        unread.removeIf(rom -> rom.file == null || romsRead.containsKey(rom.file.id));
        if (!unread.isEmpty()) {
            unread.forEach(rom -> romsRead.put(rom.file.id, rom));
            readRoms(buildFolder, unread);
        }
        if (roms.isEmpty()) {
            romList.addView(nothingToBuild());
        }
        countBuilt();
        selectAll.setEnabled(roms.size() > 1);
        selectAll.setAlpha(roms.size() > 1 ? 1f : 0.4f);
        updateStart();
    }

    /** in the cards' place while there are none: what to do about it, and pressing it does it. */
    private View nothingToBuild() {
        LinearLayout box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setGravity(Gravity.CENTER);
        box.setBackground(Theme.card(this));
        box.setPadding(dp(20), dp(28), dp(20), dp(28));
        box.setFocusable(true);
        box.setClickable(true);
        box.setOnClickListener(v -> {
            if (updating) {
                mode(false);
            } else {
                folderSplit.performClick();
            }
        });
        ImageView picture = new ImageView(this);
        picture.setImageDrawable(Theme.pictogram(this, "folder", 44, Theme.LIT));
        box.addView(picture, new LinearLayout.LayoutParams(dp(44), dp(44)));
        TextView words = Theme.wide(new TextView(this), 18, true);
        words.setText(updating ? "Nothing built yet" : buildFolder == null ? "Choose your games' folder" : "Choose another folder");
        words.setTextColor(Theme.TEXT);
        words.setGravity(Gravity.CENTER);
        words.setPadding(0, dp(12), 0, 0);
        box.addView(words);
        describe(box, "Folder", "Where your .3ds, .cci, .cia, .zcci and .zcia files are. The folders inside it are searched too.");
        return box;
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
        startButton.setAlpha(ticked > 0 && !building ? 1f : 0.4f);
        buildName.setText(building ? "Building" : ticked == 0 ? "Build" : ticked == 1 ? "Build 1 game" : "Build " + ticked + " games");
        startSub.setText(building ? "goes on in the background" : ticked == 0 ? "tick some games" : prefs().getBoolean("build_precache", true) ? "with shader precache" : "without precache");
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
                    .setMessage(cia + (cia == 1 ? " of these is an encrypted .cia" : " of these are encrypted .cia files") + ", which can't be built without your console's keys. Add them with Keys, or untick those games.")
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
        folderSplit.setEnabled(false);
        folderSplit.setAlpha(0.4f);
        queueIcons.clear();
        queueNames.clear();
        queueMarks.clear();
        for (int i = 0; i < romChecks.size(); i++) {
            if (romChecks.get(i).isChecked()) {
                queueIcons.add(shownRoms.get(i).icon);
                queueNames.add(shownRoms.get(i).title);
                queueMarks.add(1);
            }
        }
        queueAt = 0;
        queueMarks.set(0, 4);
        queueDone = false;
        buildStep = 0;
        buildPermille = -1;
        buildSays = "Starting";
        buildSince = android.os.SystemClock.uptimeMillis();
        focused = null;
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
        updateDeck();
    }

    /**
     * the step a line of the build's is from, as recompiler/src/kit.rs says
     * them; -1 for one that's no step's. They only go on, a Download Play child
     * built along doesn't take them back.
     */
    private static int stepOf(String says) {
        if (says.startsWith("Copying the game in") || says.startsWith("decrypting") || says.startsWith("decompressing")) {
            return 0;
        } else if (says.startsWith("recompiling")) {
            return 1;
        } else if (says.startsWith("finding the game's shaders")) {
            return 2;
        } else if (says.startsWith("making the system font") || says.startsWith("putting Pocket Native") || says.startsWith("copying the game") || says.startsWith("the game is in roms")) {
            return 3;
        }
        return -1;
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
            if (index != queueAt && index < queueMarks.size() && code != FINISHED) {
                queueAt = index;
                buildStep = 0;
                buildPermille = -1;
                queueMarks.set(index, 4);
            }
            if (code == PROGRESS) {
                String says = data.getString("note", "");
                boolean measured = data.getInt("of") > 0;
                buildPermille = measured ? (int) (data.getInt("done") * 1000L / data.getInt("of")) : -1;
                buildStep = Math.max(buildStep, stepOf(says));
                buildSays = says.isEmpty() || says.equals(name) ? "Starting" : cap(says);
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
                    failuresLabel.append((index < queueNames.size() ? queueNames.get(index) : name) + ": " + error + "\n");
                }
                if (index < queueMarks.size()) {
                    queueMarks.set(index, error == null ? 2 : 3);
                }
                takeBuiltQuietly();
            } else if (code == FINISHED) {
                building = false;
                buildTime.stop();
                buildTook = (android.os.SystemClock.uptimeMillis() - buildSince) / 1000;
                queueDone = true;
                focused = null;
                folderSplit.setEnabled(true);
                folderSplit.setAlpha(1f);
                romChecks.forEach(check -> check.setChecked(false));
                queueDone = true;
                int built = data.getInt("built");
                currentBar.setIndeterminate(false);
                currentBar.setProgress(1000);
                totalBar.setProgress(1000);
                currentLabel.setText(built == count ? (count == 1 ? "Built. " : "All " + count + " built. ") + "Back to games to play." : "Built " + built + " of " + count + ".");
                totalLabel.setText("");
                noteLabel.setText(failuresLabel.length() > 0 ? "The build's log is build.log beside the games." : "");
                updateStart();
            }
            // the deck follows, four times a second at most
            if (tab == BUILD && (code != PROGRESS || android.os.SystemClock.uptimeMillis() - deckDrawn > 250)) {
                updateDeck();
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
        // the deck on the other display, given back to the launcher by the game that had it
        showDeckScreen();
        // a builder that died never said it finished
        if (building && !busyBuilding()) {
            building = false;
            folderSplit.setEnabled(true);
            folderSplit.setAlpha(1f);
            updateStart();
        }
        // while the page builds, it takes each game in as it is done
        if (!building) {
            takeBuilt();
        }
        // back from letting the app manage all files
        if (askedForFiles) {
            askedForFiles = false;
            showSettings("Storage");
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
                    if (tab == SETTINGS && "Filters and overlay".equals(category)) {
                        showSettings("Filters and overlay");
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
                    if (mali()) {
                        // only Vulkan draws with it
                        Drivers.useRenderer(this, "vulkan");
                        said = "Driver installed, Vulkan is on";
                    }
                } catch (Drivers.NotDriver error) {
                    said = "Not a driver";
                }
                runOnUiThread(() -> {
                    if (tab == SETTINGS && "API/driver".equals(category)) {
                        showSettings("API/driver");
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
        Theme.bar(bar);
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
            Document rom = null, code = null, whole = null, built = null, font = null, update = null, dlc = null;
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
                } else if ("title.whole".equals(document.name)) {
                    whole = document;
                } else if ("built.txt".equals(document.name)) {
                    built = document;
                } else if ("shared_font.bin".equals(document.name)) {
                    font = document;
                } else if (miiParts(document.name)) {
                    mii.add(document);
                }
            }
            File incoming = incoming();
            copy(open(tree, rom.id), new File(incoming, "game.3ds"), "game.3ds", rom.size, progress);
            copy(open(tree, code.id), new File(incoming, "title.so"), "title.so", code.size, progress);
            if (whole != null) {
                copy(open(tree, whole.id), new File(incoming, "title.whole"), "title.so", whole.size, progress);
            }
            if (built != null) {
                copy(open(tree, built.id), new File(incoming, "built.txt"), "title.so", built.size, progress);
            }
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
        File whole = new File(code.getParentFile(), id + ".whole");
        if (whole.isFile()) {
            put(tree, into, "title.whole", new FileInputStream(whole), whole.length(), progress);
        }
        // what the handheld reads, and of what playing made the saves, the
        // shaders it learned and its settings, not logs or this phone's leftovers
        List<String> kept = new ArrayList<>(java.util.Arrays.asList("sysdata", "vertex", "title.hints", "name.txt", "icon.png", "built.txt"));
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
        String[][] launchers = {{named.trim().isEmpty() ? id : named.trim(), id}, {"Pocket Native", "manage"}};
        for (String[] of : launchers) {
            byte[] launcher = ("#!/bin/bash\nd=\"$(dirname \"$0\")\"; [ -f \"$d/engine/run\" ] || d=\"$d/Pocket Native\"\nexec bash \"$d/engine/run\" " + of[1] + "\n").getBytes(StandardCharsets.UTF_8);
            put(tree, top, of[0] + ".sh", new java.io.ByteArrayInputStream(launcher), launcher.length, progress);
        }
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
                        : name.equals("assets/logo/pocket-native.png") ? "icon.png"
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
                } else if ("title.whole".equals(name) || "built.txt".equals(name)) {
                    copy(zip, new File(incoming, name), "title.so", entry.getSize(), progress);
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

    /** a game's title from its SMDH, English or else Japanese, the full one where the short is cut; empty for none. */
    private static String smdhTitle(byte[] smdh) {
        for (int language : new int[] {1, 0}) {
            int at = 0x8 + language * 0x200;
            String title = new String(smdh, at, 0x80, StandardCharsets.UTF_16LE).split("\0")[0].trim().replaceAll("\\s+", " ");
            String full = new String(smdh, at + 0x80, 0x100, StandardCharsets.UTF_16LE).split("\0")[0].trim().replaceAll("\\s+", " ");
            if (full.length() > title.length() && full.startsWith(title.replaceAll("\u2026$", ""))) {
                title = full;
            }
            if (!title.isEmpty()) {
                return title;
            }
        }
        return "";
    }

    /** the SMDH's large icon: 48x48 RGB565, in 8x8 tiles, each in Morton order. */
    private static Bitmap smdhIcon(byte[] smdh) {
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
        return Bitmap.createBitmap(pixels, 48, 48, Bitmap.Config.ARGB_8888);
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
                String title = smdhTitle(smdh);
                if (!title.isEmpty()) {
                    try (OutputStream out = new FileOutputStream(new File(folder, "name.txt"))) {
                        out.write(title.getBytes(StandardCharsets.UTF_8));
                    }
                }
                Bitmap icon = smdhIcon(smdh);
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
                new Category("Display", "How games fill the screens", this::display),
                new Category("Graphics", "Resolution, smooth scaling and speed", this::graphics),
                new Category("Filters and overlay", "What's laid over a game", this::filters),
                new Category("Controls", "Touch controls, sticks and buttons", this::controls),
                new Category("API/driver", "What games draw with, and the GPU's driver", this::driver),
                new Category("Storage", "Where games are kept, the games' logs", this::storage),
                new Category("Personalisation", "Dark or light, the accent colour, and how the menus move", this::personal),
                new Category("About", "Pocket Native " + version() + (updateOut == null ? ", updates" : ", " + updateOut + " is out"), this::about));
    }

    /** Settings, the list of its pages, or the one named. */
    private void showSettings(String name) {
        int y = tab == SETTINGS && name != null && name.equals(category) ? settingsPage.getScrollY() : 0;
        // the page filled anew by a choice on it keeps the picture it had
        Story had = tab == SETTINGS && name != null && name.equals(category) ? focused : null;
        Category shown = KEYBOARD.equals(name) ? new Category(KEYBOARD, "", this::keyboard) : null;
        for (Category each : categories()) {
            if (each.name.equals(name)) {
                shown = each;
            }
        }
        int deep = category == null ? 0 : KEYBOARD.equals(category) ? 2 : 1, into = shown == null ? 0 : KEYBOARD.equals(name) ? 2 : 1;
        boolean turned = tab == SETTINGS && deep != into;
        askedOwn &= shown != null && shown.name.equals(category);
        category = shown == null ? null : name;
        newPage();
        showTab(SETTINGS);
        LinearLayout page = page();
        if (shown == null) {
            settingsTiles(page);
        } else {
            page.addView(title(shown.name, v -> showSettings(KEYBOARD.equals(name) ? "Controls" : null)));
            shown.fill.fill(page);
        }
        focused = had;
        tellOnDeck(page);
        settingsPage.removeAllViews();
        settingsPage.addView(page);
        if (turned) {
            enter(page, into > deep ? 1 : -1);
        }
        updateDeck();
        settingsPage.post(() -> settingsPage.scrollTo(0, y));
    }

    /** Settings' pages as tiles, each with what's set on it now. */
    private void settingsTiles(LinearLayout page) {
        float resolution = figure(setting("resolution", "1.0"), 1);
        int aspect = java.util.Arrays.asList(ASPECTS).indexOf(word("aspect", "Original"));
        long free = volumes().isEmpty() ? 0 : volumes().get(0).getUsableSpace();
        String cap = setting("frame_cap", ""), filter = screensValue("filter", "");
        String[] now = {
            (aspect < 0 ? word("aspect", "") : ASPECT_NAMES[aspect]) + "\n" + (oneScreen().exists() ? "Both on one" : "Layout, shape"),
            (resolution == 1 ? "Native" : (resolution < 1 ? String.valueOf(resolution) : String.valueOf(Math.round(resolution))) + "x") + "\n" + (cap.isEmpty() ? "Cap by device" : "1000".equals(cap) ? "Unlimited" : cap + " fps"),
            (filter.isEmpty() ? "No filter" : filterName(filter)) + "\nFps " + ("true".equals(setting("show_fps", "false")) ? "on" : "off"),
            "Touch " + ("false".equals(setting("touch_controls", "true")) ? "off" : "on") + "\nSticks, keyboard",
            (Drivers.vulkan(this, turnip()) ? "Vulkan" : "OpenGL ES") + "\n" + gpuName(),
            Math.max(0, games.size() - 1) + (games.size() == 2 ? " game" : " games") + "\n" + Scene.gb(free) + " free",
            (Accent.light ? "Light" : "Dark") + "\nMotion " + (Glide.motion ? "on" : "off"),
            version() + "\n" + (updateOut == null ? "Updates" : updateOut + " is out"),
        };
        String[] pictures = {"display", "speed", "overlay", "device", "chip", "storage", "palette", "about"};
        List<Category> all = categories();
        LinearLayout grid = new LinearLayout(this);
        grid.setOrientation(LinearLayout.VERTICAL);
        grid.setPadding(dp(8), dp(6), dp(8), 0);
        int across = controlsWide() >= 560 ? 4 : controlsWide() >= 300 ? 2 : 1;
        // the names in one size, the biggest the longest fits its tile in
        android.graphics.Paint measure = new android.graphics.Paint();
        measure.setTypeface(Theme.heading());
        measure.setLetterSpacing(0.03f);
        int size = 18;
        for (Category each : all) {
            do {
                measure.setTextSize(TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, size, getResources().getDisplayMetrics()));
            } while (measure.measureText(each.name.toUpperCase(java.util.Locale.ROOT)) > dp((controlsWide() - 16) / across - 22) && --size > 13);
        }
        LinearLayout line = null;
        for (int i = 0; i < all.size(); i++) {
            Category each = all.get(i);
            if (i % across == 0) {
                line = new LinearLayout(this);
                grid.addView(line, new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
            }
            LinearLayout tile = new LinearLayout(this);
            tile.setOrientation(LinearLayout.VERTICAL);
            tile.setBackground(Theme.card(this));
            tile.setPadding(dp(14), dp(15), dp(6), dp(12));
            tile.setFocusable(true);
            tile.setClickable(true);
            tile.setOnClickListener(v -> showSettings(each.name));
            boolean calls = i == 7 && updateOut != null;
            ImageView picture = new ImageView(this);
            picture.setImageDrawable(Theme.pictogram(this, pictures[i], 30, calls ? Theme.SIGNAL : Theme.LIT));
            tile.addView(picture, new LinearLayout.LayoutParams(dp(30), dp(30)));
            TextView name = Theme.wide(new TextView(this), size, true);
            name.setText(each.name);
            name.setTextColor(Theme.TEXT);
            name.setLetterSpacing(0.03f);
            name.setPadding(0, dp(12), 0, dp(3));
            name.setMaxLines(1);
            name.setEllipsize(android.text.TextUtils.TruncateAt.END);
            tile.addView(name);
            TextView values = Theme.body(new Crawl(this, 2), Theme.HELP, calls ? Theme.SIGNAL : Theme.QUIET);
            values.setText(now[i]);
            values.setMinLines(2);
            tile.addView(values);
            describe(tile, each.name, each.about + ".");
            line.addView(tile, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        }
        page.addView(grid);
    }

    /** a setting of many steps, on a slider, its value beside its name. */
    private View slide(String title, String help, String[] labels, int chosen, Pick pick) {
        LinearLayout section = new LinearLayout(this);
        section.setOrientation(LinearLayout.VERTICAL);
        section.setPadding(dp(10), dp(12), dp(10), 0);
        LinearLayout head = new LinearLayout(this);
        head.setGravity(Gravity.CENTER_VERTICAL);
        head.setPadding(dp(4), 0, dp(4), 0);
        TextView name = Theme.name(new TextView(this), Theme.NAME);
        name.setText(title);
        head.addView(name, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        TextView value = Theme.wide(new TextView(this), 18, true);
        value.setTextColor(Theme.LIT);
        value.setText(labels[Math.max(0, chosen)]);
        value.setTag("value");
        head.addView(value);
        section.addView(head);
        if (!help.isEmpty() && !deckShown()) {
            TextView about = Theme.body(new TextView(this), Theme.HELP, Theme.QUIET);
            about.setText(help);
            about.setPadding(dp(4), dp(2), dp(4), 0);
            section.addView(about);
        }
        Slider slider = new Slider(this, title, labels, chosen, which -> {
            value.setText(labels[which]);
            pick.picked(which);
            updateDeck();
        });
        slider.setTag("slider");
        describe(section, title, help);
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(62));
        params.topMargin = dp(4);
        section.addView(slider, params);
        return section;
    }

    private void display(LinearLayout page) {
        String[] orientations = ORIENTATIONS;
        int laid = -1;
        for (int i = 0; i < LAYOUTS.length; i++) {
            laid = LAYOUTS[i][0].equals(screensValue("layout", "BigTop")) && LAYOUTS[i][1].equals(screensValue("swapped", "false")) ? i : laid;
        }
        String[] named = new String[LAYOUTS.length];
        for (int i = 0; i < named.length; i++) {
            named[i] = LAYOUTS[i][2];
        }
        page.addView(choice("Orientation", "How games are held. Auto turns with the device.",
                new String[] {"Auto", "Landscape", "Portrait"}, new String[] {"auto", "16:9", "9:16"},
                indexOf(orientations, prefs().getString("orientation", "auto")), true,
                which -> prefs().edit().putString("orientation", orientations[which]).apply()));
        page.addView(choice("Layout", "How the two screens are arranged, in every game without a layout of its own.", named, laid, true, which -> {
            boolean more = "Overlay".equals(screensValue("layout", "BigTop"));
            putScreens("layout", "\"" + LAYOUTS[which][0] + "\"", "swapped", LAYOUTS[which][1]);
            // Overlay has more to set
            if (tab == SETTINGS && more != "Overlay".equals(LAYOUTS[which][0])) {
                showSettings("Display");
            }
            reach("screens", "layout");
        }));
        ownRow(page, "screens", "layout");
        if ("Overlay".equals(screensValue("layout", "BigTop"))) {
            String[] corners = {"TopLeft", "TopRight", "BottomLeft", "BottomRight"};
            page.addView(choice("Small screen position", "The corner the small screen is in.", new String[] {"Top left", "Top right", "Bottom left", "Bottom right"},
                    java.util.Arrays.asList(corners).indexOf(screensValue("small_corner", "BottomRight")), true, which -> putScreens("small_corner", "\"" + corners[which] + "\"")));
            String[] sizes = {"20", "25", "30", "35", "40", "45", "50"}, shades = {"25", "50", "75", "100"};
            page.addView(slide("Small screen size", "", percents(sizes), Math.max(0, java.util.Arrays.asList(sizes).indexOf(screensValue("small_size", "35"))), which -> putScreens("small_size", sizes[which])));
            page.addView(slide("Small screen opacity", "Lower shows more of the game behind it.", percents(shades), Math.max(0, java.util.Arrays.asList(shades).indexOf(screensValue("small_solid", "75"))), which -> putScreens("small_solid", shades[which])));
        }
        String[] aspects = ASPECTS;
        page.addView(choice("Aspect ratio", "The screens' shape: as on the 3DS, scaled by whole pixels, the top one wider or narrower, or both stretched to fill.",
                ASPECT_NAMES, new String[] {"5:3", "integer", "4:3", "16:10", "16:9", "stretch", "4:3"},
                indexOf(aspects, setting("aspect", "\"Original\"").replace("\"", "")), true,
                which -> putSetting("aspect", "\"" + aspects[which] + "\"")));
        page.addView(set("Widescreen", "More of the 3D at the sides on a wide screen, the rest stretched a little. Auto turns it on for wide screens.", "widescreen",
                new String[] {"Auto", "On", "Off"}, new String[] {"\"Auto\"", "\"On\"", "\"Off\""}, "\"Auto\"", true));
        boolean second = getSystemService(DisplayManager.class).getDisplays(DisplayManager.DISPLAY_CATEGORY_PRESENTATION).length > 0;
        page.addView(choice("Screens", second ? "With a second display, the bottom screen can go on it by itself." : "For handhelds with a second display. This one has one.",
                new String[] {"One each", "Both on one"}, new String[] {"two", "one"}, oneScreen().exists() ? 1 : 0, second,
                which -> {
                    File flag = oneScreen();
                    if (which == 0) {
                        flag.delete();
                        showDeckScreen();
                    } else {
                        hideDeckScreen();
                        flag.getParentFile().mkdirs();
                        try {
                            new FileOutputStream(flag).close();
                        } catch (IOException ignored) {
                        }
                    }
                }));
        page.addView(set("Fill the display", "With a display for each screen: which of them are stretched to its edges.", "stretched",
                new String[] {"Off", "Top", "Bottom", "Both"}, new String[] {"\"Off\"", "\"Top\"", "\"Bottom\"", "\"Both\""}, "\"Off\"", second));
        page.addView(note(LATER));
    }

    private static final String LATER = "A game that's open takes most changes up when you go back to it, resolution and the driver the next time it starts. Its own menu, the Menu button or Back, changes them too.";

    /** whether it was asked, since the page opened, what to do about games that go by their own. */
    private boolean askedOwn;

    /** whether a line of a game's settings is its own layout and filter, or its own frame cap; table is the one it's in. */
    private static boolean ownLine(String what, String table, String line) {
        return "screens".equals(what) ? table.equals("screens") || table.startsWith("screens.") || table.isEmpty() && line.matches("\\s*(layout|swapped)\\s*=.*") : table.isEmpty() && line.matches("\\s*frame_cap\\s*=.*");
    }

    /** a game's settings without its own of that, null when it has none. */
    private static String without(String what, File game) {
        String text;
        try {
            text = new String(readAll(gameSettings(game)), StandardCharsets.UTF_8);
        } catch (IOException none) {
            return null;
        }
        StringBuilder kept = new StringBuilder();
        String table = "";
        boolean own = false;
        for (String line : text.split("\n")) {
            if (line.trim().startsWith("[")) {
                table = line.trim().replaceAll("^\\[+\\s*|\\s*\\]+.*$", "");
            }
            if (ownLine(what, table, line)) {
                own = true;
            } else {
                kept.append(line).append('\n');
            }
        }
        return own ? kept.toString() : null;
    }

    /** the games that go by their own, which one keeps once it's changed in its menu. */
    private List<File> own(String what) {
        List<File> found = new ArrayList<>();
        for (File game : games) {
            if (without(what, game) != null) {
                found.add(game);
            }
        }
        return found;
    }

    private String names(List<File> of) {
        List<String> names = new ArrayList<>();
        of.forEach(game -> names.add(name(game)));
        return String.join(", ", names);
    }

    /** asked once a visit to the page, when a choice on it doesn't reach every game. */
    private void reach(String what, String named) {
        if (!askedOwn && !own(what).isEmpty()) {
            askedOwn = true;
            askOwn(what, named);
        }
    }

    private void askOwn(String what, String named) {
        List<File> own = own(what);
        if (own.isEmpty()) {
            return;
        }
        boolean one = own.size() == 1;
        new AlertDialog.Builder(this).setTitle(one ? name(own.get(0)) + " has its own " + named : own.size() + " games have their own " + named)
                .setMessage((one ? "" : names(own) + ".\n\n") + "It was changed in the menu in game, so this page's choice doesn't reach " + (one ? "it" : "them") + "."
                        + ("screens".equals(what) ? " Layout and filter are kept together and go together." : ""))
                .setPositiveButton("Use this page's", (dialog, which) -> {
                    for (File game : own) {
                        String left = without(what, game);
                        if (left == null) {
                            continue;
                        }
                        File file = gameSettings(game), part = new File(file.getPath() + ".part");
                        try {
                            try (FileOutputStream out = new FileOutputStream(part)) {
                                out.write(left.getBytes(StandardCharsets.UTF_8));
                            }
                            if (!part.renameTo(file)) {
                                throw new IOException("the file can't be replaced");
                            }
                        } catch (IOException error) {
                            part.delete();
                            Toast.makeText(this, name(game) + " did not change: " + error.getMessage(), Toast.LENGTH_LONG).show();
                        }
                    }
                    if (tab == SETTINGS && category != null) {
                        showSettings(category);
                    }
                })
                .setNegativeButton(one ? "Keep its own" : "Keep theirs", null).show();
    }

    /** the games a page's choice doesn't reach, under it. */
    private void ownRow(LinearLayout page, String what, String named) {
        List<File> own = own(what);
        if (!own.isEmpty()) {
            page.addView(row(own.size() == 1 ? "1 game has its own " + named : own.size() + " games have their own " + named, names(own), v -> askOwn(what, named)));
        }
    }
    /** the layouts, as the menu in game has them: each its name in settings.toml, whether the screens trade places, and what it's called. */
    private static final String[][] LAYOUTS = {
        {"BigTop", "false", "Big top"}, {"BigTop", "true", "Swapped"}, {"TopOnly", "false", "Top only"}, {"TopOnly", "true", "Bottom only"},
        {"SideBySide", "false", "Side by side"}, {"BigBeside", "false", "Small beside"}, {"Original", "false", "Original size"},
        {"Overlay", "false", "Overlay"}, {"Overlay", "true", "Overlay, swapped"}, {"Hybrid", "false", "Hybrid"}, {"Hybrid", "true", "Hybrid, swapped"},
    };

    private static String[] percents(String[] numbers) {
        String[] out = new String[numbers.length];
        for (int i = 0; i < out.length; i++) {
            out[i] = numbers[i] + "%";
        }
        return out;
    }

    /** one of settings.toml's settings, its choices as written there. */
    private View set(String title, String help, String key, String[] labels, String[] values, String fallback, boolean enabled) {
        return choice(title, help, labels, java.util.Arrays.asList(values).indexOf(setting(key, fallback)), enabled, which -> putSetting(key, values[which]));
    }

    private View onOff(String title, String help, String key, boolean fallback) {
        return set(title, help, key, new String[] {"Off", "On"}, new String[] {"false", "true"}, String.valueOf(fallback), true);
    }

    /** the layout and the filter every game without its own goes by, kept in a table of their own. */
    private String screensValue(String key, String fallback) {
        Toml file = Toml.read(settingsFile(), true);
        Toml.Entry entry = file == null ? null : file.get("screens", key);
        if (entry == null && file != null && file.table("screens") == null) {
            // before there was a table the layout was a setting like the others
            entry = file.get(null, key);
        }
        return entry == null ? fallback : entry.text != null ? entry.text : entry.raw;
    }

    /** keys and their values, in turn, into that table. */
    private void putScreens(String... pairs) {
        Toml file = Toml.read(settingsFile(), true);
        if (file == null) {
            Toast.makeText(this, "The settings file can't be changed here, the menu in game does", Toast.LENGTH_LONG).show();
            return;
        }
        if (file.table("screens") == null) {
            // the table is the whole of it, so what held before goes in too
            String layout = screensValue("layout", "BigTop"), swapped = screensValue("swapped", "false");
            file.set("screens", "layout", "\"" + layout + "\"");
            file.set("screens", "swapped", swapped);
        }
        for (int i = 0; i < pairs.length; i += 2) {
            file.set("screens", pairs[i], pairs[i + 1]);
        }
        try {
            file.write(settingsFile());
        } catch (IOException error) {
            Toast.makeText(this, "Could not save the setting: " + error.getMessage(), Toast.LENGTH_LONG).show();
        }
    }

    /** a filter's own name from its path. */
    private static String filterName(String filter) {
        return filter.substring(filter.lastIndexOf('/') + 1).replaceFirst("(?i)\\.(glslp?|slangp?)$", "");
    }

    /** the filters imported, each its path in the filters folder, as the engine finds them. */
    private List<String> ownFilters() {
        List<String> found = new ArrayList<>();
        for (File file : importedFilters()) {
            ownFilters(file, file.getName(), found, 0);
        }
        return found;
    }

    private static void ownFilters(File file, String path, List<String> found, int deep) {
        if (found.size() >= 1000 || deep > 6) {
            return;
        }
        File[] inside = file.listFiles(each -> !each.getName().startsWith("."));
        if (inside == null) {
            if (path.toLowerCase(java.util.Locale.ROOT).matches(".*\\.(glsl|glslp|slang|slangp)")) {
                found.add(path);
            }
            return;
        }
        java.util.Arrays.sort(inside, (a, b) -> a.getName().compareToIgnoreCase(b.getName()));
        for (File each : inside) {
            ownFilters(each, path + "/" + each.getName(), found, deep + 1);
        }
    }

    private void filters(LinearLayout page) {
        String[] built = {"", "LCD grid", "Scanlines"};
        String now = screensValue("filter", "");
        page.addView(choice("Filter", "Over both screens, in every game without a filter of its own.", new String[] {"Off", "LCD grid", "Scanlines"},
                java.util.Arrays.asList(built).indexOf(now), true, which -> {
                    putScreens("filter", Toml.string(built[which]));
                    if (tab == SETTINGS && !java.util.Arrays.asList(built).contains(now)) {
                        showSettings("Filters and overlay");
                    }
                    reach("screens", "filter");
                }));
        ownRow(page, "screens", "filter");
        List<File> added = importedFilters();
        List<String> own = ownFilters();
        if (!own.isEmpty()) {
            String[] labels = new String[own.size()];
            for (int i = 0; i < labels.length; i++) {
                labels[i] = own.get(i).replaceFirst("(?i)\\.(glslp?|slangp?)$", "");
            }
            page.addView(pick("Your filters", "The ones you imported. Some are slow on handhelds: turn on Show fps to see.", labels, own.indexOf(now), which -> {
                putScreens("filter", Toml.string(own.get(which)));
                showSettings("Filters and overlay");
                reach("screens", "filter");
            }));
        }
        page.addView(heading("Overlay"));
        page.addView(onOff("Show fps", "The frame rate and the temperatures.", "show_fps", false));
        page.addView(onOff("Clock and battery", "The time and what's left of the battery, bottom left.", "show_clock", true));
        page.addView(onOff("Shader popup", "A notice while shaders build.", "show_building", true));
        page.addView(onOff("Saving popup", "A notice while the game saves, so you don't power off.", "show_saving", true));
        page.addView(heading("Your own filters"));
        page.addView(row("Import filters", "A folder of RetroArch, Dolphin, Citra or Azahar shaders (.glsl, .glslp, .slang, .slangp)", v -> startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE), IMPORT_FILTERS)));
        if (!added.isEmpty()) {
            page.addView(row("Delete filters", "Remove a folder you imported", v -> deleteFilters(added)));
        }
        page.addView(note(LATER));
    }

    private void graphics(LinearLayout page) {
        String[] resolutions = {"0.5x", "0.75x", "Native", "2x", "3x", "4x", "5x", "6x", "7x", "8x", "9x", "10x"};
        String[] times = {"0.5", "0.75", "1.0", "2.0", "3.0", "4.0", "5.0", "6.0", "7.0", "8.0", "9.0", "10.0"};
        int resolution = 2;
        try {
            double set = Double.parseDouble(setting("resolution", "1.0"));
            resolution = set < 0.625 ? 0 : set < 1 ? 1 : (int) Math.min(Math.round(set) + 1, times.length - 1);
        } catch (NumberFormatException ignored) {
        }
        page.addView(slide("Resolution", "How sharp the 3D is drawn, times the 3DS's own. Higher takes more of the GPU.",
                resolutions, resolution, which -> putSetting("resolution", times[which])));
        page.addView(choice("Smooth scaling", "Blends the pixels as the screens are scaled to fit. Off is sharper, with uneven pixels.",
                new String[] {"On", "Off"}, "false".equals(setting("smooth", "true")) ? 1 : 0, true,
                which -> putSetting("smooth", which == 0 ? "true" : "false")));
        page.addView(heading("Speed"));
        float rate = getWindowManager().getDefaultDisplay().getRefreshRate();
        List<String> labels = new ArrayList<>(java.util.Arrays.asList("20", "30", "60")), values = new ArrayList<>(labels);
        for (int more : new int[] {90, 120}) {
            if (more <= Math.round(rate)) {
                labels.add(String.valueOf(more));
                values.add(String.valueOf(more));
            }
        }
        if (Math.round(rate) > 60) {
            labels.add("Unlimited");
            values.add("1000");
        }
        page.addView(choice("Frame cap", "The most frames a second, in every game without a cap of its own. Lower saves battery and runs cooler.", labels.toArray(new String[0]), values.indexOf(setting("frame_cap", "")), true, which -> {
            putSetting("frame_cap", values.get(which));
            reach("frame_cap", "frame cap");
        }));
        ownRow(page, "frame_cap", "frame cap");
        page.addView(onOff("Frame interpolation", "Adds in-between frames. Under a cap of 60, fills up to 60.", "interpolation", false));
        page.addView(set("Fast forward speed", "How fast a game goes while fast forwarding.", "fast_forward", new String[] {"2x", "3x", "4x", "Unlimited"}, new String[] {"2", "3", "4", "1000"}, "2", true));
        File game = chosen != null && !downloadPlay(chosen) ? chosen : null;
        page.addView(heading("For each game"));
        if (game != null) {
            page.addView(row(name(game), "Frame skip, dynamic resolution, unlocked frame rate, skipping the bottom screen and the right eye", v -> showGame(game, "advanced")));
        } else {
            page.addView(note("Frame skip, dynamic resolution and the like are kept for each game: Y on the games, then Advanced settings."));
        }
        page.addView(note(LATER));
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
                            showSettings("Filters and overlay");
                        })
                        .setNegativeButton("Cancel", null).show())
                .setNegativeButton("Cancel", null).show();
    }

    private void controls(LinearLayout page) {
        page.addView(choice("Touch controls", "Buttons and a circle pad on the screen. They hide while a gamepad is used.",
                new String[] {"On", "Off"}, "false".equals(setting("touch_controls", "true")) ? 1 : 0, true,
                which -> putSetting("touch_controls", which == 0 ? "true" : "false")));
        String[] solid = {"10%", "20%", "40%", "60%", "80%", "100%"};
        page.addView(slide("Controls opacity", "How solid the on-screen buttons look.", solid, indexOf(solid, setting("touch_solid", "20") + "%"),
                which -> putSetting("touch_solid", solid[which].replace("%", ""))));
        page.addView(help("To move and size them, Edit touch controls is in the menu in game, the Menu button or Back, for the way the phone is held then."));
        page.addView(describe(button(KEYBOARD, v -> showSettings(KEYBOARD)), KEYBOARD, "Which keys press the 3DS's buttons."), across());
        page.addView(heading("Sticks and buttons"));
        page.addView(set("A/B layout", "Default has A on the right. Inverted trades A with B, and X with Y.", "buttons", new String[] {"Default", "Inverted"}, new String[] {"\"Nintendo\"", "\"Xbox\""}, "\"Nintendo\"", true));
        page.addView(set("Left stick", "What the left stick does.", "left_stick", new String[] {"Circle pad", "D-pad", "Touch cursor", "C-stick", "Off"},
                new String[] {"\"CirclePad\"", "\"Dpad\"", "\"Touch\"", "\"CStick\"", "\"Off\""}, "\"CirclePad\"", true));
        page.addView(set("Right stick", "What the right stick does. A shortcut switches it in game.", "right_stick", new String[] {"Touch cursor", "C-stick", "Circle pad", "D-pad", "Off"},
                new String[] {"\"Cursor\"", "\"CStick\"", "\"CirclePad\"", "\"Dpad\"", "\"Off\""}, "\"Cursor\"", true));
        page.addView(set("D-pad", "What the D-pad does. A shortcut switches it in game.", "dpad", new String[] {"D-pad", "Circle pad", "Touch cursor"},
                new String[] {"\"Dpad\"", "\"CirclePad\"", "\"Touch\""}, "\"Dpad\"", true));
        String[] zones = {"0", "5", "8", "11", "15", "20", "25", "30"};
        for (String side : new String[] {"Left", "Right"}) {
            String key = side.toLowerCase(java.util.Locale.ROOT) + "_dead_zone";
            page.addView(slide(side + " stick dead zone", "Leaves out small movements. Raise it if the stick drifts.", percents(zones),
                    Math.max(0, java.util.Arrays.asList(zones).indexOf(setting(key, "11"))), which -> putSetting(key, zones[which])));
            String invert = side.toLowerCase(java.util.Locale.ROOT) + "_invert";
            page.addView(set("Invert " + side.toLowerCase(java.util.Locale.ROOT) + " stick", "Turns its directions round.", invert, new String[] {"Off", "X", "Y", "Both"},
                    new String[] {"\"Off\"", "\"X\"", "\"Y\"", "\"Both\""}, "\"Off\"", true));
        }
        page.addView(set("Touch cursor speed", "How fast a stick moves the touch cursor.", "touch_speed", new String[] {"Slow", "Normal", "Fast"}, new String[] {"\"Slow\"", "\"Normal\"", "\"Fast\""}, "\"Normal\"", true));
        page.addView(set("Touch cursor", "Auto shows it only while it moves, on two displays.", "cursor", new String[] {"Auto", "Shown", "Hidden"}, new String[] {"\"Auto\"", "\"Shown\"", "\"Hidden\""}, "\"Auto\"", true));
        page.addView(note(LATER));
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

    /** the GPU as GL names it, short. */
    private static String gpuName() {
        adreno();
        return gpu.isEmpty() ? "GPU" : gpu.replace("(TM)", "").replaceAll("\\s+", " ").trim();
    }

    /** the version of the device's own driver, as Arm and Qualcomm write it into GL's; empty where it doesn't say. */
    private static String ownDriver() {
        adreno();
        java.util.regex.Matcher arm = java.util.regex.Pattern.compile("v\\d+\\.([rg]\\d+p\\d+)").matcher(glVersion), adreno = java.util.regex.Pattern.compile("V@(\\d+(?:\\.\\d+)?)").matcher(glVersion);
        return arm.find() ? "Arm " + arm.group(1) : adreno.find() ? "Qualcomm " + adreno.group(1) : "";
    }

    private static boolean mali() {
        adreno();
        return gpu.contains("Mali") || gpu.contains("Immortalis");
    }

    /** what the next game draws with, by name. */
    private String driverNow() {
        boolean turnip = turnip();
        String own = ownDriver().isEmpty() ? "The device's own" : "The device's own, " + ownDriver();
        if (!Drivers.vulkan(this, turnip)) {
            return own;
        }
        String chosen = Drivers.chosen(this, turnip);
        return "system".equals(chosen) ? own : Drivers.label(this, chosen);
    }

    private void driver(LinearLayout page) {
        boolean turnip = turnip(), mali = mali(), vulkan = Drivers.vulkan(this, turnip);
        String by = turnip ? "Vulkan with the built in Turnip" : "OpenGL ES with " + (ownDriver().isEmpty() ? "the device's own driver" : "the device's own driver, " + ownDriver());
        page.addView(heading(gpuName()));
        page.addView(told("In use", (vulkan ? "Vulkan" : "OpenGL ES") + ", " + driverNow()));
        page.addView(told("By default", by));
        String why = Drivers.crashedHere(this, turnip) ? "Vulkan crashed last time, using OpenGL ES." : mali ? "OpenGL ES is what's tuned for Mali. Vulkan is experimental here." : "Vulkan may be faster on some devices.";
        page.addView(choice("Graphics API", why, new String[] {"OpenGL ES", "Vulkan"}, vulkan ? 1 : 0, true,
                which -> {
                    try {
                        Drivers.useRenderer(this, which == 1 ? "vulkan" : "gles");
                    } catch (IOException error) {
                        Toast.makeText(this, "That did not work: " + error.getMessage(), Toast.LENGTH_LONG).show();
                    }
                    showSettings("API/driver");
                }));
        if (adreno() || mali) {
            List<String> drivers = Drivers.list(this, adreno());
            String[] labels = new String[drivers.size()];
            for (int i = 0; i < labels.length; i++) {
                labels[i] = Drivers.label(this, drivers.get(i));
            }
            page.addView(heading(mali ? "GPU driver, experimental" : "GPU driver"));
            page.addView(pick("GPU driver", mali ? "Experimental on Mali. Only Vulkan uses it, picking one turns Vulkan on. If a game shows nothing or won't start, come back and pick OpenGL ES." : "The driver Vulkan draws with.",
                    labels, Math.max(0, drivers.indexOf(Drivers.chosen(this, turnip))), which -> {
                        try {
                            Drivers.choose(this, drivers.get(which));
                            if (which > 0) {
                                Drivers.useRenderer(this, "vulkan");
                            }
                        } catch (IOException error) {
                            Toast.makeText(this, "That did not work: " + error.getMessage(), Toast.LENGTH_LONG).show();
                        }
                        showSettings("API/driver");
                    }));
            page.addView(row("Import driver", mali ? "A PanVK .zip for Android, 64-bit, made for this GPU, or its .so" : "A driver .zip or .so", v -> startActivityForResult(openable(), IMPORT_DRIVER)));
            if (drivers.size() > (adreno() ? 2 : 1)) {
                page.addView(row("Delete driver", "Remove a driver you added", v -> deleteDriver()));
            }
        }
        page.addView(note(LATER));
    }

    /** a line that only tells: what, and how it is. */
    private View told(String what, String how) {
        LinearLayout line = new LinearLayout(this);
        line.setPadding(dp(14), dp(5), dp(14), dp(3));
        line.setGravity(Gravity.CENTER_VERTICAL);
        TextView label = Theme.mono(new TextView(this), Theme.LABEL, Theme.QUIET, true);
        label.setText(what);
        line.addView(label, new LinearLayout.LayoutParams(dp(98), ViewGroup.LayoutParams.WRAP_CONTENT));
        TextView value = Theme.name(new TextView(this), Theme.BODY);
        value.setText(how);
        line.addView(value, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        return line;
    }

    /** an added driver gone, picked from a list and asked about first; the built-in one stays. */
    private void deleteDriver() {
        List<String> added = new ArrayList<>(Drivers.list(this, adreno()));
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
                            showSettings("API/driver");
                        })
                        .setNegativeButton("Cancel", null).show())
                .setNegativeButton("Cancel", null).show();
    }

    /** whether the GPU is an Adreno, as GL names it to the game, asked once. */
    private static Boolean adreno;

    /** what GL calls the GPU, and its own version, the driver's in it. */
    private static String gpu = "", glVersion = "";

    private static boolean adreno() {
        if (adreno == null) {
            String renderer = glRenderer();
            gpu = renderer;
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
            String said = GLES20.glGetString(GLES20.GL_VERSION);
            glVersion = said == null ? "" : said;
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

    private void personal(LinearLayout page) {
        boolean own = prefs().contains("accent_hue");
        float[] at = {own ? prefs().getFloat("accent_hue", Accent.HUE) : Accent.HUE, own ? prefs().getFloat("accent_strength", Accent.STRENGTH) : Accent.STRENGTH};
        String[] steps = percents(new String[] {"20", "30", "40", "50", "60", "70", "80", "90", "100"});
        page.addView(choice("Mode", "The menus dark or light. Games stay as they are.", new String[] {"Dark", "Light"}, Accent.light ? 1 : 0, true, which -> {
            if (which == 1 != Accent.light) {
                prefs().edit().putBoolean("light", which == 1).apply();
                reopen = "Personalisation";
                recreate();
            }
        }));
        page.addView(heading("Accent colour"));
        LinearLayout both = new LinearLayout(this);
        boolean beside = controlsWide() >= 370;
        both.setOrientation(beside ? LinearLayout.HORIZONTAL : LinearLayout.VERTICAL);
        both.setGravity(beside ? Gravity.CENTER_VERTICAL : Gravity.CENTER_HORIZONTAL);
        both.setPadding(dp(8), 0, dp(4), 0);
        Wheel[] wheel = new Wheel[1];
        View[] strength = new View[1];
        wheel[0] = new Wheel(this, at[0], at[1], (hue, strong) -> {
            at[0] = hue;
            at[1] = strong;
            accent(at);
            stepTo(strength[0], steps, at[1]);
        });
        strength[0] = slide("Colour strength", "Paler or stronger.", steps, strengthStep(at[1]), which -> {
            at[1] = 0.2f + which / 10f;
            wheel[0].place(at[0], at[1]);
            accent(at);
        });
        describe(wheel[0], "Accent colour", "Drag on the wheel, or turn it with left and right on the D-pad.");
        int size = dp(beside ? Math.min(230, controlsWide() / 2 - 8) : 210);
        both.addView(wheel[0], new LinearLayout.LayoutParams(size, size));
        LinearLayout side = new LinearLayout(this);
        side.setOrientation(LinearLayout.VERTICAL);
        side.addView(strength[0]);
        side.addView(describe(button("Back to blue", v -> {
            at[0] = Accent.HUE;
            at[1] = Accent.STRENGTH;
            accent(null);
            wheel[0].place(at[0], at[1]);
            stepTo(strength[0], steps, at[1]);
        }), "Back to blue", "The colour the app comes in."), across());
        both.addView(side, beside ? new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1) : new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT));
        page.addView(both);
        page.addView(heading("Movement"));
        page.addView(choice("Menu motion", "Pages slide as you go through them. The app's own, whatever Android's animation setting is.", new String[] {"Off", "On"}, Glide.motion ? 1 : 0, true, which -> {
            Glide.motion = which == 1;
            prefs().edit().putBoolean("motion", Glide.motion).apply();
        }));
    }

    private static int strengthStep(float strength) {
        return Math.max(0, Math.min(8, Math.round(strength * 10) - 2));
    }

    /** the strength's slider and its number moved along with the wheel. */
    private static void stepTo(View section, String[] steps, float strength) {
        int step = strengthStep(strength);
        ((Slider) section.findViewWithTag("slider")).show(step);
        ((TextView) section.findViewWithTag("value")).setText(steps[step]);
    }

    /** Settings' page to open once the launcher is made anew, in its other colours. */
    private static String reopen;

    /** the app's own blue, as the launcher now takes it. */
    private static int ownBlue() {
        return Accent.light ? Accent.of(Accent.HUE, Accent.STRENGTH) : Theme.BLUE;
    }

    /** everything in another accent, a place on the wheel, or the app's own blue for none. */
    private void accent(float[] at) {
        int before = Theme.LIT;
        Theme.accent(at == null ? ownBlue() : Accent.of(at[0], at[1]));
        if (at == null) {
            prefs().edit().remove("accent_hue").remove("accent_strength").apply();
        } else {
            prefs().edit().putFloat("accent_hue", at[0]).putFloat("accent_strength", at[1]).apply();
        }
        Theme.recolor(root, before);
        updateDeck();
    }

    private void about(LinearLayout page) {
        TextView name = text("Pocket Native " + version(), 17, Color.WHITE);
        name.setPadding(dp(16), dp(16), dp(16), 0);
        page.addView(name);
        if (updateOut != null) {
            page.addView(help("Pocket Native " + updateOut + " is out."));
            Button update = button("Update", v -> update());
            update.setBackground(Theme.signal(this));
            update.setTextColor(Theme.SIGNAL);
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

    /** a page's name, with Back before it on a page under another: B and an arrow in one outline. */
    private View title(String words, View.OnClickListener back) {
        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        row.setPadding(dp(8), dp(4), dp(14), dp(2));
        if (back != null) {
            LinearLayout button = new LinearLayout(this);
            button.setGravity(Gravity.CENTER);
            button.setBackground(Theme.control(this));
            int room = dp((int) Theme.ROOM);
            button.setPadding(room + dp(10), room, room + dp(12), room);
            button.setFocusable(true);
            button.setClickable(true);
            button.setOnClickListener(back);
            button.setContentDescription("Back");
            button.addView(Theme.glyph(this, "B", false, Theme.TEXT), new LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, dp(20)));
            TextView arrow = Theme.body(new TextView(this), 20, Theme.TEXT);
            arrow.setText("\u2039");
            arrow.setIncludeFontPadding(false);
            arrow.setPadding(dp(8), 0, 0, dp(2));
            button.addView(arrow);
            LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, dp(52));
            params.setMargins(0, 0, dp(10), 0);
            row.addView(button, params);
        } else {
            row.setPadding(dp(14), dp(12), dp(14), dp(4));
        }
        TextView name = Theme.wide(new Crawl(this, 2), Theme.TITLE_SMALL + 2, true);
        name.setText(words);
        name.setTextColor(Theme.TEXT);
        row.addView(name, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        return row;
    }

    /** a line that opens a page or does a thing: its name, what's there under it, and an arrow. */
    private View row(String name, String about, View.OnClickListener open) {
        LinearLayout row = new LinearLayout(this);
        row.setOrientation(LinearLayout.HORIZONTAL);
        row.setGravity(Gravity.CENTER_VERTICAL);
        int room = dp((int) Theme.ROOM);
        row.setPadding(room + dp(14), room + dp(9), room + dp(12), room + dp(9));
        row.setMinimumHeight(dp(60));
        row.setBackground(Theme.row(this));
        row.setFocusable(true);
        row.setClickable(true);
        row.setOnClickListener(open);
        LinearLayout words = new LinearLayout(this);
        words.setOrientation(LinearLayout.VERTICAL);
        TextView title = Theme.name(new Crawl(this, 2), Theme.NAME);
        title.setText(name);
        words.addView(title);
        if (!about.isEmpty()) {
            TextView under = Theme.body(new Crawl(this, 2), Theme.HELP, Theme.QUIET);
            under.setText(about);
            under.setPadding(0, dp(1), 0, 0);
            words.addView(under);
        }
        row.addView(words, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        TextView arrow = Theme.body(new TextView(this), 20, Theme.QUIET);
        arrow.setText("\u203A");
        arrow.setPadding(dp(12), 0, 0, 0);
        row.addView(arrow);
        describe(row, name, about);
        LinearLayout box = new LinearLayout(this);
        box.setOrientation(LinearLayout.VERTICAL);
        box.setPadding(dp(8), 0, dp(8), 0);
        box.addView(row);
        return box;
    }

    /** a button across the page, in from its edges; its outline is 4dp in from these. */
    private LinearLayout.LayoutParams across() {
        LinearLayout.LayoutParams params = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(56));
        params.setMargins(dp(8), dp(10), dp(8), 0);
        return params;
    }

    /**
     * a page's help lines told on the deck instead, while it shows: each
     * becomes the story of the control above it, and goes from the page.
     */
    private void tellOnDeck(LinearLayout page) {
        boolean shown = deckShown();
        for (int i = 1; i < page.getChildCount(); i++) {
            View line = page.getChildAt(i);
            if ("help".equals(line.getTag()) && line instanceof TextView) {
                View above = page.getChildAt(i - 1);
                if (!details.containsKey(above)) {
                    String name = above instanceof TextView ? ((TextView) above).getText().toString() : "";
                    describe(above, name.isEmpty() ? null : cap(name.toLowerCase(java.util.Locale.ROOT)), ((TextView) line).getText().toString());
                }
                line.setVisibility(shown ? View.GONE : View.VISIBLE);
            }
        }
    }

    /** what a button or a page is for, quiet. */
    private TextView help(String words) {
        TextView view = Theme.body(new TextView(this), Theme.HELP, Theme.QUIET);
        view.setTag("help");
        view.setText(words);
        view.setPadding(dp(14), dp(6), dp(14), 0);
        return view;
    }

    private TextView note(String words) {
        TextView view = Theme.body(new TextView(this), Theme.HELP, Theme.QUIET);
        view.setText(words);
        view.setPadding(dp(14), dp(20), dp(14), 0);
        return view;
    }

    /** a group of settings' name: a spec-sheet label. */
    private TextView heading(String words) {
        TextView view = Theme.mono(new TextView(this), Theme.LABEL, Theme.QUIET, true);
        view.setText(words);
        view.setPadding(dp(14), dp(22), dp(14), dp(6));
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
     * a setting: its name, what it does, and its choices in one outline, the
     * one chosen lit. Two short ones, Off and On, sit beside the name where
     * there's room; more go under it, as many to a row as fit.
     */
    private View choice(String title, String help, String[] labels, int chosen, boolean enabled, Pick pick) {
        return choice(title, help, labels, null, chosen, enabled, pick);
    }

    /** the same, with a pictogram over each choice's name. */
    private View choice(String title, String help, String[] labels, String[] pictures, int chosen, boolean enabled, Pick pick) {
        LinearLayout section = new LinearLayout(this);
        section.setOrientation(LinearLayout.VERTICAL);
        section.setPadding(dp(14), dp(14), dp(14), 0);
        int wide = controlsWide();
        boolean rocker = pictures == null && labels.length == 2 && labels[0].length() <= 8 && labels[1].length() <= 8 && wide >= 340;
        LinearLayout head = new LinearLayout(this);
        head.setOrientation(LinearLayout.HORIZONTAL);
        head.setGravity(Gravity.CENTER_VERTICAL);
        LinearLayout words = new LinearLayout(this);
        words.setOrientation(LinearLayout.VERTICAL);
        TextView name = Theme.name(new TextView(this), Theme.NAME);
        name.setText(title);
        words.addView(name);
        // what it does: on the deck while it shows, here while not
        if (!help.isEmpty() && !deckShown()) {
            TextView about = Theme.body(new TextView(this), Theme.HELP, Theme.QUIET);
            about.setText(help);
            about.setPadding(0, dp(2), 0, 0);
            words.addView(about);
        }
        head.addView(words, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.WRAP_CONTENT, 1));
        section.addView(head);
        describe(section, title, help);
        int high = pictures == null ? 42 : 60;
        List<Button> buttons = new ArrayList<>();
        // as many to a row as fit at 96dp each, the rows even
        int fit = rocker ? 2 : Math.max(2, (wide - 28) / 96);
        int rows = (labels.length + fit - 1) / fit;
        int across = (labels.length + rows - 1) / rows;
        LinearLayout row = null;
        for (int i = 0; i < labels.length; i++) {
            if (i % across == 0) {
                row = group();
                if (rocker) {
                    LinearLayout.LayoutParams rockerParams = new LinearLayout.LayoutParams(dp(Math.max(128, 16 + 13 * Math.max(labels[0].length(), labels[1].length()) * 2)), dp(38));
                    rockerParams.setMargins(dp(14), 0, 0, 0);
                    head.addView(row, rockerParams);
                } else {
                    LinearLayout.LayoutParams rowParams = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(high));
                    rowParams.setMargins(0, dp(8), 0, 0);
                    section.addView(row, rowParams);
                }
            }
            final int which = i;
            Button button = segment(labels[i], v -> {
                for (Button other : buttons) {
                    other.setSelected(other == v);
                }
                pick.picked(which);
                if (v.isAttachedToWindow()) {
                    focused = details.get(v);
                    focusedView = v;
                    updateDeck();
                }
            });
            if (pictures != null) {
                button.setCompoundDrawablesWithIntrinsicBounds(null, Theme.pictogram(this, pictures[i], 22, Theme.QUIET), null, null);
                button.setCompoundDrawablePadding(dp(3));
                button.setPadding(dp(4), dp(8), dp(4), dp(4));
            }
            describeChoice(button, title, help, labels[i], i);
            button.setSelected(i == chosen);
            button.setEnabled(enabled);
            buttons.add(button);
            row.addView(button, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, 1));
        }
        section.setAlpha(enabled ? 1f : 0.45f);
        // a last row with fewer cells keeps their width
        if (row != null && row.getChildCount() < across) {
            row.setShowDividers(LinearLayout.SHOW_DIVIDER_MIDDLE);
            LinearLayout.LayoutParams params = (LinearLayout.LayoutParams) row.getLayoutParams();
            params.width = 0;
            LinearLayout holder = new LinearLayout(this);
            section.removeView(row);
            holder.addView(row, new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, row.getChildCount()));
            holder.addView(new View(this), new LinearLayout.LayoutParams(0, ViewGroup.LayoutParams.MATCH_PARENT, across - row.getChildCount()));
            LinearLayout.LayoutParams holderParams = new LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, dp(high));
            holderParams.setMargins(0, dp(8), 0, 0);
            section.addView(holder, holderParams);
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
        // turned: the games page and the choices laid out again for the new shape
        arrange();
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
            showSettings(KEYBOARD.equals(category) ? "Controls" : null);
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
