//! Settings › Devices: the library host's switch, status and paired devices.
//! Status changes also arrive as [`STATUS_EVENT`](crate::library_host::STATUS_EVENT).

use crate::library_host::{self, HostError, HostStatus, PairedDeviceInfo};
use crate::settings;
use tauri::AppHandle;

#[tauri::command]
pub fn get_library_host_status(app: AppHandle) -> HostStatus {
    library_host::host(&app).status()
}

/// Saves the switch, then starts or stops the host to match.
#[tauri::command]
pub async fn set_library_host_enabled(app: AppHandle, enabled: bool) -> Result<HostStatus, String> {
    let mut stored = settings::read_settings(&app);
    stored.library_host.enabled = enabled;
    settings::write_settings(&app, &stored)?;
    Ok(library_host::host(&app).apply().await)
}

#[tauri::command]
pub async fn list_paired_devices(app: AppHandle) -> Result<Vec<PairedDeviceInfo>, HostError> {
    library_host::host(&app).list_devices().await
}

/// `false` when the device was already gone.
#[tauri::command]
pub async fn revoke_paired_device(app: AppHandle, device_id: String) -> Result<bool, HostError> {
    library_host::host(&app).revoke_device(device_id).await
}
