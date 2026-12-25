package org.nestbox.guest.net;

import android.content.Context;
import android.media.MediaScannerConnection;
import android.os.Environment;
import android.os.FileObserver;
import android.os.Handler;
import android.os.HandlerThread;
import android.os.UserManager;
import android.util.Log;

import java.io.File;
import java.util.ArrayList;
import java.util.HashMap;
import java.util.LinkedHashSet;
import java.util.Map;

/**
 * Tells the media library about files that apps write to shared storage by
 * path (Android 11 and later; docs/specs/network.md section 6).
 *
 * On a phone those versions serve /storage/emulated through FUSE, by
 * MediaProvider itself, so it sees every file an app creates, and apps no
 * longer announce theirs. In Nestbox apps reach the files directly. This
 * watches the directories instead and has what changed scanned.
 */
final class MediaWatch {
    private static final int EVENTS = FileObserver.CREATE | FileObserver.CLOSE_WRITE
            | FileObserver.MOVED_TO | FileObserver.MOVED_FROM | FileObserver.DELETE;
    /** Each directory is an inotify watch, of which the phone allows an app only so many. */
    private static final int MAX_DIRS = 2000;
    private static final int MAX_DEPTH = 12;
    private static final long WAIT_MS = 3000;
    /** Changes are collected for this long: a file may be written in several goes. */
    private static final long COLLECT_MS = 1000;

    /** Kept for good: an observer that is garbage collected stops watching. */
    private static MediaWatch instance;

    private final Context context;
    private final File top = new File("/storage/emulated/0");
    private final Map<String, FileObserver> watched = new HashMap<String, FileObserver>();
    private final LinkedHashSet<String> changed = new LinkedHashSet<String>();
    private Handler handler;
    private boolean full;

    private MediaWatch(Context context) {
        this.context = context;
    }

    static void start(Context context) {
        HandlerThread thread = new HandlerThread("NestboxMedia", android.os.Process.THREAD_PRIORITY_BACKGROUND);
        thread.start();
        final MediaWatch w = new MediaWatch(context);
        instance = w;
        w.handler = new Handler(thread.getLooper());
        w.handler.post(new Runnable() {
            @Override
            public void run() {
                w.begin();
            }
        });
    }

    /** Once the storage is there; MediaProvider scans what it holds by then itself. */
    private void begin() {
        UserManager um = (UserManager) context.getSystemService(Context.USER_SERVICE);
        if (!um.isUserUnlocked() || !Environment.MEDIA_MOUNTED.equals(Environment.getExternalStorageState())) {
            handler.postDelayed(new Runnable() {
                @Override
                public void run() {
                    begin();
                }
            }, WAIT_MS);
            return;
        }
        watch(top, 0, false);
        Log.i(NetApp.TAG, "watching shared storage, " + watched.size() + " directories");
    }

    /** Not for the media library: hidden files, and the apps' own directories. */
    private boolean skipped(File f) {
        if (f.getName().startsWith(".")) return true;
        String p = f.getPath();
        return p.equals(top + "/Android/data") || p.equals(top + "/Android/obb");
    }

    /** Watches [dir] and what is below it; with [report], its files are new. */
    private void watch(final File dir, final int depth, boolean report) {
        if (depth > MAX_DEPTH || watched.containsKey(dir.getPath())) return;
        if (watched.size() >= MAX_DIRS) {
            if (!full) Log.w(NetApp.TAG, "too many directories to watch; leaving out " + dir);
            full = true;
            return;
        }
        FileObserver o = new FileObserver(dir.getPath(), EVENTS) {
            @Override
            public void onEvent(final int event, final String name) {
                if (name == null) return;
                handler.post(new Runnable() {
                    @Override
                    public void run() {
                        event(new File(dir, name), depth + 1, event);
                    }
                });
            }
        };
        watched.put(dir.getPath(), o);
        // First the watch, then the list: nothing falls in between.
        o.startWatching();
        File[] files = dir.listFiles();
        if (files == null) return;
        for (File f : files) {
            if (skipped(f)) continue;
            if (f.isDirectory()) {
                watch(f, depth + 1, report);
            } else if (report) {
                changed(f);
            }
        }
    }

    private void event(File f, int depth, int event) {
        if (skipped(f)) return;
        if ((event & (FileObserver.MOVED_FROM | FileObserver.DELETE)) != 0) {
            forget(f.getPath());
            changed(f);
        } else if (f.isDirectory()) {
            watch(f, depth, true);
        } else if ((event & (FileObserver.CLOSE_WRITE | FileObserver.MOVED_TO)) != 0) {
            changed(f);
        }
    }

    /** A directory that is gone, and what was below it. */
    private void forget(String path) {
        if (!watched.containsKey(path)) return;
        for (String p : new ArrayList<String>(watched.keySet())) {
            if (p.equals(path) || p.startsWith(path + "/")) watched.remove(p).stopWatching();
        }
        full = false;
    }

    private void changed(File f) {
        if (changed.isEmpty()) {
            handler.postDelayed(new Runnable() {
                @Override
                public void run() {
                    scan();
                }
            }, COLLECT_MS);
        }
        changed.add(f.getPath());
    }

    /** A path that no longer exists leaves the library. */
    private void scan() {
        String[] paths = changed.toArray(new String[0]);
        changed.clear();
        try {
            MediaScannerConnection.scanFile(context, paths, null, null);
        } catch (RuntimeException e) {
            Log.w(NetApp.TAG, "cannot have files scanned", e);
        }
    }
}
