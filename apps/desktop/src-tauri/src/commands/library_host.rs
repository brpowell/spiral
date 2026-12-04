//! Settings › Devices: the library host's switch, status and paired devices.
//! Status changes also arrive as [`STATUS_EVENT`](crate::library_host::STATUS_EVENT).
//!
//! In a build without devices ([`devices_available`](library_host::devices_available))
//! every command but [`get_devices_available`] refuses with
//! [`HostError::Disabled`].

use crate::library_host::{
    self, ConfirmBridge, ConnectedDevices, HostError, HostStatus, PairedDeviceInfo,
    PairingInviteInfo,
};
use crate::settings;
use tauri::{AppHandle, State};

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
