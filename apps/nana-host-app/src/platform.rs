use std::path::PathBuf;

pub fn data_dir() -> PathBuf {
    if let Ok(value) = std::env::var("NANA_DATA_DIR") {
        if !value.trim().is_empty() {
            return PathBuf::from(value);
        }
    }
    #[cfg(windows)]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            if !local.trim().is_empty() {
                return PathBuf::from(local).join("NanaHost");
            }
        }
        PathBuf::from("nana-host-data")
    }
    #[cfg(target_os = "android")]
    {
        android_bridge::files_dir()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("nana-host-data"))
    }
    #[cfg(not(any(windows, target_os = "android")))]
    {
        PathBuf::from("nana-host-data")
    }
}

pub fn video_dir() -> PathBuf {
    if let Ok(value) = std::env::var("NANA_VIDEO_DIR") {
        if !value.trim().is_empty() {
            return PathBuf::from(value);
        }
    }
    #[cfg(windows)]
    {
        PathBuf::from("C:\\nanaimut")
    }
    #[cfg(target_os = "android")]
    {
        android_bridge::external_video_dir()
            .map(PathBuf::from)
            .unwrap_or_else(|| data_dir().join("nanaimut"))
    }
    #[cfg(not(any(windows, target_os = "android")))]
    {
        PathBuf::from("nanaimut")
    }
}

pub fn prepare_environment() {
    #[cfg(target_os = "android")]
    {
        if let Some(native_dir) = android_bridge::native_lib_dir() {
            let candidate = PathBuf::from(native_dir).join("libcloudflared.so");
            if candidate.is_file() {
                std::env::set_var("NANA_CLOUDFLARED", candidate);
            }
        }
        std::env::set_var("NANA_VIDEO_DIR", video_dir());
        std::env::set_var("NANA_CACHE_DIR", data_dir().join("cache"));
    }
}

pub fn battery_exemption_ok() -> Option<bool> {
    #[cfg(target_os = "android")]
    {
        android_bridge::battery_exemption_ok()
    }
    #[cfg(not(target_os = "android"))]
    {
        None
    }
}

pub fn request_battery_exemption() {
    #[cfg(target_os = "android")]
    {
        android_bridge::request_battery_exemption();
    }
}

pub fn set_foreground_service(running: bool) {
    #[cfg(target_os = "android")]
    {
        if running {
            android_bridge::start_foreground_service();
        } else {
            android_bridge::stop_foreground_service();
        }
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = running;
    }
}

pub fn thumbnail_bytes_for(path: &std::path::Path) -> Option<Vec<u8>> {
    #[cfg(target_os = "android")]
    {
        android_bridge::thumbnail_bytes(&path.to_string_lossy())
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = path;
        None
    }
}

pub fn pick_document(mime: &str) {
    #[cfg(target_os = "android")]
    {
        android_bridge::pick_document(mime);
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = mime;
    }
}

pub fn take_picked_path() -> Option<PathBuf> {
    #[cfg(target_os = "android")]
    {
        android_bridge::take_picked_path().map(PathBuf::from)
    }
    #[cfg(not(target_os = "android"))]
    {
        None
    }
}

pub fn delete_picked_original() -> bool {
    #[cfg(target_os = "android")]
    {
        android_bridge::delete_picked_original()
    }
    #[cfg(not(target_os = "android"))]
    {
        false
    }
}

#[cfg(target_os = "android")]
mod android_bridge {
    use jni::objects::{GlobalRef, JClass, JObject, JString, JValue};
    use jni::JavaVM;
    use std::sync::OnceLock;

    static BRIDGE_CLASS: OnceLock<GlobalRef> = OnceLock::new();

    fn with_env<T>(action: impl FnOnce(&mut jni::JNIEnv) -> Option<T>) -> Option<T> {
        let context = ndk_context::android_context();
        let vm = unsafe { JavaVM::from_raw(context.vm().cast()) }.ok()?;
        let mut env = vm.attach_current_thread().ok()?;
        let result = action(&mut env);
        if env.exception_check().unwrap_or(false) {
            let _ = env.exception_clear();
        }
        result
    }

    fn bridge_class<'a>(env: &mut jni::JNIEnv<'a>) -> Option<JClass<'a>> {
        if let Some(global) = BRIDGE_CLASS.get() {
            return Some(JClass::from(env.new_local_ref(global.as_obj()).ok()?));
        }
        let context = ndk_context::android_context();
        let activity = unsafe { JObject::from_raw(context.context().cast()) };
        let loader = env
            .call_method(&activity, "getClassLoader", "()Ljava/lang/ClassLoader;", &[])
            .ok()?
            .l()
            .ok()?;
        let name = env.new_string("dev.dioxus.main.HostBridge").ok()?;
        let class_obj = env
            .call_method(
                &loader,
                "loadClass",
                "(Ljava/lang/String;)Ljava/lang/Class;",
                &[JValue::Object(&name)],
            )
            .ok()?
            .l()
            .ok()?;
        if let Ok(global) = env.new_global_ref(&class_obj) {
            let _ = BRIDGE_CLASS.set(global);
        }
        Some(JClass::from(class_obj))
    }

    fn call_string_method(method: &str) -> Option<String> {
        with_env(|env| {
            let class = bridge_class(env)?;
            let value = env
                .call_static_method(&class, method, "()Ljava/lang/String;", &[])
                .ok()?;
            let object = value.l().ok()?;
            if object.is_null() {
                return None;
            }
            let text: String = env.get_string(&JString::from(object)).ok()?.into();
            Some(text)
        })
    }

    fn call_bool_method(method: &str) -> Option<bool> {
        with_env(|env| {
            let class = bridge_class(env)?;
            let value = env
                .call_static_method(&class, method, "()Z", &[])
                .ok()?;
            value.z().ok()
        })
    }

    fn call_void_method(method: &str) {
        let _ = with_env(|env| {
            let class = bridge_class(env)?;
            env.call_static_method(&class, method, "()V", &[]).ok()?;
            Some(())
        });
    }

    pub fn files_dir() -> Option<String> {
        call_string_method("filesDir")
    }

    pub fn external_video_dir() -> Option<String> {
        call_string_method("externalVideoDir")
    }

    pub fn native_lib_dir() -> Option<String> {
        call_string_method("nativeLibDir")
    }

    pub fn battery_exemption_ok() -> Option<bool> {
        call_bool_method("batteryExemptionOk")
    }

    pub fn request_battery_exemption() {
        call_void_method("requestBatteryExemption");
    }

    pub fn start_foreground_service() {
        call_void_method("startForegroundService");
    }

    pub fn stop_foreground_service() {
        call_void_method("stopForegroundService");
    }

    pub fn pick_document(mime: &str) {
        let mime = mime.to_string();
        let _ = with_env(|env| {
            let class = bridge_class(env)?;
            let text = env.new_string(&mime).ok()?;
            let object = JObject::from(text);
            let value = JValue::Object(&object);
            env.call_static_method(
                &class,
                "pickDocument",
                "(Ljava/lang/String;)V",
                &[value],
            )
            .ok()?;
            Some(())
        });
    }

    pub fn take_picked_path() -> Option<String> {
        call_string_method("takePickedPath")
    }

    pub fn delete_picked_original() -> bool {
        call_bool_method("deletePickedOriginal").unwrap_or(false)
    }

    pub fn thumbnail_bytes(path: &str) -> Option<Vec<u8>> {
        let path = path.to_string();
        with_env(|env| {
            let class = bridge_class(env)?;
            let text = env.new_string(&path).ok()?;
            let object = JObject::from(text);
            let value = JValue::Object(&object);
            let result = env
                .call_static_method(
                    &class,
                    "thumbnailBytes",
                    "(Ljava/lang/String;)[B",
                    &[value],
                )
                .ok()?;
            let object = result.l().ok()?;
            if object.is_null() {
                return None;
            }
            env.convert_byte_array(&jni::objects::JByteArray::from(object))
                .ok()
        })
    }
}
