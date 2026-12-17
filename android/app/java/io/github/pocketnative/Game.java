package io.github.pocketnative;

import android.app.NativeActivity;
import android.content.ActivityNotFoundException;
import android.content.Intent;
import android.content.pm.ActivityInfo;
import android.hardware.display.DisplayManager;
import android.net.Uri;
import android.net.wifi.WifiManager;
import android.os.Bundle;
import android.view.Display;
import android.view.WindowInsets;
import android.view.WindowInsetsController;
import android.view.WindowManager;
import java.io.File;
import java.io.FileOutputStream;
import java.io.IOException;
import java.nio.charset.StandardCharsets;
import java.util.concurrent.CountDownLatch;
import java.util.concurrent.TimeUnit;

/**
 * A game, in a process of its own: the NativeActivity libpocketnative.so runs,
 * full screen and in the orientation the launcher asks for. The game's folder
 * comes in the "game" extra and its storage's folder in "root", which
 * android_main reads.
 */
public final class Game extends NativeActivity {
    private static final int PICK_DRIVER = 1;
    /** how a driver from the picker went, as driverPicked tells the game */
    private static final int NOTHING = 0, INSTALLING = 1, INSTALLED = 2, NOT_DRIVER = 3, FAILED = 4;
    private WifiManager.MulticastLock broadcasts;

    /** how a driver from the picker went, to the game's menu, with its folder's name once in. */
    private static native void driverPicked(int outcome, String name);

    @Override
    protected void onCreate(Bundle state) {
        String orientation = getIntent().getStringExtra("orientation");
        // with a second screen built in, the sensor is in the other half
        boolean hinged = getSystemService(DisplayManager.class).getDisplays(DisplayManager.DISPLAY_CATEGORY_PRESENTATION).length > 0;
        if ("portrait".equals(orientation)) {
            setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT);
        } else if (hinged) {
            setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE);
        } else if ("landscape".equals(orientation)) {
            setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE);
        } else {
            // turning with the phone, the screens laid out again each time
            setRequestedOrientation(ActivityInfo.SCREEN_ORIENTATION_FULL_SENSOR);
        }
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON);
        // which game this process plays, for the launcher to bring it back
        // rather than start another over it
        try (FileOutputStream out = new FileOutputStream(new File(getFilesDir(), "playing"))) {
            out.write(String.valueOf(getIntent().getStringExtra("game")).getBytes(StandardCharsets.UTF_8));
        } catch (IOException ignored) {
        }
        super.onCreate(state);
        hideBars();
    }

    @Override
    protected void onStop() {
        SecondScreen.hide(this);
        super.onStop();
    }

    @Override
    protected void onStart() {
        super.onStart();
        SecondScreen.back(this);
    }

    @Override
    public void onWindowFocusChanged(boolean focused) {
        super.onWindowFocusChanged(focused);
        if (focused) {
            hideBars();
        }
    }

    private void hideBars() {
        WindowInsetsController bars = getWindow().getInsetsController();
        if (bars != null) {
            bars.hide(WindowInsets.Type.systemBars());
            bars.setSystemBarsBehavior(WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE);
        }
    }

    /**
     * the display's mode at its size refreshing at least so many times a
     * second, the fastest where none does, from the game's thread; 0 for the
     * one the system picks. A rate the window only asks for, some displays
     * keep at 60.
     */
    public void refreshAt(float rate) {
        runOnUiThread(() -> {
            Display display = getDisplay();
            if (display == null) {
                return;
            }
            Display.Mode current = display.getMode();
            Display.Mode chosen = null;
            for (Display.Mode mode : rate > 0 ? display.getSupportedModes() : new Display.Mode[0]) {
                if (mode.getPhysicalWidth() != current.getPhysicalWidth() || mode.getPhysicalHeight() != current.getPhysicalHeight()) {
                    continue;
                }
                boolean enough = mode.getRefreshRate() >= rate - 1;
                if (chosen == null
                        || enough && (chosen.getRefreshRate() < rate - 1 || mode.getRefreshRate() < chosen.getRefreshRate())
                        || !enough && chosen.getRefreshRate() < rate - 1 && mode.getRefreshRate() > chosen.getRefreshRate()) {
                    chosen = mode;
                }
            }
            WindowManager.LayoutParams attributes = getWindow().getAttributes();
            int id = chosen == null ? 0 : chosen.getModeId();
            if (attributes.preferredDisplayModeId != id) {
                attributes.preferredDisplayModeId = id;
                getWindow().setAttributes(attributes);
            }
        });
    }

    /**
     * the system's file picker for a Vulkan driver, from the game's thread,
     * which goes on at once: how it went comes back through driverPicked.
     */
    public void pickDriver() {
        runOnUiThread(() -> {
            Intent pick = new Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*");
            try {
                startActivityForResult(pick, PICK_DRIVER);
            } catch (ActivityNotFoundException error) {
                driverPicked(FAILED, null);
            }
        });
    }

    /** the driver picked, put in off the UI thread, being tens of megabytes. */
    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request != PICK_DRIVER) {
            return;
        }
        final Uri picked = result == RESULT_OK && data != null ? data.getData() : null;
        if (picked == null) {
            driverPicked(NOTHING, null);
            return;
        }
        driverPicked(INSTALLING, null);
        new Thread(() -> {
            try {
                driverPicked(INSTALLED, Drivers.install(this, picked));
            } catch (Drivers.NotDriver error) {
                driverPicked(NOT_DRIVER, null);
            } catch (IOException | RuntimeException error) {
                driverPicked(FAILED, null);
            }
        }, "driver").start();
    }

    /**
     * ends the game, from the game's thread, its exit code 3 asking for it
     * again: waits until the activity is finishing, so that the process may
     * end right after.
     */
    public void finishWith(final int code) {
        final CountDownLatch done = new CountDownLatch(1);
        runOnUiThread(new Runnable() {
            @Override
            public void run() {
                // Reset: the launcher starts the game again once this
                // process has ended
                if (code == 3) {
                    startActivity(new Intent("io.github.pocketnative.PLAY").setClass(Game.this, Launcher.class)
                            .putExtra("game", getIntent().getStringExtra("game")).putExtra("root", getIntent().getStringExtra("root")).putExtra("again", true));
                }
                // Download Play: the child it joined for, named in its folder's next
                File folder = new File(getIntent().getStringExtra("game")), next = new File(folder, "next");
                if (code == 4 && next.isFile()) {
                    try {
                        String child = new String(java.nio.file.Files.readAllBytes(next.toPath()), java.nio.charset.StandardCharsets.UTF_8).trim();
                        next.delete();
                        startActivity(new Intent("io.github.pocketnative.PLAY").setClass(Game.this, Launcher.class)
                                .putExtra("game", new File(folder, child).getPath()).putExtra("root", getIntent().getStringExtra("root")).putExtra("again", true));
                    } catch (java.io.IOException ignored) {
                        // no child to start, back to the list
                    }
                }
                finish();
                done.countDown();
            }
        });
        try {
            done.await(1, TimeUnit.SECONDS);
        } catch (InterruptedException ignored) {
        }
    }

    /**
     * local wireless on or off, from the game's thread: the broadcasts other
     * devices find this one by, which Wi-Fi drops while no lock is held.
     */
    public synchronized void wireless(boolean on) {
        if (broadcasts == null) {
            WifiManager wifi = (WifiManager) getApplicationContext().getSystemService(WIFI_SERVICE);
            if (wifi == null) {
                return;
            }
            broadcasts = wifi.createMulticastLock("pocket-native local wireless");
            broadcasts.setReferenceCounted(false);
        }
        if (on) {
            broadcasts.acquire();
        } else if (broadcasts.isHeld()) {
            broadcasts.release();
        }
    }
}
