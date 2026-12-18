use jni::objects::{GlobalRef, JByteArray, JClass, JObject, JString, JValue};
use jni::sys::{jboolean, jint, jlong, JNI_FALSE, JNI_TRUE, JNI_VERSION_1_6};
use jni::{JNIEnv, JavaVM};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Mutex, OnceLock};

#[derive(Debug, Clone)]
pub enum BridgeEvent {
    Ready,
    PlayerTick {
        position_ms: i64,
        duration_ms: i64,
        playing: bool,
        buffering: bool,
        rate_milli: u32,
    },
    PlayerEnded,
    PlayerError {
        code: i32,
    },
    RecorderDone {
        ok: bool,
        duration_ms: u32,
        bytes: Vec<u8>,
    },
    PhotoPicked {
        bytes: Vec<u8>,
    },
    FcmToken(String),
    PipChanged(bool),
    ForegroundChanged(bool),
    NotificationAction(String),
}

static VM_PTR: AtomicUsize = AtomicUsize::new(0);
static READY: AtomicBool = AtomicBool::new(false);
static ACTIVITY: OnceLock<Mutex<Option<GlobalRef>>> = OnceLock::new();
static CLASS_LOADER: OnceLock<Mutex<Option<GlobalRef>>> = OnceLock::new();
static FILES_DIR: OnceLock<Mutex<String>> = OnceLock::new();
static EVENT_TX: OnceLock<Sender<BridgeEvent>> = OnceLock::new();
static EVENT_RX: OnceLock<Mutex<Receiver<BridgeEvent>>> = OnceLock::new();

fn event_tx() -> &'static Sender<BridgeEvent> {
    EVENT_TX.get_or_init(|| {
        let (tx, rx) = channel();
        let _ = EVENT_RX.set(Mutex::new(rx));
        tx
    })
}

fn emit(event: BridgeEvent) {
    let _ = event_tx().send(event);
}

pub fn drain_events() -> Vec<BridgeEvent> {
    let _ = event_tx();
    let mut out = Vec::new();
    if let Some(rx) = EVENT_RX.get() {
        if let Ok(rx) = rx.lock() {
            while let Ok(event) = rx.try_recv() {
                out.push(event);
            }
        }
    }
    out
}

pub fn is_ready() -> bool {
    READY.load(Ordering::SeqCst)
}

pub fn files_dir() -> PathBuf {
    if let Some(dir) = FILES_DIR.get() {
        if let Ok(dir) = dir.lock() {
            if !dir.is_empty() {
                return PathBuf::from(dir.clone());
            }
        }
    }
    PathBuf::from("/data/data/com.nanaimut.bgt/files")
}

fn java_vm() -> Option<JavaVM> {
    let ptr = VM_PTR.load(Ordering::SeqCst);
    if ptr == 0 {
        return None;
    }
    unsafe { JavaVM::from_raw(ptr as *mut jni::sys::JavaVM) }.ok()
}

fn with_env<R>(f: impl FnOnce(&mut JNIEnv) -> Option<R>) -> Option<R> {
    let vm = java_vm()?;
    let mut guard = vm.attach_current_thread().ok()?;
    f(&mut *guard)
}

fn bridge_class<'a>(env: &mut JNIEnv<'a>) -> Option<JClass<'a>> {
    let loader_ref = CLASS_LOADER.get()?.lock().ok()?.clone()?;
    let name = env.new_string("com.nanaimut.bgt.NanaBridge").ok()?;
    let class_obj = env
        .call_method(
            loader_ref.as_obj(),
            "loadClass",
            "(Ljava/lang/String;)Ljava/lang/Class;",
            &[JValue::Object(&name)],
        )
        .ok()?
        .l()
        .ok()?;
    Some(JClass::from(class_obj))
}

fn call_static(sig: &str, name: &str, args: &[JValue]) -> bool {
    with_env(|env| {
        let class = bridge_class(env)?;
        env.call_static_method(&class, name, sig, args).ok()?;
        Some(())
    })
    .is_some()
}

fn call_static_string(sig: &str, name: &str, value: &str) -> bool {
    with_env(|env| {
        let class = bridge_class(env)?;
        let text = env.new_string(value).ok()?;
        env.call_static_method(&class, name, sig, &[JValue::Object(&text)])
            .ok()?;
        Some(())
    })
    .is_some()
}

fn jbool(value: bool) -> jboolean {
    if value {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

pub fn player_load(url: &str, title: &str, position_ms: i64, play: bool) -> bool {
    with_env(|env| {
        let class = bridge_class(env)?;
        let url_text = env.new_string(url).ok()?;
        let title_text = env.new_string(title).ok()?;
        env.call_static_method(
            &class,
            "playerLoad",
            "(Ljava/lang/String;Ljava/lang/String;JZ)V",
            &[
                JValue::Object(&url_text),
                JValue::Object(&title_text),
                JValue::Long(position_ms),
                JValue::Bool(jbool(play)),
            ],
        )
        .ok()?;
        Some(())
    })
    .is_some()
}

pub fn player_play() -> bool {
    call_static("()V", "playerPlay", &[])
}

pub fn player_pause() -> bool {
    call_static("()V", "playerPause", &[])
}

pub fn player_seek(position_ms: i64) -> bool {
    call_static("(J)V", "playerSeek", &[JValue::Long(position_ms)])
}

pub fn player_set_rate(rate_milli: u32) -> bool {
    call_static("(I)V", "playerSetRate", &[JValue::Int(rate_milli as jint)])
}

pub fn player_set_volume(volume: f32) -> bool {
    call_static("(F)V", "playerSetVolume", &[JValue::Float(volume)])
}

pub fn player_stop() -> bool {
    call_static("()V", "playerStop", &[])
}

pub fn player_set_rect(x: i32, y: i32, width: i32, height: i32, visible: bool) -> bool {
    call_static(
        "(IIIIZ)V",
        "playerSetRect",
        &[
            JValue::Int(x),
            JValue::Int(y),
            JValue::Int(width),
            JValue::Int(height),
            JValue::Bool(jbool(visible)),
        ],
    )
}

pub fn set_fullscreen(fullscreen: bool) -> bool {
    call_static("(Z)V", "setFullscreen", &[JValue::Bool(jbool(fullscreen))])
}

pub fn enter_pip() -> bool {
    call_static("()V", "enterPip", &[])
}

pub fn set_brightness(value: f32) -> bool {
    call_static("(F)V", "setBrightness", &[JValue::Float(value)])
}

pub fn start_recording() -> bool {
    call_static("()V", "startRecording", &[])
}

pub fn stop_recording() -> bool {
    call_static("()V", "stopRecording", &[])
}

pub fn play_voice(bytes: &[u8]) -> bool {
    with_env(|env| {
        let class = bridge_class(env)?;
        let array = env.byte_array_from_slice(bytes).ok()?;
        env.call_static_method(&class, "playVoice", "([B)V", &[JValue::Object(&array)])
            .ok()?;
        Some(())
    })
    .is_some()
}

pub fn stop_voice() -> bool {
    call_static("()V", "stopVoice", &[])
}

pub fn pick_photo() -> bool {
    call_static("()V", "pickPhoto", &[])
}

pub fn show_notification(id: i32, title: &str, body: &str) -> bool {
    with_env(|env| {
        let class = bridge_class(env)?;
        let title_text = env.new_string(title).ok()?;
        let body_text = env.new_string(body).ok()?;
        env.call_static_method(
            &class,
            "showNotification",
            "(ILjava/lang/String;Ljava/lang/String;)V",
            &[
                JValue::Int(id),
                JValue::Object(&title_text),
                JValue::Object(&body_text),
            ],
        )
        .ok()?;
        Some(())
    })
    .is_some()
}

pub fn cancel_notification(id: i32) -> bool {
    call_static("(I)V", "cancelNotification", &[JValue::Int(id)])
}

pub fn set_push_enabled(enabled: bool) -> bool {
    call_static("(Z)V", "setPushEnabled", &[JValue::Bool(jbool(enabled))])
}

pub fn share_text(title: &str, text: &str) -> bool {
    with_env(|env| {
        let class = bridge_class(env)?;
        let title_text = env.new_string(title).ok()?;
        let body_text = env.new_string(text).ok()?;
        env.call_static_method(
            &class,
            "shareText",
            "(Ljava/lang/String;Ljava/lang/String;)V",
            &[JValue::Object(&title_text), JValue::Object(&body_text)],
        )
        .ok()?;
        Some(())
    })
    .is_some()
}

pub fn toast(message: &str) -> bool {
    call_static_string("(Ljava/lang/String;)V", "toast", message)
}

pub fn request_notification_permission() -> bool {
    call_static("()V", "requestNotificationPermission", &[])
}

pub fn set_keep_screen_on(enabled: bool) -> bool {
    call_static("(Z)V", "setKeepScreenOn", &[JValue::Bool(jbool(enabled))])
}

#[no_mangle]
pub extern "system" fn JNI_OnLoad(
    vm: *mut jni::sys::JavaVM,
    _reserved: *mut std::ffi::c_void,
) -> jint {
    VM_PTR.store(vm as usize, Ordering::SeqCst);
    JNI_VERSION_1_6
}

#[no_mangle]
pub extern "system" fn Java_com_nanaimut_bgt_NanaNative_nativeInit(
    mut env: JNIEnv,
    _class: JClass,
    activity: JObject,
    files_dir: JString,
) {
    if let Ok(vm) = env.get_java_vm() {
        VM_PTR.store(vm.get_java_vm_pointer() as usize, Ordering::SeqCst);
    }
    if let Ok(dir) = env.get_string(&files_dir) {
        let text: String = dir.to_string_lossy().into_owned();
        let slot = FILES_DIR.get_or_init(|| Mutex::new(String::new()));
        if let Ok(mut slot) = slot.lock() {
            *slot = text;
        }
    }
    if let Ok(loader) = env.call_method(
        &activity,
        "getClassLoader",
        "()Ljava/lang/ClassLoader;",
        &[],
    ) {
        if let Ok(loader_obj) = loader.l() {
            if let Ok(global) = env.new_global_ref(&loader_obj) {
                let slot = CLASS_LOADER.get_or_init(|| Mutex::new(None));
                if let Ok(mut slot) = slot.lock() {
                    *slot = Some(global);
                }
            }
        }
    }
    if let Ok(global) = env.new_global_ref(&activity) {
        let slot = ACTIVITY.get_or_init(|| Mutex::new(None));
        if let Ok(mut slot) = slot.lock() {
            *slot = Some(global);
        }
    }
    READY.store(true, Ordering::SeqCst);
    crate::logbuf::log_line("bridge ready");
    emit(BridgeEvent::Ready);
}

#[no_mangle]
pub extern "system" fn Java_com_nanaimut_bgt_NanaNative_nativePlayerEvent(
    _env: JNIEnv,
    _class: JClass,
    kind: jint,
    position_ms: jlong,
    duration_ms: jlong,
    playing: jboolean,
    buffering: jboolean,
    rate_milli: jint,
    error_code: jint,
) {
    match kind {
        1 => emit(BridgeEvent::PlayerEnded),
        2 => emit(BridgeEvent::PlayerError { code: error_code }),
        _ => emit(BridgeEvent::PlayerTick {
            position_ms,
            duration_ms,
            playing: playing == JNI_TRUE,
            buffering: buffering == JNI_TRUE,
            rate_milli: rate_milli.max(0) as u32,
        }),
    }
}

#[no_mangle]
pub extern "system" fn Java_com_nanaimut_bgt_NanaNative_nativeRecorderEvent(
    mut env: JNIEnv,
    _class: JClass,
    ok: jboolean,
    duration_ms: jlong,
    bytes: JByteArray,
) {
    let data = read_byte_array(&mut env, &bytes);
    emit(BridgeEvent::RecorderDone {
        ok: ok == JNI_TRUE,
        duration_ms: duration_ms.max(0) as u32,
        bytes: data,
    });
}

#[no_mangle]
pub extern "system" fn Java_com_nanaimut_bgt_NanaNative_nativePhotoEvent(
    mut env: JNIEnv,
    _class: JClass,
    bytes: JByteArray,
) {
    let data = read_byte_array(&mut env, &bytes);
    emit(BridgeEvent::PhotoPicked { bytes: data });
}

#[no_mangle]
pub extern "system" fn Java_com_nanaimut_bgt_NanaNative_nativeFcmToken(
    mut env: JNIEnv,
    _class: JClass,
    token: JString,
) {
    if let Ok(text) = env.get_string(&token) {
        emit(BridgeEvent::FcmToken(text.to_string_lossy().into_owned()));
    }
}

#[no_mangle]
pub extern "system" fn Java_com_nanaimut_bgt_NanaNative_nativePipChanged(
    _env: JNIEnv,
    _class: JClass,
    in_pip: jboolean,
) {
    emit(BridgeEvent::PipChanged(in_pip == JNI_TRUE));
}

#[no_mangle]
pub extern "system" fn Java_com_nanaimut_bgt_NanaNative_nativeLifecycle(
    _env: JNIEnv,
    _class: JClass,
    foreground: jboolean,
) {
    emit(BridgeEvent::ForegroundChanged(foreground == JNI_TRUE));
}

#[no_mangle]
pub extern "system" fn Java_com_nanaimut_bgt_NanaNative_nativeNotificationAction(
    mut env: JNIEnv,
    _class: JClass,
    action: JString,
) {
    if let Ok(text) = env.get_string(&action) {
        emit(BridgeEvent::NotificationAction(
            text.to_string_lossy().into_owned(),
        ));
    }
}

#[no_mangle]
pub extern "system" fn Java_com_nanaimut_bgt_NanaNative_nativeSyncInbox(
    mut env: JNIEnv,
    _class: JClass,
    files_dir: JString,
    push_type: JString,
) -> jint {
    if let Ok(vm) = env.get_java_vm() {
        VM_PTR.store(vm.get_java_vm_pointer() as usize, Ordering::SeqCst);
    }
    let dir = env
        .get_string(&files_dir)
        .map(|text| text.to_string_lossy().into_owned())
        .unwrap_or_default();
    let kind = env
        .get_string(&push_type)
        .map(|text| text.to_string_lossy().into_owned())
        .unwrap_or_else(|_| "mls".to_string());
    if dir.is_empty() {
        return 2;
    }
    let slot = FILES_DIR.get_or_init(|| Mutex::new(String::new()));
    if let Ok(mut slot) = slot.lock() {
        *slot = dir.clone();
    }
    crate::runtime::sync_inbox_headless(PathBuf::from(dir), &kind)
}

fn read_byte_array(env: &mut JNIEnv, array: &JByteArray) -> Vec<u8> {
    if array.is_null() {
        return Vec::new();
    }
    let len = match env.get_array_length(array) {
        Ok(len) => len,
        Err(_) => return Vec::new(),
    };
    if len <= 0 {
        return Vec::new();
    }
    let mut buffer = vec![0i8; len as usize];
    if env.get_byte_array_region(array, 0, &mut buffer).is_err() {
        return Vec::new();
    }
    buffer.into_iter().map(|value| value as u8).collect()
}
