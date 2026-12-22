//! This bridge is also type-checked with the locked JNI crate in host tests.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub unsafe fn install(
    vm_ptr: *mut jni::sys::JavaVM,
    activity_ptr: jni::sys::jobject,
    path: &str,
) -> Result<(), String> {
    use jni::objects::{JClassLoader, JObject, JValue};
    use jni::refs::Global;
    let vm = unsafe { jni::JavaVM::from_raw(vm_ptr) };
    vm.attach_current_thread(|env| -> jni::errors::Result<()> {
        // AndroidApp owns this global reference for the entire call. Cast borrows
        // it and never deletes it or treats it as an owned JNI local.
        let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&activity_ptr)? };
        let obj = env
            .call_method(
                &*activity,
                jni::jni_str!("getClassLoader"),
                jni::jni_sig!("()Ljava/lang/ClassLoader;"),
                &[],
            )?
            .l()?;
        let loader = env.cast_local::<JClassLoader>(obj)?;
        let class = jni::refs::LoaderContext::Loader(&loader).load_class(
            env,
            jni::jni_str!("com.maxim.shtab.Updater"),
            false,
        )?;
        let path = env.new_string(path)?;
        env.call_static_method(
            &class,
            jni::jni_str!("install"),
            jni::jni_sig!("(Landroid/app/Activity;Ljava/lang/String;)V"),
            &[JValue::Object(&activity), JValue::Object(&path)],
        )?;
        Ok(())
    })
    .map_err(|e| format!("Не удалось открыть установщик: {e}"))
}
