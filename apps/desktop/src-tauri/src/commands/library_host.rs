//! Settings › Devices: the library host's switch, status and paired devices.
//! Status changes also arrive as [`STATUS_EVENT`](crate::library_host::STATUS_EVENT).
//!
//! In a build without devices ([`devices_available`](library_host::devices_available))
//! every command but [`get_devices_available`] refuses with
//! [`HostError::Disabled`].

use crate::commands::library::DbState;
use crate::library_host::downloads::{
    device_downloads, read_catalog, CatalogTrack, DeviceDownloads, DownloadsEdit, DownloadsQuery,
};
use crate::library_host::{
    self, ConfirmBridge, ConnectedDevices, HostError, HostStatus, PairedDeviceInfo,
    PairingInviteInfo,
};
use crate::settings;
use tauri::{AppHandle, Manager, State};

/// Whether to show Settings › Devices. The one devices command that never
/// refuses.
#[tauri::command]
pub fn get_devices_available(app: AppHandle) -> bool {
    library_host::is_available(&app)
}

#[tauri::command]
pub fn get_library_host_status(app: AppHandle) -> Result<HostStatus, HostError> {
    Ok(library_host::host(&app)?.status())
}

/// Saves the switch, then starts or stops the host to match. A build without
/// devices refuses before saving.
#[tauri::command]
pub async fn set_library_host_enabled(
    app: AppHandle,
    enabled: bool,
) -> Result<HostStatus, HostError> {
    let host = library_host::host(&app)?;
    let mut stored = settings::read_settings(&app);
    stored.library_host.enabled = enabled;
    settings::write_settings(&app, &stored).map_err(|message| HostError::Other { message })?;
    Ok(host.apply().await)
}

#[tauri::command]
pub async fn list_paired_devices(app: AppHandle) -> Result<Vec<PairedDeviceInfo>, HostError> {
    library_host::host(&app)?.list_devices().await
}

/// The paired devices connected right now. Changes follow on
/// [`PRESENCE_EVENT`](crate::library_host::PRESENCE_EVENT).
#[tauri::command]
pub async fn get_connected_devices(app: AppHandle) -> Result<ConnectedDevices, HostError> {
    Ok(library_host::host(&app)?.connected_devices().await)
}

/// `false` when the device was already gone.
#[tauri::command]
pub async fn revoke_paired_device(app: AppHandle, device_id: String) -> Result<bool, HostError> {
    library_host::host(&app)?.revoke_device(device_id).await
}

/// Connect a device: opens the pairing window and returns its invite, secret
/// included, to the dialog alone. Window changes follow on
/// [`PAIRING_EVENT`](crate::library_host::PAIRING_EVENT).
#[tauri::command]
pub async fn open_pairing_window(app: AppHandle) -> Result<PairingInviteInfo, HostError> {
    library_host::host(&app)?.open_pairing().await
}

/// Closes the window the dialog opened as `generation`; a later one is left
/// open.
#[tauri::command]
pub fn close_pairing_window(app: AppHandle, generation: u64) -> Result<bool, HostError> {
    Ok(library_host::host(&app)?.close_pairing(generation))
}

/// The user's answer to "Pair <name>?". `false` for a request that is no
/// longer waiting.
#[tauri::command]
pub fn answer_pairing_request(
    app: AppHandle,
    confirm: State<'_, ConfirmBridge>,
    id: u64,
    approved: bool,
) -> Result<bool, HostError> {
    library_host::host(&app)?;
    Ok(confirm.answer(id, approved))
}

/// Pages of a device's tracks with their download status, and the totals
/// its page shows. `None` for a device that isn't paired. Changes follow on
/// [`DOWNLOADS_EVENT`](crate::library_host::DOWNLOADS_EVENT).
#[tauri::command]
pub async fn get_device_downloads(
    app: AppHandle,
    device_id: String,
    query: DownloadsQuery,
) -> Result<Option<DeviceDownloads>, HostError> {
    let Some((plan, held)) = library_host::host(&app)?.download_state(device_id).await? else {
        return Ok(None);
    };
    tauri::async_runtime::spawn_blocking(move || {
        let catalog = catalog(&app)?;
        Ok(Some(device_downloads(&catalog, &plan, &held, &query)))
    })
    .await
    .map_err(|e| HostError::Other {
        message: e.to_string(),
    })?
}

/// An edit from a device's page: send or remove tracks, or flip its
/// auto-download switch. `false` for a device that isn't paired.
#[tauri::command]
pub async fn edit_device_downloads(
    app: AppHandle,
    device_id: String,
    edit: DownloadsEdit,
) -> Result<bool, HostError> {
    library_host::host(&app)?
        .edit_downloads(device_id, vec![edit.into_plan_edit()])
        .await
}

/// Switches a device's auto-download on for tracks added from now on,
/// leaving the rest of the library off it. `false` for a device that isn't
/// paired.
#[tauri::command]
pub async fn auto_download_new_tracks(
    app: AppHandle,
    device_id: String,
) -> Result<bool, HostError> {
    let host = library_host::host(&app)?;
    let Some((plan, _)) = host.download_state(device_id.clone()).await? else {
        return Ok(false);
    };
    let reader = app.clone();
    // Stamped when the store applies them.
    let edits =
        tauri::async_runtime::spawn_blocking(move || {
            Ok::<_, HostError>(plan.switch_on_for_new_tracks(
                catalog(&reader)?.iter().map(|track| track.id.as_str()),
                0,
            ))
        })
        .await
        .map_err(|e| HostError::Other {
            message: e.to_string(),
        })??;
    host.edit_downloads(device_id, edits).await
}

/// Every track in the library.
fn catalog(app: &AppHandle) -> Result<Vec<CatalogTrack>, HostError> {
    let db = app.state::<DbState>();
    let conn = db.0.lock().map_err(|_| HostError::Other {
        message: "the library database is unavailable".into(),
    })?;
    read_catalog(&conn).map_err(|e| HostError::Other {
        message: e.to_string(),
    })
}
