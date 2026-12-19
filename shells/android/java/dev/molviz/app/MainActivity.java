package dev.molviz.app;

import android.app.NativeActivity;
import android.content.Intent;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.database.Cursor;
import android.net.Uri;
import android.os.Build;
import android.os.Bundle;
import android.os.ParcelFileDescriptor;
import android.provider.DocumentsContract;
import android.provider.OpenableColumns;
import android.view.View;
import android.view.WindowInsets;

import java.io.File;
import java.io.FileOutputStream;
import java.io.InputStream;
import java.io.OutputStream;
import java.util.ArrayDeque;

/**
 * The Rust app with what NativeActivity cannot do from native code: files from other apps, the
 * system pickers of files and folders, and the sizes of the system bars the window is drawn under.
 */
public class MainActivity extends NativeActivity {
    static {
        // Loaded here as well, so that the native methods below are found.
        System.loadLibrary("molviz_android");
    }

    private static final int PICK_FILE = 1;
    private static final int PICK_FOLDER = 2;
    private static final int PICK_CUBE = 3;
    private static final int SAVE_EXPORT = 4;
    private static final int PICK_EXTENSION = 5;
    private String extensionId;
    private String pendingExport;
    private int cubeGeneration;
    /** A larger tree is listed in part, so that the app stays usable. */
    private static final int MAX_FILES = 20000;
    private static final int MAX_DEPTH = 12;

    private static native void onInsets(int left, int top, int right, int bottom);

    private static native void onFileReady(String path);
    private static native void onExtensionReady(String id, String path, String error);
    private static native void onCubeReady(String path, String name, int generation);

    private static native void onClipboard(String text);

    /** Read only after the user presses Paste link, on the foreground UI thread. */
    public void pasteLink() {
        runOnUiThread(() -> {
            try {
                ClipboardManager clipboard = (ClipboardManager) getSystemService(CLIPBOARD_SERVICE);
                ClipData clip = clipboard == null ? null : clipboard.getPrimaryClip();
                if (clip != null && clip.getItemCount() > 0) {
                    CharSequence text = clip.getItemAt(0).getText();
                    if (text != null) onClipboard(text.toString());
                }
            } catch (Exception e) {
                onFileFailed("Could not read the clipboard: " + e.getMessage());
            }
        });
    }

    private static native void onFileFailed(String message);

    /** A folder as lines of document id, path, size and date, separated by tabs. */
    private static native void onFolderListed(String treeUri, String name, String listing);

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
    public void pickFile() { pickDocument(PICK_FILE); }

    public void saveFile(String filename, String text) {
        runOnUiThread(() -> {
            if (pendingExport != null) return;
            pendingExport = text;
            Intent intent = new Intent(Intent.ACTION_CREATE_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            String type = "application/octet-stream";
            if (filename.endsWith(".xyz")) type = "chemical/x-xyz";
            if (filename.endsWith(".sdf")) type = "chemical/x-mdl-sdfile";
            if (filename.endsWith(".mol")) type = "chemical/x-mdl-molfile";
            if (filename.endsWith(".mol2")) type = "chemical/x-mol2";
            if (filename.endsWith(".pdb")) type = "chemical/x-pdb";
            intent.setType(type);
            intent.putExtra(Intent.EXTRA_TITLE, filename);
            try {
                startActivityForResult(intent, SAVE_EXPORT);
            } catch (Exception e) {
                pendingExport = null;
                onFileFailed("Cannot save file: " + e.getMessage());
            }
        });
    }

    public void pickExtension(String id) {
        extensionId = id;
        pickDocument(PICK_EXTENSION);
    }

    private void readExtension(Uri uri, String id) {
        new Thread(() -> {
            File target = null;
            int limit = (id.isEmpty() ? 2 : 8) << 20;
            try {
                target = File.createTempFile("module-", ".bin", getCacheDir());
                try (InputStream in = getContentResolver().openInputStream(uri);
                     OutputStream out = new FileOutputStream(target)) {
                    if (in == null) throw new java.io.IOException("No input stream");
                    byte[] buffer = new byte[1 << 16];
                    int total = 0;
                    for (int read; (read = in.read(buffer)) > 0; ) {
                        total += read;
                        if (total > limit) throw new java.io.IOException("File exceeds " + (limit >> 20) + " MiB");
                        out.write(buffer, 0, read);
                    }
                }
                onExtensionReady(id, target.getPath(), "");
            } catch (Exception e) {
                onExtensionReady(id, "", e.toString());
            } finally {
                if (target != null) target.delete();
            }
        }).start();
    }

    public void pickCube(String generation) {
        cubeGeneration = Integer.parseUnsignedInt(generation);
        pickDocument(PICK_CUBE);
    }

    private void pickDocument(int request) {
        runOnUiThread(() -> {
            Intent intent = new Intent(Intent.ACTION_OPEN_DOCUMENT);
            intent.addCategory(Intent.CATEGORY_OPENABLE);
            intent.setType("*/*");
            try {
                startActivityForResult(intent, request);
            } catch (Exception e) {
                onFileFailed("No file picker: " + e.getMessage());
            }
        });
    }

    /** Called from Rust for opening a folder as a project. */
    public void pickFolder() {
        runOnUiThread(() -> {
            try {
                startActivityForResult(new Intent(Intent.ACTION_OPEN_DOCUMENT_TREE), PICK_FOLDER);
            } catch (Exception e) {
                onFileFailed("No folder picker: " + e.getMessage());
            }
        });
    }

    /** Called from Rust for a recent folder, which keeps the permission given when picked. */
    public void reopenFolder(String treeUri) {
        listFolder(Uri.parse(treeUri));
    }

    /** Called from Rust: a file of a listed folder, as a descriptor the caller then owns. */
    public int openDocument(String treeUri, String documentId) {
        Uri uri = DocumentsContract.buildDocumentUriUsingTree(Uri.parse(treeUri), documentId);
        try {
            ParcelFileDescriptor descriptor = getContentResolver().openFileDescriptor(uri, "r");
            return descriptor == null ? -1 : descriptor.detachFd();
        } catch (Exception e) {
            return -1;
        }
    }

    @Override
    protected void onActivityResult(int request, int result, Intent data) {
        super.onActivityResult(request, result, data);
        if (request == SAVE_EXPORT) {
            String text = pendingExport;
            pendingExport = null;
            if (result == RESULT_OK && data != null && data.getData() != null) {
                if (text == null) {
                    onFileFailed("Export interrupted. Save the structure again.");
                    return;
                }
                Uri uri = data.getData();
                new Thread(() -> {
                    try (OutputStream out = getContentResolver().openOutputStream(uri, "wt")) {
                        if (out == null) throw new java.io.IOException("Cannot open document");
                        out.write(text.getBytes(java.nio.charset.StandardCharsets.UTF_8));
                    } catch (Exception e) {
                        onFileFailed("Cannot save file: " + e.getMessage());
                    }
                }).start();
            }
            return;
        }
        if (result != RESULT_OK || data == null || data.getData() == null) {
            return;
        }
        if (request == PICK_FILE) {
            copyAndOpen(data.getData());
        } else if (request == PICK_EXTENSION && extensionId != null) {
            readExtension(data.getData(), extensionId);
            extensionId = null;
        } else if (request == PICK_CUBE) {
            copyDocument(data.getData(), true, cubeGeneration);
        } else if (request == PICK_FOLDER) {
            Uri tree = data.getData();
            try {
                getContentResolver().takePersistableUriPermission(
                        tree, Intent.FLAG_GRANT_READ_URI_PERMISSION);
            } catch (Exception e) {
                // Without it the folder works until the app closes.
            }
            listFolder(tree);
        }
    }

    /** Lists a tree breadth first on a thread of its own, since a provider may be slow. */
    private void listFolder(Uri tree) {
        new Thread(() -> {
            try {
                String root = DocumentsContract.getTreeDocumentId(tree);
                StringBuilder listing = new StringBuilder();
                ArrayDeque<String[]> folders = new ArrayDeque<>();
                folders.add(new String[] {root, "", "0"});
                int files = 0;
                String[] columns = {
                    DocumentsContract.Document.COLUMN_DOCUMENT_ID,
                    DocumentsContract.Document.COLUMN_DISPLAY_NAME,
                    DocumentsContract.Document.COLUMN_MIME_TYPE,
                    DocumentsContract.Document.COLUMN_SIZE,
                    DocumentsContract.Document.COLUMN_LAST_MODIFIED,
                };
                while (!folders.isEmpty() && files < MAX_FILES) {
                    String[] folder = folders.poll();
                    int depth = Integer.parseInt(folder[2]);
                    Uri children = DocumentsContract.buildChildDocumentsUriUsingTree(tree, folder[0]);
                    try (Cursor cursor = getContentResolver().query(children, columns, null, null, null)) {
                        while (cursor != null && cursor.moveToNext() && files < MAX_FILES) {
                            String id = cursor.getString(0);
                            String name = cursor.getString(1);
                            if (id == null || name == null || name.contains("\t") || name.contains("\n")) {
                                continue;
                            }
                            String path = folder[1].isEmpty() ? name : folder[1] + "/" + name;
                            if (DocumentsContract.Document.MIME_TYPE_DIR.equals(cursor.getString(2))) {
                                if (depth < MAX_DEPTH && !name.startsWith(".")) {
                                    folders.add(new String[] {id, path, Integer.toString(depth + 1)});
                                }
                                continue;
                            }
                            listing.append(id).append('\t').append(path).append('\t')
                                    .append(cursor.getLong(3)).append('\t')
                                    .append(cursor.getLong(4) / 1000).append('\n');
                            files++;
                        }
                    }
                }
                onFolderListed(tree.toString(), displayName(DocumentsContract.buildDocumentUriUsingTree(tree, root)), listing.toString());
            } catch (Exception e) {
                onFileFailed("The folder could not be read: " + e.getMessage());
            }
        }).start();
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
    private void copyAndOpen(Uri uri) { copyDocument(uri, false, 0); }

    private void copyDocument(Uri uri, boolean cube, int generation) {
        String name = displayName(uri);
        new Thread(() -> {
            File folder = new File(getCacheDir(), cube ? "overlays" : "opened");
            try {
                folder.mkdirs();
                File[] old = folder.listFiles();
                if (!cube && old != null) {
                    for (File file : old) {
                        file.delete();
                    }
                }
                File target = cube ? File.createTempFile("grid-", ".cub", folder) : new File(folder, name);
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
                if (cube) {
                    try { onCubeReady(target.getPath(), name, generation); }
                    finally { target.delete(); }
                } else {
                    onFileReady(target.getPath());
                }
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
