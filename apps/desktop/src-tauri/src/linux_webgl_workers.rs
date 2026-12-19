//! Turn on WebGL for `OffscreenCanvas` in WebKitGTK webviews.
//!
//! Pack visualizers render in a worker on a transferred `OffscreenCanvas`.
//! WebKitGTK ships the stable `AllowWebGLInWorkers` feature switched off, so
//! `getContext("webgl2")` there returns null and WebGL visualizers (Dream Cube)
//! draw nothing. Safari enables it, so macOS never hit this.
//!
//! From WebKitGTK 2.54 that feature alone is not enough: worker contexts are
//! only created when WebGL runs in the GPU process (`UseGPUProcessForWebGL`,
//! off by default). Without it, every worker `getContext` returns null, on any
//! driver, and visualizer previews and WebGL visualizers stay blank.
//!
//! WebKitGTK reads these features when it launches a webview's web process,
//! which wry does inside window creation, before any hook runs; enabling them
//! later, even before the next navigation, changes nothing. So the first time
//! a webview's page starts loading, the features are switched on and, if that
//! changed any, its web process is restarted on the same URL. Nothing has run
//! in the page yet, and each webview restarts at most once.
//!
//! The feature API arrived in WebKitGTK 2.42, newer than the `webkit2gtk`
//! bindings, so the functions are looked up at runtime: an older WebKitGTK
//! still starts, and WebGL visualizers stay blank there as before. A feature
//! this WebKitGTK does not list is skipped.

use std::ffi::{c_char, c_int, c_void, CStr};
use std::sync::OnceLock;

const WEBGL_IN_WORKERS: &CStr = c"AllowWebGLInWorkers";
const GPU_PROCESS_WEBGL: &CStr = c"UseGPUProcessForWebGL";

/// Every feature worker WebGL needs, enabled together.
const FEATURES: [&CStr; 2] = [WEBGL_IN_WORKERS, GPU_PROCESS_WEBGL];

struct FeatureApi {
    get_all_features: unsafe extern "C" fn() -> *mut c_void,
    list_get_length: unsafe extern "C" fn(*mut c_void) -> usize,
    list_get: unsafe extern "C" fn(*mut c_void, usize) -> *mut c_void,
    list_unref: unsafe extern "C" fn(*mut c_void),
    feature_get_identifier: unsafe extern "C" fn(*mut c_void) -> *const c_char,
    set_feature_enabled: unsafe extern "C" fn(*mut c_void, *mut c_void, c_int),
    get_feature_enabled: unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int,
}

fn feature_api() -> Option<&'static FeatureApi> {
    static API: OnceLock<Option<FeatureApi>> = OnceLock::new();
    API.get_or_init(|| {
        // SAFETY: each field's type is the documented WebKitGTK 2.42 signature.
        unsafe {
            Some(FeatureApi {
                get_all_features: sym(c"webkit_settings_get_all_features")?,
                list_get_length: sym(c"webkit_feature_list_get_length")?,
                list_get: sym(c"webkit_feature_list_get")?,
                list_unref: sym(c"webkit_feature_list_unref")?,
                feature_get_identifier: sym(c"webkit_feature_get_identifier")?,
                set_feature_enabled: sym(c"webkit_settings_set_feature_enabled")?,
                get_feature_enabled: sym(c"webkit_settings_get_feature_enabled")?,
            })
        }
    })
    .as_ref()
}

/// Look up a loaded C function as `F`.
///
/// # Safety
/// `F` must be the `extern "C" fn` type matching the symbol's signature.
unsafe fn sym<F: Copy>(name: &CStr) -> Option<F> {
    const { assert!(size_of::<F>() == size_of::<*mut c_void>()) };
    let ptr = libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr());
    (!ptr.is_null()).then(|| std::mem::transmute_copy::<*mut c_void, F>(&ptr))
}

/// Run `f` with the feature named `id`, if this WebKitGTK has it.
fn with_feature<T>(api: &FeatureApi, id: &CStr, f: impl FnOnce(*mut c_void) -> T) -> Option<T> {
    // SAFETY: the list is owned here and unreffed after use; features it
    // returns stay valid while the list is alive.
    unsafe {
        let list = (api.get_all_features)();
        if list.is_null() {
            return None;
        }
        let found = (0..(api.list_get_length)(list))
            .map(|i| (api.list_get)(list, i))
            .find(|&feature| {
                let name = (api.feature_get_identifier)(feature);
                !name.is_null() && CStr::from_ptr(name) == id
            });
        let result = found.map(f);
        (api.list_unref)(list);
        result
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Enabled {
    /// This WebKitGTK has the feature API and `AllowWebGLInWorkers`, without
    /// which worker WebGL cannot work at all.
    supported: bool,
    /// At least one feature was off before this call.
    changed: bool,
}

/// Enable each of `FEATURES` this WebKitGTK has on a `WebKitSettings*`.
fn enable_on_settings(settings: *mut c_void) -> Enabled {
    let Some(api) = feature_api() else {
        return Enabled {
            supported: false,
            changed: false,
        };
    };
    let mut supported = false;
    let mut changed = false;
    for id in FEATURES {
        // SAFETY: `settings` is a live WebKitSettings*; `feature` comes from the list.
        let was_off = with_feature(api, id, |feature| unsafe {
            let was_off = (api.get_feature_enabled)(settings, feature) == 0;
            if was_off {
                (api.set_feature_enabled)(settings, feature, 1);
            }
            was_off
        });
        changed |= was_off == Some(true);
        if id == WEBGL_IN_WORKERS {
            supported = was_off.is_some();
        }
    }
    Enabled { supported, changed }
}

/// Call for each webview when its page starts loading (`url`), before
/// visualizer workers are created.
pub fn enable(webview: &tauri::Webview, url: &tauri::Url) {
    let url = url.to_string();
    let _ = webview.with_webview(move |platform| {
        use webkit2gtk::glib::object::ObjectType;
        use webkit2gtk::WebViewExt;
        let view = platform.inner();
        let Some(settings) = view.settings() else {
            return;
        };
        let enabled = enable_on_settings(settings.as_ptr().cast());
        if !enabled.supported {
            static WARNED: std::sync::Once = std::sync::Once::new();
            WARNED.call_once(|| {
                eprintln!("WebKitGTK lacks AllowWebGLInWorkers; WebGL visualizers stay blank")
            });
        }
        if enabled.changed {
            // The running web process kept the old features; start a new one.
            view.terminate_web_process();
            view.load_uri(&url);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn webkitgtk_has_the_feature() {
        let api = feature_api().expect("WebKitGTK >= 2.42 feature API");
        for id in FEATURES {
            assert_eq!(with_feature(api, id, |_| ()), Some(()), "{id:?}");
        }
    }

    #[test]
    fn enables_webgl_in_workers_on_settings() {
        // A WebKitSettings reads GTK font settings, which abort without a
        // display (headless CI). The feature lookup above still runs there.
        if std::env::var_os("WAYLAND_DISPLAY").is_none() && std::env::var_os("DISPLAY").is_none() {
            eprintln!("skipped: no display for WebKitSettings");
            return;
        }
        // The C constructor, not `Settings::new()`, which also demands GTK be
        // initialized on the test thread.
        // SAFETY: returns a new owned WebKitSettings*, released at the end.
        let ptr: *mut c_void = unsafe { webkit2gtk::ffi::webkit_settings_new() }.cast();
        let api = feature_api().expect("WebKitGTK >= 2.42 feature API");
        // SAFETY: live settings and a feature from the list.
        let enabled = |api: &FeatureApi, id: &CStr| {
            with_feature(api, id, |f| unsafe {
                (api.get_feature_enabled)(ptr, f) != 0
            })
            .unwrap_or_else(|| panic!("{id:?} feature"))
        };
        for id in FEATURES {
            assert!(!enabled(api, id), "{id:?} off by default in WebKitGTK");
        }
        assert_eq!(
            enable_on_settings(ptr),
            Enabled {
                supported: true,
                changed: true
            }
        );
        for id in FEATURES {
            assert!(enabled(api, id), "{id:?} enabled");
        }
        // Already on: nothing to restart.
        assert_eq!(
            enable_on_settings(ptr),
            Enabled {
                supported: true,
                changed: false
            }
        );
        // SAFETY: drops the reference returned by webkit_settings_new.
        unsafe { webkit2gtk::glib::gobject_ffi::g_object_unref(ptr.cast()) };
    }
}
