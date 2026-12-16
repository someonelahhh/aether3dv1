//! Small platform helpers.
use std::path::Path;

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

/// Opens the directory containing a saved/exported file in the platform's file browser.
pub fn open_folder(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "android")]
    {
        return android_open_folder(path).map_err(|e| e.to_string());
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("explorer").arg(path).spawn().map_err(|e| e.to_string())?;
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg(path).spawn().map_err(|e| e.to_string())?;
        return Ok(());
    }
    #[cfg(all(unix, not(target_os = "android"), not(target_os = "macos")))]
    {
        std::process::Command::new("xdg-open").arg(path).spawn().map_err(|e| e.to_string())?;
        return Ok(());
    }
    #[allow(unreachable_code)]
    Err("Opening folders is not supported on this platform.".into())
}

#[cfg(target_os = "android")]
fn android_open_folder(path: &Path) -> jni::errors::Result<()> {
    use jni::objects::{JObject, JValue};
    let relative = path.strip_prefix("/storage/emulated/0").unwrap_or(path);
    let document_id = format!("primary:{}", relative.to_string_lossy().trim_start_matches('/'));
    let encoded_id: String = document_id.bytes().map(|b| {
        if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }
    }).collect();
    let uri_text = format!("content://com.android.externalstorage.documents/document/{encoded_id}");

    let ctx = ndk_context::android_context();
    let vm = unsafe { jni::JavaVM::from_raw(ctx.vm().cast())? };
    let mut env = vm.attach_current_thread()?;
    let activity = unsafe { JObject::from_raw(ctx.context().cast()) };
    let intent = env.new_object("android/content/Intent", "()V", &[])?;
    let action = env.new_string("android.intent.action.OPEN_DOCUMENT_TREE")?;
    env.call_method(&intent, "setAction", "(Ljava/lang/String;)Landroid/content/Intent;", &[JValue::Object(&action)])?;
    let uri_text = env.new_string(uri_text)?;
    let uri = env.call_static_method("android/net/Uri", "parse", "(Ljava/lang/String;)Landroid/net/Uri;", &[JValue::Object(&uri_text)])?.l()?;
    let extra = env.new_string("android.provider.extra.INITIAL_URI")?;
    env.call_method(&intent, "putExtra", "(Ljava/lang/String;Landroid/os/Parcelable;)Landroid/content/Intent;", &[JValue::Object(&extra), JValue::Object(&uri)])?;
    env.call_method(&intent, "addFlags", "(I)Landroid/content/Intent;", &[JValue::Int(3)])?;
    env.call_method(&activity, "startActivity", "(Landroid/content/Intent;)V", &[JValue::Object(&intent)])?;
    Ok(())
}
