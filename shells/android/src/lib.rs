#![cfg(target_os = "android")]
//! The Android shell. `MainActivity.java` reports the system bars and the files to open through
//! the `Java_…` functions below, and the Open button calls back into it.

use std::ffi::c_void;
use std::ptr;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicI32, Ordering};

use jni_sys::{JNIEnv, JavaVM, jclass, jint, jstring};
use molviz_ui::{Inbox, Incoming, MolvizApp, Startup};
use winit::platform::android::activity::AndroidApp;

/// Filled from the Java thread, possibly before the UI exists; it keeps the items until then.
static INBOX: LazyLock<Inbox> = LazyLock::new(Inbox::default);
/// Left, top, right, bottom, in pixels.
static INSETS: [AtomicI32; 4] = [const { AtomicI32::new(0) }; 4];

#[unsafe(no_mangle)]
fn android_main(app: AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default().with_max_level(log::LevelFilter::Info),
    );
    let picker = app.clone();
    let startup = Startup {
        pick_file: Some(Box::new(move || {
            if let Err(error) = call_activity(&picker, c"pickFile") {
                INBOX.push(Incoming::Failed(error));
            }
        })),
        inbox: INBOX.clone(),
        safe_area: Some(Box::new(|| {
            INSETS
                .each_ref()
                .map(|inset| inset.load(Ordering::Relaxed) as f32)
        })),
        touch: true,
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

/// Calls a `()V` method of the activity.
fn call_activity(app: &AndroidApp, method: &std::ffi::CStr) -> Result<(), String> {
    let vm = app.vm_as_ptr() as *mut JavaVM;
    let activity = app.activity_as_ptr() as jni_sys::jobject;
    // SAFETY: the pointers come from android-activity and stay valid while the activity lives;
    // each function is checked for presence before it is called.
    unsafe {
        let mut env: *mut c_void = ptr::null_mut();
        let attach = (**vm).AttachCurrentThread.ok_or("no JNI")?;
        if attach(vm, &mut env, ptr::null_mut()) != jni_sys::JNI_OK {
            return Err("could not attach to the JVM".into());
        }
        let env = env as *mut JNIEnv;
        let functions = &**env;
        let class = (functions.GetObjectClass.ok_or("no JNI")?)(env, activity);
        let id =
            (functions.GetMethodID.ok_or("no JNI")?)(env, class, method.as_ptr(), c"()V".as_ptr());
        if !id.is_null() {
            (functions.CallVoidMethodA.ok_or("no JNI")?)(env, activity, id, ptr::null());
        }
        (functions.DeleteLocalRef.ok_or("no JNI")?)(env, class);
        if (functions.ExceptionCheck.ok_or("no JNI")?)(env) != 0 || id.is_null() {
            (functions.ExceptionClear.ok_or("no JNI")?)(env);
            return Err(format!("the activity has no working {method:?}"));
        }
    }
    Ok(())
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
extern "system" fn Java_dev_molviz_app_MainActivity_onFileFailed(
    env: *mut JNIEnv,
    _class: jclass,
    message: jstring,
) {
    // SAFETY: called by the JVM with a valid env and string.
    let message = unsafe { rust_string(env, message) };
    INBOX.push(Incoming::Failed(message));
}
