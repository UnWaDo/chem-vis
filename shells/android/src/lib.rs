#![cfg(target_os = "android")]
//! The Android shell. `MainActivity.java` reports the system bars, the files to open and the
//! folders picked through the `Java_…` functions below, and the app calls back into it to pick
//! files and folders and to open the files of a folder.

use std::ffi::{CStr, c_void};
use std::fs::File;
use std::io;
use std::os::fd::FromRawFd;
use std::ptr;
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::{LazyLock, OnceLock};
use std::time::{Duration, UNIX_EPOCH};

use jni_sys::{JNIEnv, JavaVM, jclass, jint, jobject, jstring, jvalue};
use molviz_ui::{Inbox, Incoming, MolvizApp, Startup};
use molviz_vfs::{Entry, ReadSeek, Vfs};
use winit::platform::android::activity::AndroidApp;

/// Filled from the Java thread, possibly before the UI exists; it keeps the items until then.
static INBOX: LazyLock<Inbox> = LazyLock::new(Inbox::default);
/// Left, top, right, bottom, in pixels.
static INSETS: [AtomicI32; 4] = [const { AtomicI32::new(0) }; 4];
/// The activity, for the callbacks that open files of a folder.
static ACTIVITY: OnceLock<Activity> = OnceLock::new();

#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default().with_max_level(log::LevelFilter::Info),
    );
    let activity = *ACTIVITY.get_or_init(|| Activity {
        vm: app.vm_as_ptr() as usize,
        object: app.activity_as_ptr() as usize,
    });
    let report = |result: Result<i32, String>| {
        if let Err(error) = result {
            INBOX.push(Incoming::Failed(error));
        }
    };
    let startup = Startup {
        save_file: Some(Box::new(move |filename, text| {
            report(activity.call(
                c"saveFile",
                c"(Ljava/lang/String;Ljava/lang/String;)V",
                &[filename, text],
            ));
        })),
        pick_file: Some(Box::new(move || {
            report(activity.call(c"pickFile", c"()V", &[]));
        })),
        pick_extension: Some(Box::new(move |id, _| {
            report(activity.call(c"pickExtension", c"(Ljava/lang/String;)V", &[id]));
        })),
        pick_cube: Some(Box::new(move |generation| {
            report(activity.call(
                c"pickCube",
                c"(Ljava/lang/String;)V",
                &[&generation.to_string()],
            ));
        })),
        pick_folder: Some(Box::new(move || {
            report(activity.call(c"pickFolder", c"()V", &[]));
        })),
        reopen: Some(Box::new(move |uri| {
            report(activity.call(c"reopenFolder", c"(Ljava/lang/String;)V", &[uri]));
        })),
        inbox: INBOX.clone(),
        data_dir: app.internal_data_path(),
        safe_area: Some(Box::new(|| {
            INSETS
                .each_ref()
                .map(|inset| inset.load(Ordering::Relaxed) as f32)
        })),
        touch: true,
        paste_link: Some(Box::new(move || {
            report(activity.call(c"pasteLink", c"()V", &[]));
        })),
        ..Default::default()
    };
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: molviz_ui::wgpu_options(),
        android_app: Some(app),
        ..Default::default()
    };
    let result = eframe::run_native(
        "molviz",
        options,
        Box::new(|context| Ok(Box::new(MolvizApp::new(context, startup)?))),
    );
    if let Err(error) = result {
        log::error!("{error}");
    }
    // winit cannot start a second event loop in this process, which Android would ask for when the
    // activity is opened again; a fresh process can.
    std::process::exit(0);
}

/// The JVM and the activity, as android-activity gives them. They stay valid for the life of the
/// process, which ends with the activity.
#[derive(Clone, Copy)]
struct Activity {
    vm: usize,
    object: usize,
}

impl Activity {
    /// Calls a method of the activity with string arguments that returns nothing (`…V`) or an
    /// int (`…I`); an int result is returned, 0 for none.
    fn call(&self, method: &CStr, signature: &CStr, args: &[&str]) -> Result<i32, String> {
        let vm = self.vm as *mut JavaVM;
        let activity = self.object as jobject;
        let returns_int = signature.to_bytes().ends_with(b"I");
        // SAFETY: the pointers stay valid while the process lives; each function is checked for
        // presence before it is called, and local references are deleted after use.
        unsafe {
            let mut env: *mut c_void = ptr::null_mut();
            let attach = (**vm).AttachCurrentThread.ok_or("no JNI")?;
            if attach(vm, &mut env, ptr::null_mut()) != jni_sys::JNI_OK {
                return Err("could not attach to the JVM".into());
            }
            let env = env as *mut JNIEnv;
            let functions = &**env;
            let new_string = functions.NewString.ok_or("no JNI")?;
            let delete = functions.DeleteLocalRef.ok_or("no JNI")?;
            let strings: Vec<jstring> = args
                .iter()
                .map(|arg| {
                    let units: Vec<u16> = arg.encode_utf16().collect();
                    new_string(env, units.as_ptr(), units.len() as i32)
                })
                .collect();
            let values: Vec<jvalue> = strings.iter().map(|&s| jvalue { l: s }).collect();
            let class = (functions.GetObjectClass.ok_or("no JNI")?)(env, activity);
            let id = (functions.GetMethodID.ok_or("no JNI")?)(
                env,
                class,
                method.as_ptr(),
                signature.as_ptr(),
            );
            let mut result = 0;
            if !id.is_null() {
                if returns_int {
                    result = (functions.CallIntMethodA.ok_or("no JNI")?)(
                        env,
                        activity,
                        id,
                        values.as_ptr(),
                    );
                } else {
                    (functions.CallVoidMethodA.ok_or("no JNI")?)(
                        env,
                        activity,
                        id,
                        values.as_ptr(),
                    );
                }
            }
            for string in strings {
                delete(env, string);
            }
            delete(env, class);
            if (functions.ExceptionCheck.ok_or("no JNI")?)(env) != 0 || id.is_null() {
                (functions.ExceptionClear.ok_or("no JNI")?)(env);
                return Err(format!("the activity has no working {method:?}"));
            }
            Ok(result)
        }
    }
}

/// A folder the user granted access to through the Storage Access Framework. There are no paths,
/// only document ids, which the listing maps paths to.
struct SafTree {
    tree: String,
    entries: Vec<(Entry, String)>,
}

impl SafTree {
    /// From lines of document id, path, size and date in seconds, separated by tabs.
    fn from_listing(tree: String, listing: &str) -> Self {
        let mut entries: Vec<(Entry, String)> = listing
            .lines()
            .filter_map(|line| {
                let mut fields = line.split('\t');
                let (id, path) = (fields.next()?, fields.next()?);
                let size = fields.next()?.parse().ok()?;
                let modified = fields
                    .next()
                    .and_then(|s| s.parse::<u64>().ok())
                    .filter(|&s| s > 0)
                    .map(|s| UNIX_EPOCH + Duration::from_secs(s));
                Some((
                    Entry {
                        path: path.to_owned(),
                        size,
                        modified,
                    },
                    id.to_owned(),
                ))
            })
            .collect();
        entries.sort_by(|a, b| a.0.path.cmp(&b.0.path));
        Self { tree, entries }
    }
}

impl Vfs for SafTree {
    fn list(&self) -> io::Result<Vec<Entry>> {
        Ok(self.entries.iter().map(|(e, _)| e.clone()).collect())
    }

    fn open(&self, path: &str) -> io::Result<Box<dyn ReadSeek>> {
        let (_, id) = self
            .entries
            .iter()
            .find(|(e, _)| e.path == path)
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, path.to_owned()))?;
        let activity = ACTIVITY
            .get()
            .ok_or_else(|| io::Error::other("no activity"))?;
        let fd = activity
            .call(
                c"openDocument",
                c"(Ljava/lang/String;Ljava/lang/String;)I",
                &[&self.tree, id],
            )
            .map_err(io::Error::other)?;
        if fd < 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("{path} could not be opened"),
            ));
        }
        // SAFETY: the activity detached the descriptor from its ParcelFileDescriptor, so it is
        // ours to own and close.
        Ok(Box::new(unsafe { File::from_raw_fd(fd) }))
    }
}

/// # Safety
/// `env` and `string` must be valid, as they are in a native method.
unsafe fn rust_string(env: *mut JNIEnv, string: jstring) -> String {
    // SAFETY: as the caller promises; UTF-16 is read so that any file name survives.
    unsafe {
        let functions = &**env;
        let (Some(length), Some(region)) = (functions.GetStringLength, functions.GetStringRegion)
        else {
            return String::new();
        };
        let length = length(env, string);
        let mut units = vec![0_u16; length.max(0) as usize];
        region(env, string, 0, length, units.as_mut_ptr());
        String::from_utf16_lossy(&units)
    }
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_molviz_app_MainActivity_onInsets(
    _env: *mut JNIEnv,
    _class: jclass,
    left: jint,
    top: jint,
    right: jint,
    bottom: jint,
) {
    for (inset, value) in INSETS.iter().zip([left, top, right, bottom]) {
        inset.store(value, Ordering::Relaxed);
    }
    // So that the UI lays out again with the new insets.
    INBOX.wake();
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_molviz_app_MainActivity_onFileReady(
    env: *mut JNIEnv,
    _class: jclass,
    path: jstring,
) {
    // SAFETY: called by the JVM with a valid env and string.
    let path = unsafe { rust_string(env, path) };
    INBOX.push(Incoming::Open(path.into()));
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_molviz_app_MainActivity_onExtensionReady(
    env: *mut JNIEnv,
    _class: jclass,
    id: jstring,
    path: jstring,
    error: jstring,
) {
    // SAFETY: all three arguments are non-null, local JNI strings.
    let (id, path, error) = unsafe {
        (
            rust_string(env, id),
            rust_string(env, path),
            rust_string(env, error),
        )
    };
    let item = if !error.is_empty() {
        Incoming::Extension {
            id,
            data: Err(error),
        }
    } else {
        match File::open(path) {
            Ok(file) => Incoming::extension(&id, file),
            Err(e) => Incoming::Extension {
                id,
                data: Err(e.to_string()),
            },
        }
    };
    INBOX.push(item);
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_molviz_app_MainActivity_onCubeReady(
    env: *mut JNIEnv,
    _class: jclass,
    path: jstring,
    name: jstring,
    generation: jint,
) {
    // Both strings belong to the current JNI callback. Retain the opened descriptor.
    let (path, name) = unsafe { (rust_string(env, path), rust_string(env, name)) };
    INBOX.push(match File::open(path) {
        Ok(file) => Incoming::Cube {
            generation: generation as u32,
            name,
            file: Box::new(file),
        },
        Err(e) => Incoming::Failed(format!("{name}: {e}")),
    });
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_molviz_app_MainActivity_onClipboard(
    env: *mut JNIEnv,
    _class: jclass,
    text: jstring,
) {
    // SAFETY: called by the JVM with a valid env and non-null string.
    let text = unsafe { rust_string(env, text) };
    INBOX.push(Incoming::PasteLink(text));
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_molviz_app_MainActivity_onFileFailed(
    env: *mut JNIEnv,
    _class: jclass,
    message: jstring,
) {
    // SAFETY: called by the JVM with a valid env and string.
    let message = unsafe { rust_string(env, message) };
    INBOX.push(Incoming::Failed(message));
}

#[unsafe(no_mangle)]
extern "system" fn Java_dev_molviz_app_MainActivity_onFolderListed(
    env: *mut JNIEnv,
    _class: jclass,
    tree: jstring,
    name: jstring,
    listing: jstring,
) {
    // SAFETY: called by the JVM with a valid env and strings.
    let (tree, name, listing) = unsafe {
        (
            rust_string(env, tree),
            rust_string(env, name),
            rust_string(env, listing),
        )
    };
    INBOX.push(Incoming::Project {
        name,
        key: tree.clone(),
        vfs: Box::new(SafTree::from_listing(tree, &listing)),
    });
}
