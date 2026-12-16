//! Small platform helpers.

/// Copies text to the Android clipboard through JNI (type-checked on desktop, only called on Android).
pub fn copy_text(text: &str) -> bool {
    if !cfg!(target_os = "android") { return false; } // desktop copies through egui's clipboard
    android_copy(text).is_ok()
}

fn android_copy(text: &str) -> jni::errors::Result<()> {
    use jni::objects::{JObject, JValue};
    let ctx = ndk_context::android_context();
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast())? };
    let mut env = vm.attach_current_thread()?;
    let activity = unsafe { JObject::from_raw(ctx.context().cast()) };
    let name = env.new_string("clipboard")?;
    let cm = env.call_method(&activity, "getSystemService", "(Ljava/lang/String;)Ljava/lang/Object;", &[JValue::Object(&name)])?.l()?;
    let (label, txt) = (env.new_string("Aether3D link")?, env.new_string(text)?);
    let clip = env.call_static_method("android/content/ClipData", "newPlainText", "(Ljava/lang/CharSequence;Ljava/lang/CharSequence;)Landroid/content/ClipData;", &[JValue::Object(&label), JValue::Object(&txt)])?.l()?;
    env.call_method(&cm, "setPrimaryClip", "(Landroid/content/ClipData;)V", &[JValue::Object(&clip)])?;
    Ok(())
}
