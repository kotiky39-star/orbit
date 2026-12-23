//! This bridge is also type-checked with the locked JNI crate in host tests.
use jni::objects::{JClassLoader, JObject, JValue};
use jni::refs::Global;

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
unsafe fn with_activity<R>(
    vm_ptr: *mut jni::sys::JavaVM,
    activity_ptr: jni::sys::jobject,
    f: impl FnOnce(&mut jni::Env, &JObject) -> jni::errors::Result<R>,
) -> Result<R, String> {
    let vm = unsafe { jni::JavaVM::from_raw(vm_ptr) };
    vm.attach_current_thread(|env| -> jni::errors::Result<R> {
        // AndroidApp owns this global reference for the entire call. Cast borrows
        // it and never deletes it or treats it as an owned JNI local.
        let activity = unsafe { env.as_cast_raw::<Global<JObject>>(&activity_ptr)? };
        f(env, &activity)
    })
    .map_err(|e| e.to_string())
}

fn platform_class<'a>(
    env: &mut jni::Env<'a>,
    activity: &JObject,
) -> jni::errors::Result<jni::objects::JClass<'a>> {
    let obj = env
        .call_method(
            activity,
            jni::jni_str!("getClassLoader"),
            jni::jni_sig!("()Ljava/lang/ClassLoader;"),
            &[],
        )?
        .l()?;
    let loader = env.cast_local::<JClassLoader>(obj)?;
    jni::refs::LoaderContext::Loader(&loader).load_class(
        env,
        jni::jni_str!("com.maxim.shtab.Platform"),
        false,
    )
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub unsafe fn install(
    vm_ptr: *mut jni::sys::JavaVM,
    activity_ptr: jni::sys::jobject,
    path: &str,
) -> Result<(), String> {
    unsafe {
        with_activity(vm_ptr, activity_ptr, |env, activity| {
            let obj = env
                .call_method(
                    activity,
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
                &[JValue::Object(activity), JValue::Object(&path)],
            )?;
            Ok(())
        })
    }
    .map_err(|e| format!("Не удалось открыть установщик: {e}"))
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub unsafe fn copy_text(
    vm_ptr: *mut jni::sys::JavaVM,
    activity_ptr: jni::sys::jobject,
    text: &str,
) -> Result<(), String> {
    unsafe {
        with_activity(vm_ptr, activity_ptr, |env, activity| {
            let class = platform_class(env, activity)?;
            let text = env.new_string(text)?;
            env.call_static_method(
                &class,
                jni::jni_str!("copyText"),
                jni::jni_sig!("(Landroid/app/Activity;Ljava/lang/String;)V"),
                &[JValue::Object(activity), JValue::Object(&text)],
            )?;
            Ok(())
        })
    }
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub unsafe fn set_light_status_bar(
    vm_ptr: *mut jni::sys::JavaVM,
    activity_ptr: jni::sys::jobject,
    light: bool,
) -> Result<(), String> {
    unsafe {
        with_activity(vm_ptr, activity_ptr, |env, activity| {
            let class = platform_class(env, activity)?;
            env.call_static_method(
                &class,
                jni::jni_str!("setLightStatusBar"),
                jni::jni_sig!("(Landroid/app/Activity;Z)V"),
                &[JValue::Object(activity), JValue::Bool(light)],
            )?;
            Ok(())
        })
    }
}

#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub unsafe fn set_monitor(
    vm_ptr: *mut jni::sys::JavaVM,
    activity_ptr: jni::sys::jobject,
    enabled: bool,
) -> Result<(), String> {
    unsafe {
        with_activity(vm_ptr, activity_ptr, |env, activity| {
            let class = platform_class(env, activity)?;
            env.call_static_method(
                &class,
                jni::jni_str!("setMonitor"),
                jni::jni_sig!("(Landroid/app/Activity;Z)V"),
                &[JValue::Object(activity), JValue::Bool(enabled)],
            )?;
            Ok(())
        })
    }
}

/// 0 = нет сети, 1 = обычная сеть, 2 = VPN.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub unsafe fn network_kind(
    vm_ptr: *mut jni::sys::JavaVM,
    activity_ptr: jni::sys::jobject,
) -> i32 {
    unsafe {
        with_activity(vm_ptr, activity_ptr, |env, activity| {
            let class = platform_class(env, activity)?;
            env.call_static_method(
                &class,
                jni::jni_str!("networkKind"),
                jni::jni_sig!("(Landroid/app/Activity;)I"),
                &[JValue::Object(activity)],
            )?
            .i()
        })
    }
    .unwrap_or(0)
}

/// Лог переходов фоновой проверки ("дата\tимя\t0|1" построчно)
/// для журнала инцидентов. Пустая строка, если лога нет.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub unsafe fn monitor_log(
    vm_ptr: *mut jni::sys::JavaVM,
    activity_ptr: jni::sys::jobject,
) -> String {
    unsafe {
        with_activity(vm_ptr, activity_ptr, |env, activity| {
            let class = platform_class(env, activity)?;
            let obj = env
                .call_static_method(
                    &class,
                    jni::jni_str!("monitorIncidents"),
                    jni::jni_sig!("(Landroid/app/Activity;)Ljava/lang/String;"),
                    &[JValue::Object(activity)],
                )?
                .l()?;
            let text = env.cast_local::<jni::objects::JString>(obj)?;
            text.try_to_string(env)
        })
    }
    .unwrap_or_default()
}

/// Итог ручной проверки для виджета: виджет не должен ждать фоновую.
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub unsafe fn record_check(
    vm_ptr: *mut jni::sys::JavaVM,
    activity_ptr: jni::sys::jobject,
    summary: &str,
    ok: i32,
    total: i32,
) -> Result<(), String> {
    unsafe {
        with_activity(vm_ptr, activity_ptr, |env, activity| {
            let class = platform_class(env, activity)?;
            let summary = env.new_string(summary)?;
            env.call_static_method(
                &class,
                jni::jni_str!("recordCheck"),
                jni::jni_sig!("(Landroid/app/Activity;Ljava/lang/String;II)V"),
                &[
                    JValue::Object(activity),
                    JValue::Object(&summary),
                    JValue::Int(ok),
                    JValue::Int(total),
                ],
            )?;
            Ok(())
        })
    }
}
