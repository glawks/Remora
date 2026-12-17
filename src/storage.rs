//! Where the paired Pi's session (host and device token) is kept between launches.
//!
//! Android: the session is encrypted with an AES-256-GCM key that lives in the
//! Android Keystore and never leaves it, and the encrypted file is written to the
//! app's `no_backup` folder so it is left out of cloud backups and device-to-device
//! transfers. A copy restored without its Keystore key cannot be decrypted, so the
//! app forgets it and asks for a new pairing code.
//!
//! Desktop preview: a plain JSON file with 0600 permissions, as before.
//!
//! Errors are short fixed strings: no token, ciphertext or Java message is logged.

use std::{fs, io::Write, path::{Path, PathBuf}};

pub struct SessionStore {
    path: PathBuf,
    /// Plaintext file written by 0.2.0-dev builds before encryption; migrated once, then deleted.
    legacy: Option<PathBuf>,
    #[cfg(target_os = "android")]
    vm: jni::JavaVM,
}

impl SessionStore {
    /// Unencrypted store for the desktop preview.
    #[cfg(not(target_os = "android"))]
    pub fn plain(path: PathBuf) -> Self {
        Self { path, legacy: None }
    }

    pub fn load(&self) -> Option<Vec<u8>> {
        #[cfg(target_os = "android")]
        {
            match fs::read(&self.path) {
                Ok(sealed) => match keystore::open(&self.vm, &sealed) {
                    Ok(plain) => Some(plain),
                    Err(e) => {
                        // Typically a file restored onto another device or a wiped Keystore.
                        log::warn!("Saved pairing could not be decrypted ({e}); pairing again is required");
                        let _ = fs::remove_file(&self.path);
                        None
                    }
                },
                Err(_) => self.migrate_legacy(),
            }
        }
        #[cfg(not(target_os = "android"))]
        {
            fs::read(&self.path).ok()
        }
    }

    pub fn save(&self, data: &[u8]) -> Result<(), &'static str> {
        #[cfg(target_os = "android")]
        let data = &keystore::seal(&self.vm, data).map_err(|e| {
            log::error!("Encrypting pairing failed: {e}");
            "Cannot encrypt pairing"
        })?;
        write_private(&self.path, data)?;
        if let Some(legacy) = &self.legacy { let _ = fs::remove_file(legacy); }
        Ok(())
    }

    pub fn forget(&self) {
        let _ = fs::remove_file(&self.path);
        if let Some(legacy) = &self.legacy { let _ = fs::remove_file(legacy); }
    }

    #[cfg(target_os = "android")]
    fn migrate_legacy(&self) -> Option<Vec<u8>> {
        let legacy = self.legacy.as_ref()?;
        let plain = fs::read(legacy).ok()?;
        match self.save(&plain) {
            Ok(()) => log::info!("Moved saved pairing to encrypted storage"),
            // Keep the old file so the user is not unpaired; retried on next launch.
            Err(_) => log::warn!("Could not move saved pairing to encrypted storage yet"),
        }
        Some(plain)
    }
}

/// Atomically write `data` to `path`, readable only by this user/app.
fn write_private(path: &Path, data: &[u8]) -> Result<(), &'static str> {
    if let Some(parent) = path.parent() { fs::create_dir_all(parent).map_err(|_| "Cannot create settings directory")?; }
    let tmp = path.with_extension("tmp");
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    { use std::os::unix::fs::OpenOptionsExt; opts.mode(0o600); }
    let mut file = opts.open(&tmp).map_err(|_| "Cannot save pairing")?;
    file.write_all(data).map_err(|_| "Cannot save pairing")?;
    file.sync_all().map_err(|_| "Cannot sync pairing")?;
    fs::rename(&tmp, path).map_err(|_| "Cannot store pairing")?;
    Ok(())
}

#[cfg(target_os = "android")]
impl SessionStore {
    /// Encrypted store in the app's `no_backup` folder. Returns `None` (pairing is then
    /// kept for this run only) if the JVM cannot be reached.
    pub fn android(app: &slint::android::AndroidApp) -> Option<Self> {
        // SAFETY: android-activity hands out the process's valid JavaVM pointer.
        let vm = unsafe { jni::JavaVM::from_raw(app.vm_as_ptr().cast()) }.ok()?;
        let files = app.internal_data_path();
        let dir = no_backup_dir(&vm, app)
            .or_else(|| files.as_ref()?.parent().map(|p| p.join("no_backup")))?;
        Some(Self {
            path: dir.join("remora-session.bin"),
            legacy: files.map(|p| p.join("remora-session.json")),
            vm,
        })
    }
}

/// `Context.getNoBackupFilesDir()`, which also creates the folder.
#[cfg(target_os = "android")]
fn no_backup_dir(vm: &jni::JavaVM, app: &slint::android::AndroidApp) -> Option<PathBuf> {
    use jni::objects::{JObject, JString};
    let mut env = vm.attach_current_thread().ok()?;
    // SAFETY: a global reference to the NativeActivity, valid for the app's lifetime; not deleted here.
    let activity = unsafe { JObject::from_raw(app.activity_as_ptr().cast()) };
    let result = (|| -> jni::errors::Result<String> {
        let file = env.call_method(&activity, "getNoBackupFilesDir", "()Ljava/io/File;", &[])?.l()?;
        let path = env.call_method(&file, "getAbsolutePath", "()Ljava/lang/String;", &[])?.l()?;
        Ok(env.get_string(&JString::from(path))?.into())
    })();
    if env.exception_check().unwrap_or(false) { let _ = env.exception_clear(); }
    result.ok().map(PathBuf::from)
}

#[cfg(target_os = "android")]
mod keystore {
    //! AES-256-GCM via the Android Keystore through JNI (framework classes only, no Java code).
    //! Sealed format: [version=1][iv length][iv][ciphertext + 16-byte GCM tag].
    use jni::{JNIEnv, JavaVM, objects::{JByteArray, JObject, JValue}};

    const PROVIDER: &str = "AndroidKeyStore";
    const ALIAS: &str = "remora-session-v1";
    const TRANSFORMATION: &str = "AES/GCM/NoPadding";
    const FORMAT_VERSION: u8 = 1;
    const ENCRYPT_MODE: i32 = 1; // javax.crypto.Cipher.ENCRYPT_MODE
    const DECRYPT_MODE: i32 = 2; // javax.crypto.Cipher.DECRYPT_MODE
    const PURPOSE_ENCRYPT_DECRYPT: i32 = 1 | 2; // KeyProperties.PURPOSE_ENCRYPT | PURPOSE_DECRYPT
    const BUILDER: &str = "android/security/keystore/KeyGenParameterSpec$Builder";
    const BUILDER_RET: &str = "Landroid/security/keystore/KeyGenParameterSpec$Builder;";

    pub fn seal(vm: &JavaVM, plain: &[u8]) -> Result<Vec<u8>, &'static str> {
        with_env(vm, |env| {
            let key = secret_key(env)?;
            let cipher = cipher(env)?;
            // The Keystore picks a fresh random IV; supplying our own is refused.
            env.call_method(&cipher, "init", "(ILjava/security/Key;)V", &[JValue::Int(ENCRYPT_MODE), (&key).into()])?;
            let iv = env.call_method(&cipher, "getIV", "()[B", &[])?.l()?;
            let iv = bytes(env, iv)?;
            let input = env.byte_array_from_slice(plain)?;
            let sealed = env.call_method(&cipher, "doFinal", "([B)[B", &[(&input).into()])?.l()?;
            let sealed = bytes(env, sealed)?;
            let mut out = Vec::with_capacity(2 + iv.len() + sealed.len());
            out.push(FORMAT_VERSION);
            out.push(iv.len() as u8);
            out.extend_from_slice(&iv);
            out.extend_from_slice(&sealed);
            Ok(out)
        })
        .ok_or("Keystore encryption failed")
    }

    pub fn open(vm: &JavaVM, sealed: &[u8]) -> Result<Vec<u8>, &'static str> {
        let [FORMAT_VERSION, iv_len, rest @ ..] = sealed else { return Err("unknown format") };
        let iv_len = *iv_len as usize;
        if iv_len == 0 || rest.len() <= iv_len { return Err("truncated file"); }
        let (iv, body) = rest.split_at(iv_len);
        with_env(vm, |env| {
            let alias = env.new_string(ALIAS)?;
            let store = keystore(env)?;
            if !env.call_method(&store, "containsAlias", "(Ljava/lang/String;)Z", &[(&alias).into()])?.z()? {
                return Err(jni::errors::Error::NullPtr("key missing"));
            }
            let key = secret_key(env)?;
            let iv = env.byte_array_from_slice(iv)?;
            let spec = env.new_object("javax/crypto/spec/GCMParameterSpec", "(I[B)V", &[JValue::Int(128), (&iv).into()])?;
            let cipher = cipher(env)?;
            env.call_method(&cipher, "init", "(ILjava/security/Key;Ljava/security/spec/AlgorithmParameterSpec;)V",
                &[JValue::Int(DECRYPT_MODE), (&key).into(), (&spec).into()])?;
            let input = env.byte_array_from_slice(body)?;
            let plain = env.call_method(&cipher, "doFinal", "([B)[B", &[(&input).into()])?.l()?;
            bytes(env, plain)
        })
        .ok_or("Keystore decryption failed")
    }

    /// Run `f` on an attached JNI env with its own local-reference frame; any Java
    /// exception is cleared (never logged, it could echo data) and reported as `None`.
    fn with_env<T>(vm: &JavaVM, f: impl FnOnce(&mut JNIEnv) -> jni::errors::Result<T>) -> Option<T> {
        let mut env = vm.attach_current_thread().ok()?;
        let result = env.with_local_frame(32, f);
        if env.exception_check().unwrap_or(false) { let _ = env.exception_clear(); }
        result.ok()
    }

    fn keystore<'l>(env: &mut JNIEnv<'l>) -> jni::errors::Result<JObject<'l>> {
        let provider = env.new_string(PROVIDER)?;
        let store = env.call_static_method("java/security/KeyStore", "getInstance",
            "(Ljava/lang/String;)Ljava/security/KeyStore;", &[(&provider).into()])?.l()?;
        env.call_method(&store, "load", "(Ljava/security/KeyStore$LoadStoreParameter;)V", &[(&JObject::null()).into()])?;
        Ok(store)
    }

    /// The app's Keystore key, generated on first use. It is non-exportable and is not
    /// included in backups, so only this install on this device can decrypt the session.
    fn secret_key<'l>(env: &mut JNIEnv<'l>) -> jni::errors::Result<JObject<'l>> {
        let store = keystore(env)?;
        let alias = env.new_string(ALIAS)?;
        let key = env.call_method(&store, "getKey", "(Ljava/lang/String;[C)Ljava/security/Key;",
            &[(&alias).into(), (&JObject::null()).into()])?.l()?;
        if !key.is_null() { return Ok(key); }

        let builder = env.new_object(BUILDER, "(Ljava/lang/String;I)V", &[(&alias).into(), JValue::Int(PURPOSE_ENCRYPT_DECRYPT)])?;
        let modes = string_array(env, "GCM")?;
        env.call_method(&builder, "setBlockModes", format!("([Ljava/lang/String;){BUILDER_RET}"), &[(&modes).into()])?;
        let paddings = string_array(env, "NoPadding")?;
        env.call_method(&builder, "setEncryptionPaddings", format!("([Ljava/lang/String;){BUILDER_RET}"), &[(&paddings).into()])?;
        env.call_method(&builder, "setKeySize", format!("(I){BUILDER_RET}"), &[JValue::Int(256)])?;
        let spec = env.call_method(&builder, "build", "()Landroid/security/keystore/KeyGenParameterSpec;", &[])?.l()?;

        let algorithm = env.new_string("AES")?;
        let provider = env.new_string(PROVIDER)?;
        let generator = env.call_static_method("javax/crypto/KeyGenerator", "getInstance",
            "(Ljava/lang/String;Ljava/lang/String;)Ljavax/crypto/KeyGenerator;", &[(&algorithm).into(), (&provider).into()])?.l()?;
        env.call_method(&generator, "init", "(Ljava/security/spec/AlgorithmParameterSpec;)V", &[(&spec).into()])?;
        env.call_method(&generator, "generateKey", "()Ljavax/crypto/SecretKey;", &[])?.l()
    }

    fn cipher<'l>(env: &mut JNIEnv<'l>) -> jni::errors::Result<JObject<'l>> {
        let name = env.new_string(TRANSFORMATION)?;
        env.call_static_method("javax/crypto/Cipher", "getInstance",
            "(Ljava/lang/String;)Ljavax/crypto/Cipher;", &[(&name).into()])?.l()
    }

    fn string_array<'l>(env: &mut JNIEnv<'l>, value: &str) -> jni::errors::Result<JObject<'l>> {
        let value = env.new_string(value)?;
        Ok(env.new_object_array(1, "java/lang/String", &value)?.into())
    }

    fn bytes(env: &mut JNIEnv, array: JObject) -> jni::errors::Result<Vec<u8>> {
        if array.is_null() { return Err(jni::errors::Error::NullPtr("byte array")); }
        env.convert_byte_array(JByteArray::from(array))
    }
}

#[cfg(all(test, not(target_os = "android")))]
mod tests {
    use super::*;

    #[test]
    fn plain_store_round_trips_privately() {
        let dir = std::env::temp_dir().join(format!("remora-store-{}", std::process::id()));
        let store = SessionStore::plain(dir.join("nested/session.json"));
        assert_eq!(store.load(), None);
        store.save(b"{\"token\":\"x\"}").unwrap();
        assert_eq!(store.load().as_deref(), Some(&b"{\"token\":\"x\"}"[..]));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = fs::metadata(dir.join("nested/session.json")).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        store.forget();
        assert_eq!(store.load(), None);
        let _ = fs::remove_dir_all(dir);
    }
}
