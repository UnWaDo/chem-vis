package dev.molviz.app;

import android.app.NativeActivity;
import android.content.Intent;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.provider.OpenableColumns;
import android.view.View;
import android.view.WindowInsets;

import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;

/**
 * The Rust app with what NativeActivity cannot do from native code: files from other apps and the
 * system picker, and the sizes of the system bars the window is drawn under.
 */
public class MainActivity extends NativeActivity {
    static {
        // Loaded here as well, so that the native methods below are found.
        System.loadLibrary("molviz_android");
    }

    private static final int PICK_FILE = 1;

    private static native void onInsets(int left, int top, int right, int bottom);

    private static native void onFileReady(String path);

    private static native void onFileFailed(String message);

    @Override
    protected void onCreate(Bundle state) {
        super.onCreate(state);
        View decor = getWindow().getDecorView();
        // Draw under the system bars on every version, as Android 15 does anyway, and keep the
        // controls out of them using the insets.
        if (Build.VERSION.SDK_INT >= 30) {
            getWindow().setDecorFitsSystemWindows(false);
        } else {
            decor.setSystemUiVisibility(View.SYSTEM_UI_FLAG_LAYOUT_STABLE
                    | View.SYSTEM_UI_FLAG_LAYOUT_FULLSCREEN
                    | View.SYSTEM_UI_FLAG_LAYOUT_HIDE_NAVIGATION);
        }
        decor.setOnApplyWindowInsetsListener((view, insets) -> {
            reportInsets(insets);
            return view.onApplyWindowInsets(insets);
        });
        if (state == null) {
            open(getIntent());
        }
    }

    @Override
    protected void onNewIntent(Intent intent) {
        super.onNewIntent(intent);
        setIntent(intent);
        open(intent);
    }

    /** Called from Rust for the Open button. */
    public void pickFile() {
        runOnUiThread(() -> {
            Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            intent.setType("*/*");
            try {
                startActivityForResult(intent, PICK_FILE);
            } catch (Exception e) {
                onFileFailed("No file picker: " + e.getMessage());
            }
        });
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request == PICK_FILE && result == RESULT_OK && data != null && data.getData() != null) {
            copyAndOpen(data.getData());
        }
    }

    @SuppressWarnings("deprecation")
    private void reportInsets(WindowInsets insets) {
        if (Build.VERSION.SDK_INT >= 30) {
            android.graphics.Insets bars = insets.getInsets(
                    WindowInsets.Type.systemBars() | WindowInsets.Type.displayCutout());
            onInsets(bars.left, bars.top, bars.right, bars.bottom);
        } else {
            onInsets(insets.getSystemWindowInsetLeft(), insets.getSystemWindowInsetTop(),
                    insets.getSystemWindowInsetRight(), insets.getSystemWindowInsetBottom());
        }
    }

    @SuppressWarnings("deprecation")
    private void open(Intent intent) {
        if (intent == null) {
            return;
        }
        Uri uri = null;
        if (Intent.ACTION_VIEW.equals(intent.getAction())) {
            uri = intent.getData();
        } else if (Intent.ACTION_SEND.equals(intent.getAction())) {
            uri = intent.getParcelableExtra(Intent.EXTRA_STREAM);
        }
        if (uri != null) {
            copyAndOpen(uri);
        }
    }

    /**
     * Copies the file to the cache first: a URI from another app may stop working once that app is
     * done with it, and the parsers want to seek.
     */
    private void copyAndOpen(Uri uri) {
        String name = displayName(uri);
        new Thread(() -> {
            File folder = new File(getCacheDir(), "opened");
            try {
                folder.mkdirs();
                File[] old = folder.listFiles();
                if (old != null) {
                    for (File file : old) {
                        file.delete();
                    }
                }
                File target = new File(folder, name);
                try (InputStream in = getContentResolver().openInputStream(uri);
                     OutputStream out = new FileOutputStream(target)) {
                    if (in == null) {
                        throw new java.io.IOException("the file could not be opened");
                    }
                    byte[] buffer = new byte[1 << 16];
                    for (int read; (read = in.read(buffer)) > 0; ) {
                        out.write(buffer, 0, read);
                    }
                }
                onFileReady(target.getPath());
            } catch (Exception e) {
                onFileFailed(name + ": " + e.getMessage());
            }
        }).start();
    }

    private String displayName(Uri uri) {
        String name = null;
        try (Cursor cursor = getContentResolver().query(
                uri, new String[] {OpenableColumns.DISPLAY_NAME}, null, null, null)) {
            if (cursor != null && cursor.moveToFirst()) {
                name = cursor.getString(0);
            }
        } catch (Exception e) {
            // Fall back to the URI below.
        }
        if (name == null) {
            name = uri.getLastPathSegment();
        }
        if (name == null || name.isEmpty() || name.equals(".") || name.equals("..")) {
            name = "file";
        }
        // Only a name, never a path.
        return name.replace('/', '_').replace('\\', '_');
    }
}
