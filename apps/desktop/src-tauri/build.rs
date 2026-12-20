fn main() {
    #[cfg(target_os = "macos")]
    {
        println!("cargo:rustc-link-lib=framework=DiscRecording");
        println!("cargo:rustc-link-lib=framework=CoreFoundation");
    }

    // Dev loads builtin packs from CARGO_MANIFEST_DIR (packs::paths). Skip
    // copying `bundle.resources` so tauri-build does not emit
    // cargo:rerun-if-changed for every file under packs/builtin — otherwise
    // editing a skin CSS/JSON forces a full Rust rebuild.
    if tauri_build::is_dev() && std::env::var_os("TAURI_CONFIG").is_none() {
        std::env::set_var("TAURI_CONFIG", r#"{"bundle":{"resources":[]}}"#);
    }

    // tauri-build puts its manifest (Common Controls v6, which Tauri's
    // dialogs need) in the app binary only, so on Windows a test binary of
    // this crate loads Common Controls v5 and dies before main
    // (STATUS_ENTRYPOINT_NOT_FOUND). The linker gives every binary the same
    // dependency instead, tests included; tauri-build's copy is left out so
    // the app doesn't carry two manifests.
    let windows_msvc = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc");
    if windows_msvc {
        println!("cargo:rustc-link-arg=/MANIFEST:EMBED");
        println!(
            "cargo:rustc-link-arg=/MANIFESTDEPENDENCY:type='win32' \
             name='Microsoft.Windows.Common-Controls' version='6.0.0.0' \
             processorArchitecture='*' publicKeyToken='6595b64144ccf1df' language='*'"
        );
        let windows = tauri_build::WindowsAttributes::new_without_app_manifest();
        tauri_build::try_build(tauri_build::Attributes::new().windows_attributes(windows))
            .expect("failed to run tauri-build");
    } else {
        tauri_build::build()
    }
}
