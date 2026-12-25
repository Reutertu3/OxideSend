//! What the interface needs from Android, by calls between Rust and MainActivity.kt.
use crate::{news::Note, post, Device, Event, Picked};
use android_activity::AndroidApp;
use eframe::egui;
use jni::objects::{JLongArray, JObject, JObjectArray, JString, JValue};
use jni::sys::{jboolean, jint};
use jni::{JNIEnv, JavaVM};
use oxidesend_core::{Item, Source};
use std::fs::File;
use std::os::fd::FromRawFd;
use std::sync::OnceLock;

static APP: OnceLock<AndroidApp> = OnceLock::new();

#[no_mangle]
fn android_main(app: AndroidApp) {
    let _ = APP.set(app.clone());
    let options = eframe::NativeOptions {
        android_app: Some(app),
        ..Default::default()
    };
    if let Err(e) = crate::run(options) {
        panic!("could not start the interface: {e}");
    }
}

pub fn device() -> Result<Device, String> {
    let model = std::process::Command::new("getprop").arg("ro.product.model").output();
    let model = model
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default();
    let model = if model.is_empty() { "Android".to_string() } else { model };
    Ok(Device {
        alias: model.clone(),
        model,
        kind: "mobile",
        config: APP
            .get()
            .and_then(|a| a.internal_data_path())
            .ok_or("Android gave the app no storage")?,
        // Android 11+ lets apps create their own files here without a permission.
        downloads: "/sdcard/Download/OxideSend".into(),
    })
}

fn with_activity<T>(call: impl FnOnce(&mut JNIEnv, &JObject) -> jni::errors::Result<T>) -> Result<T, String> {
    let app = APP.get().ok_or("The app is still starting")?;
    // SAFETY: both pointers stay valid until the activity is destroyed, and that ends the process.
    let vm = unsafe { JavaVM::from_raw(app.vm_as_ptr().cast()) }.map_err(|e| e.to_string())?;
    let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
    let mut env = vm.attach_current_thread().map_err(|e| e.to_string())?;
    call(&mut env, &activity).map_err(|e| {
        // A pending Java exception would crash the next call.
        let _ = env.exception_clear();
        e.to_string()
    })
}

pub fn pick_files() -> Result<(), String> {
    with_activity(|env, activity| env.call_method(activity, "pickFiles", "()V", &[]).map(drop))
}

/// Opens a system text dialog. The answer arrives as `Event::Text` with the same tag.
pub fn ask_text(tag: &str, title: &str, value: &str) -> Result<(), String> {
    with_activity(|env, activity| {
        let (tag, title, value) = (env.new_string(tag)?, env.new_string(title)?, env.new_string(value)?);
        let args = [JValue::Object(&tag), JValue::Object(&title), JValue::Object(&value)];
        let signature = "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;)V";
        env.call_method(activity, "askText", signature, &args).map(drop)
    })
}

pub fn copy(_: &egui::Context, text: &str) -> Result<(), String> {
    with_activity(|env, activity| {
        let text = env.new_string(text)?;
        env.call_method(activity, "copyText", "(Ljava/lang/String;)V", &[JValue::Object(&text)])
            .map(drop)
    })
}

/// Received files are in Downloads, and Android has its own app for that.
pub fn show_folder(_: &std::path::Path) -> Result<(), String> {
    with_activity(|env, activity| env.call_method(activity, "showDownloads", "()V", &[]).map(drop))
        .map_err(|_| "This phone has no app that shows downloads".into())
}

pub fn leave() -> Result<(), String> {
    with_activity(|env, activity| env.call_method(activity, "leave", "()V", &[]).map(drop))
}

/// Runs a foreground service while the app should stay reachable or something is on its way. Can't start one
/// while the app is in the background.
pub fn set_service(background: bool, busy: bool) -> Result<(), String> {
    let args = [background.into(), busy.into()];
    with_activity(|env, activity| env.call_method(activity, "setService", "(ZZ)V", &args).map(drop))
}

pub fn show_note(note: &Note) -> Result<(), String> {
    with_activity(|env, activity| {
        let (id, title) = (env.new_string(&note.id)?, env.new_string(&note.title)?);
        let body = env.new_string(&note.body)?;
        let texts = [&id, &title, &body].map(|text| JValue::Object(text));
        let args = [texts[0], texts[1], texts[2], note.ask.into()];
        let signature = "(Ljava/lang/String;Ljava/lang/String;Ljava/lang/String;Z)V";
        env.call_method(activity, "showNote", signature, &args).map(drop)
    })
}

pub fn hide_note(id: &str) -> Result<(), String> {
    with_activity(|env, activity| {
        let id = env.new_string(id)?;
        env.call_method(activity, "hideNote", "(Ljava/lang/String;)V", &[JValue::Object(&id)])
            .map(drop)
    })
}

pub fn open(uri: &str) -> std::io::Result<File> {
    let fd = with_activity(|env, activity| {
        let uri = env.new_string(uri)?;
        env.call_method(activity, "openFile", "(Ljava/lang/String;)I", &[JValue::Object(&uri)])?
            .i()
    })
    .map_err(std::io::Error::other)?;
    // SAFETY: openFile detaches the descriptor, so this File is its only owner.
    Ok(unsafe { File::from_raw_fd(fd) })
}

fn string(env: &mut JNIEnv, value: JObject) -> jni::errors::Result<String> {
    Ok(env.get_string(&JString::from(value))?.into())
}

/// A size of -1 means that Android does not know it.
#[no_mangle]
extern "system" fn Java_io_github_reutertu3_oxidesend_MainActivity_onFiles(
    mut env: JNIEnv,
    _: JObject,
    uris: JObjectArray,
    names: JObjectArray,
    sizes: JLongArray,
    shared: jboolean,
) {
    let mut read = || -> jni::errors::Result<Vec<(String, String, i64)>> {
        let mut size = vec![0; env.get_array_length(&uris)? as usize];
        env.get_long_array_region(&sizes, 0, &mut size)?;
        size.into_iter()
            .enumerate()
            .map(|(i, size)| {
                // Android limits how many local references one call may hold.
                env.with_local_frame(4, |env| {
                    let (uri, name) = (
                        env.get_object_array_element(&uris, i as i32)?,
                        env.get_object_array_element(&names, i as i32)?,
                    );
                    Ok((string(env, uri)?, string(env, name)?, size))
                })
            })
            .collect()
    };
    let files = match read() {
        Ok(files) => files,
        Err(e) => return post(Event::Notice(format!("Could not read the chosen files: {e}"))),
    };
    if let Some((_, name, _)) = files.iter().find(|(_, _, size)| *size < 0) {
        post(Event::Notice(format!(
            "{name} can't be sent, because its app doesn't say how large it is"
        )));
    }
    let files = files.into_iter().filter(|(_, _, size)| *size >= 0);
    let picked = files.map(|(uri, name, size)| Picked {
        name: name.clone(),
        items: vec![Item {
            source: Source::File(uri),
            name,
            size: size as u64,
        }],
    });
    let picked = picked.collect();
    post(if shared != 0 {
        Event::Shared(picked)
    } else {
        Event::Picked(picked)
    });
}

#[no_mangle]
extern "system" fn Java_io_github_reutertu3_oxidesend_MainActivity_onText(
    mut env: JNIEnv,
    _: JObject,
    tag: JObject,
    value: JObject,
) {
    if let (Ok(tag), Ok(text)) = (string(&mut env, tag), string(&mut env, value)) {
        post(Event::Text { tag, text });
    }
}

#[no_mangle]
extern "system" fn Java_io_github_reutertu3_oxidesend_MainActivity_onAnswer(
    mut env: JNIEnv,
    _: JObject,
    id: JObject,
    accept: jboolean,
) {
    if let Ok(id) = string(&mut env, id) {
        crate::answer(&id, accept != 0);
    }
}

#[no_mangle]
extern "system" fn Java_io_github_reutertu3_oxidesend_MainActivity_onVisible(_: JNIEnv, _: JObject, visible: jboolean) {
    crate::set_focused(visible != 0);
    // Android allows starting the service now, even if nothing else changed.
    crate::CHANGED.notify_one();
}

#[no_mangle]
extern "system" fn Java_io_github_reutertu3_oxidesend_MainActivity_onBack(_: JNIEnv, _: JObject) {
    post(Event::Back);
}

#[no_mangle]
extern "system" fn Java_io_github_reutertu3_oxidesend_MainActivity_onInsets(
    _: JNIEnv,
    _: JObject,
    left: jint,
    top: jint,
    right: jint,
    bottom: jint,
) {
    post(Event::Insets([left, top, right, bottom].map(|v| v as f32)));
}
