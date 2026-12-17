//! Remora — native Rust/Slint Android client for the existing Remora-pi server.
mod remote;
mod storage;

slint::include_modules!();

fn run_ui(storage: Option<storage::SessionStore>) -> Result<(), slint::PlatformError> {
    let ui = MainWindow::new()?;
    remote::attach(&ui, storage);
    ui.run()
}

/// Desktop preview entry point.
#[cfg(not(target_os = "android"))]
pub fn main() {
    // Desktop preview: avoid storing any credentials if HOME is unset.
    let storage = std::env::var_os("HOME").map(|home| {
        storage::SessionStore::plain(std::path::PathBuf::from(home).join(".config/remora/session.json"))
    });
    run_ui(storage).expect("Remora UI failed");
}

#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub fn android_main(android_app: slint::android::AndroidApp) {
    // Capture early startup failures so they can be diagnosed via ADB logcat.
    // Do not log pairing tokens, typed text, or the contents of network messages.
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("Remora"),
    );
    std::panic::set_hook(Box::new(|panic| {
        log::error!("Native panic: {panic}");
    }));
    log::info!("Entering Remora native activity");

    // Keystore-encrypted, in the app-private no_backup folder (see storage.rs).
    let storage = storage::SessionStore::android(&android_app);
    if storage.is_some() {
        log::info!("Encrypted session storage initialised");
    } else {
        log::warn!("Session storage unavailable; pairing will not be remembered");
    }

    if let Err(error) = slint::android::init(android_app) {
        log::error!("Slint backend failed to initialise: {error}");
        return;
    }
    log::info!("Slint backend initialised");

    if let Err(error) = run_ui(storage) {
        log::error!("Remora UI failed: {error}");
    } else {
        log::info!("Remora UI event loop ended");
    }
}
