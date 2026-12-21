//! In-process DiscRecording (DRDevice) access via objc2.
#![cfg(target_os = "macos")]
#![allow(non_snake_case)]

#[path = "cd_text.rs"]
mod cd_text;

pub use cd_text::{read_cdtext, CdTextData};

use super::disc_state::{blank_disc, BlankDisc, DiscContents, RecordableInfo, RecordingStatus};
use super::disc_toc;

use objc2::exception::catch;
use objc2::rc::{autoreleasepool, Retained};
use objc2::runtime::AnyObject;
use objc2::{extern_class, extern_methods};
use objc2_foundation::{NSArray, NSDictionary, NSNumber, NSObject, NSString};
use std::collections::HashMap;
use std::panic::AssertUnwindSafe;

extern_class!(
    #[unsafe(super(NSObject))]
    #[name = "DRDevice"]
    pub struct DRDevice;
);

impl DRDevice {
    extern_methods!(
        #[unsafe(method(devices))]
        pub fn devices() -> Retained<NSArray<DRDevice>>;

        #[unsafe(method(isValid))]
        pub fn isValid(&self) -> bool;

        #[unsafe(method(displayName))]
        pub fn displayName(&self) -> Retained<NSString>;

        #[unsafe(method(status))]
        pub fn status(&self) -> Retained<NSDictionary>;

        #[unsafe(method(mediaIsPresent))]
        pub fn mediaIsPresent(&self) -> bool;

        #[unsafe(method(mediaIsTransitioning))]
        pub fn mediaIsTransitioning(&self) -> bool;

        #[unsafe(method(mediaType))]
        pub fn mediaType(&self) -> Option<Retained<NSString>>;

        #[unsafe(method(ejectMedia))]
        pub fn ejectMedia(&self) -> bool;

        #[unsafe(method(bsdName))]
        pub fn bsdName(&self) -> Option<Retained<NSString>>;
    );
}

extern_class!(
    #[unsafe(super(NSObject))]
    #[name = "DRTrack"]
    pub struct DRTrack;
);

impl DRTrack {
    extern_methods!(
        #[unsafe(method(properties))]
        pub fn properties(&self) -> Retained<NSDictionary>;
    );
}

extern_class!(
    #[unsafe(super(NSNumber))]
    #[name = "DRMSF"]
    pub struct DRMSF;
);

impl DRMSF {
    extern_methods!(
        #[unsafe(method(sectors))]
        pub fn sectors(&self) -> u32;
    );
}

#[link(name = "DiscRecording", kind = "framework")]
extern "C" {
    static DRDeviceTrackRefsKey: *mut AnyObject;
    static DRDeviceTrackInfoKey: *mut AnyObject;
    static DRDeviceMediaInfoKey: *mut AnyObject;
    static DRDeviceMediaClassKey: *mut AnyObject;
    static DRDeviceMediaTypeKey: *mut AnyObject;
    static DRDeviceMediaTrackCountKey: *mut AnyObject;
    static DRDeviceMediaSessionCountKey: *mut AnyObject;
    static DRDeviceMediaIsBlankKey: *mut AnyObject;
    static DRDeviceMediaIsAppendableKey: *mut AnyObject;
    static DRDeviceMediaIsErasableKey: *mut AnyObject;
    static DRDeviceMediaFreeSpaceKey: *mut AnyObject;
    static DRTrackIsEmptyKey: *mut AnyObject;
    static DRTrackNumberKey: *mut AnyObject;
    static DRTrackLengthKey: *mut AnyObject;
    static DRTrackModeKey: *mut AnyObject;
    static DRSessionNumberKey: *mut AnyObject;
}

fn ns_key(ptr: *mut AnyObject) -> &'static NSString {
    unsafe { &*ptr.cast() }
}

/// DiscRecording throws NSExceptions on concurrent access and some error paths.
fn catch_dr<T>(label: &str, f: impl FnOnce() -> T) -> Option<T> {
    match catch(AssertUnwindSafe(f)) {
        Ok(value) => Some(value),
        Err(Some(exception)) => {
            eprintln!("DiscRecording {label} exception: {exception}");
            None
        }
        Err(None) => {
            eprintln!("DiscRecording {label} exception: (nil)");
            None
        }
    }
}

fn ns_string(obj: &AnyObject) -> Option<String> {
    obj.downcast_ref::<NSString>().map(|s| s.to_string())
}

fn ns_u32(obj: &AnyObject) -> Option<u32> {
    obj.downcast_ref::<NSNumber>().map(|n| n.as_u32())
}

unsafe fn dict_string(dict: &NSDictionary, key: *mut AnyObject) -> Option<String> {
    dict.objectForKey(ns_key(key))
        .and_then(|obj| ns_string(&obj))
}

unsafe fn dict_u32(dict: &NSDictionary, key: *mut AnyObject) -> Option<u32> {
    dict.objectForKey(ns_key(key)).and_then(|obj| ns_u32(&obj))
}

unsafe fn dict_bool(dict: &NSDictionary, key: *mut AnyObject) -> Option<bool> {
    dict.objectForKey(ns_key(key))
        .and_then(|obj| obj.downcast_ref::<NSNumber>().map(|n| n.as_bool()))
}

fn is_cd_media_class(value: &str) -> bool {
    value == "CD" || value == "DRDeviceMediaClassCD" || value.ends_with("MediaClassCD")
}

fn is_audio_cd_media_type(value: &str) -> bool {
    value == "Audio CD"
        || value == "CD-DA"
        || value == "CD-ROM"
        || value == "DRDeviceMediaTypeCDROM"
        || value.contains("CDROM")
}

/// Sector count of a `DRMSF` (or a plain block-count `NSNumber`).
fn msf_sectors(obj: &AnyObject) -> Option<u32> {
    if let Some(msf) = obj.downcast_ref::<DRMSF>() {
        return Some(msf.sectors());
    }
    obj.downcast_ref::<NSNumber>().map(|blocks| blocks.as_u32())
}

fn track_length_seconds(length_obj: &AnyObject) -> Option<f64> {
    msf_sectors(length_obj).map(sectors_to_seconds)
}

fn sectors_to_seconds(sectors: u32) -> f64 {
    f64::from(sectors) / 75.0
}

fn device_bsd_name(device: &DRDevice) -> Option<String> {
    device.bsdName().map(|name| name.to_string())
}

/// 1-based `drutil -drive` index for the device matching `drive_id`.
pub fn drutil_drive_number(drive_id: &str) -> Option<String> {
    catch_dr("drutil_drive_number", || {
        autoreleasepool(|_| {
            let devices = DRDevice::devices();
            for (index, device) in devices.iter().enumerate() {
                if !device.isValid() {
                    continue;
                }
                if device_bsd_name(&device).as_deref() == Some(drive_id) {
                    return Some((index + 1).to_string());
                }
            }
            None
        })
    })
    .flatten()
}

pub fn list_devices() -> Vec<(String, String)> {
    catch_dr("list_devices", || {
        autoreleasepool(|_| {
            let devices = DRDevice::devices();
            devices
                .iter()
                .filter_map(|device| {
                    if !device.isValid() {
                        return None;
                    }
                    let id = device_bsd_name(&device)?;
                    let name = device.displayName().to_string();
                    Some((id, name))
                })
                .collect()
        })
    })
    .unwrap_or_default()
}

fn device_for_id(drive_id: &str) -> Option<Retained<DRDevice>> {
    catch_dr("device_for_id", || {
        autoreleasepool(|_| {
            let devices = DRDevice::devices();
            for device in devices.iter() {
                if !device.isValid() {
                    continue;
                }
                if device_bsd_name(&device).as_deref() == Some(drive_id) {
                    return Some(device);
                }
            }
            None
        })
    })
    .flatten()
}

/// Cheap check: drive still appears in DiscRecording's device list (no media I/O).
pub fn device_exists(drive_id: &str) -> bool {
    device_for_id(drive_id).is_some()
}

/// Whether the drive holds a disc we show: an audio CD or a blank CD.
pub fn probe_presence(drive_id: &str) -> Option<bool> {
    catch_dr("probe_presence", || {
        let device = device_for_id(drive_id)?;
        autoreleasepool(|_| Some(blank_cd(&device).is_some() || drive_has_audio_cd(&device)))
    })
    .flatten()
}

pub fn eject(drive_id: &str) -> bool {
    catch_dr("eject", || {
        let Some(device) = device_for_id(drive_id) else {
            return false;
        };
        autoreleasepool(|_| device.ejectMedia())
    })
    .unwrap_or(false)
}

/// Read the disc: a blank CD, or the first session's audio tracks. `None` when neither.
pub fn read_contents(drive_id: &str) -> Option<DiscContents> {
    catch_dr("read_contents", || {
        let device = device_for_id(drive_id)?;
        autoreleasepool(|_| {
            if let Some(blank) = blank_cd(&device) {
                return Some(DiscContents::Blank(blank));
            }
            if !drive_has_audio_cd(&device) {
                return None;
            }
            let tracks = tracks_from_status(&device);
            if tracks.is_empty() {
                None
            } else {
                let sectors = disc_toc::track_sectors(drive_id);
                Some(DiscContents::Audio(with_toc_lengths(tracks, &sectors)))
            }
        })
    })
    .flatten()
}

fn media_info(device: &DRDevice) -> Option<Retained<NSDictionary>> {
    let status = device.status();
    let obj = status.objectForKey(unsafe { ns_key(DRDeviceMediaInfoKey) })?;
    obj.downcast::<NSDictionary>().ok()
}

fn media_is_blank(device: &DRDevice) -> bool {
    media_info(device)
        .and_then(|info| unsafe { dict_bool(&info, DRDeviceMediaIsBlankKey) })
        .unwrap_or(false)
}

/// Recording facts from `DRDeviceMediaInfoKey`, for a disc with media present.
fn recordable_info(device: &DRDevice) -> Option<RecordableInfo> {
    if !device.mediaIsPresent() {
        return None;
    }
    let info = media_info(device)?;
    unsafe {
        let blank = dict_bool(&info, DRDeviceMediaIsBlankKey).unwrap_or(false);
        let appendable = dict_bool(&info, DRDeviceMediaIsAppendableKey).unwrap_or(false);
        let status = if blank {
            RecordingStatus::Empty
        } else if appendable {
            RecordingStatus::Appendable
        } else {
            RecordingStatus::Complete
        };
        let free_sectors = if blank {
            info.objectForKey(ns_key(DRDeviceMediaFreeSpaceKey))
                .and_then(|obj| msf_sectors(&obj))
                .filter(|&sectors| sectors > 0)
        } else {
            None
        };
        Some(RecordableInfo {
            status,
            erasable: dict_bool(&info, DRDeviceMediaIsErasableKey).unwrap_or(false),
            free_sectors,
            is_cd: dict_string(&info, DRDeviceMediaClassKey).is_none_or(|c| is_cd_media_class(&c)),
        })
    }
}

fn blank_cd(device: &DRDevice) -> Option<BlankDisc> {
    blank_disc(&recordable_info(device)?)
}

fn drive_has_audio_cd(device: &DRDevice) -> bool {
    if !device.mediaIsPresent() {
        return false;
    }
    // A blank disc reports one empty track spanning the free space: not audio.
    if media_is_blank(device) {
        return false;
    }
    if device.mediaIsTransitioning() && !tracks_from_status(device).is_empty() {
        return true;
    }

    if let Some(media_type) = device.mediaType() {
        if is_audio_cd_media_type(&media_type.to_string()) {
            return true;
        }
    }

    let status = device.status();
    if let Some(media_info_obj) = status.objectForKey(unsafe { ns_key(DRDeviceMediaInfoKey) }) {
        if let Some(media_info) = media_info_obj.downcast_ref::<NSDictionary>() {
            unsafe {
                let media_class = dict_string(media_info, DRDeviceMediaClassKey);
                let media_type = dict_string(media_info, DRDeviceMediaTypeKey);
                let track_count = dict_u32(media_info, DRDeviceMediaTrackCountKey);
                let session_count = dict_u32(media_info, DRDeviceMediaSessionCountKey);

                if media_type.is_some_and(|t| is_audio_cd_media_type(&t)) {
                    return true;
                }
                if media_class.is_some_and(|c| is_cd_media_class(&c))
                    && track_count.is_some_and(|t| t > 0)
                    && session_count.is_some_and(|s| s > 0)
                {
                    return true;
                }
            }
        }
    }

    !tracks_from_status(device).is_empty()
}

fn tracks_from_status(device: &DRDevice) -> Vec<(u32, f64)> {
    let status = device.status();

    let (track_refs, track_info) = if let Some(refs_obj) =
        status.objectForKey(unsafe { ns_key(DRDeviceTrackRefsKey) })
    {
        let Some(info_obj) = status.objectForKey(unsafe { ns_key(DRDeviceTrackInfoKey) }) else {
            return Vec::new();
        };
        (refs_obj, info_obj)
    } else if let Some(media_info_obj) =
        status.objectForKey(unsafe { ns_key(DRDeviceMediaInfoKey) })
    {
        let Some(media_info) = media_info_obj.downcast_ref::<NSDictionary>() else {
            return Vec::new();
        };
        let Some(refs_obj) = media_info.objectForKey(unsafe { ns_key(DRDeviceTrackRefsKey) })
        else {
            return Vec::new();
        };
        let Some(info_obj) = media_info.objectForKey(unsafe { ns_key(DRDeviceTrackInfoKey) })
        else {
            return Vec::new();
        };
        (refs_obj, info_obj)
    } else {
        return Vec::new();
    };

    let Some(track_refs) = track_refs.downcast_ref::<NSArray>() else {
        return Vec::new();
    };
    let Some(track_info) = track_info.downcast_ref::<NSDictionary>() else {
        return Vec::new();
    };

    let mut status_tracks = Vec::new();
    for track_ref in track_refs.iter() {
        let Some(info_obj) = track_info.objectForKey(&track_ref) else {
            continue;
        };
        let Some(info) = info_obj.downcast_ref::<NSDictionary>() else {
            continue;
        };
        let properties = catch(AssertUnwindSafe(|| {
            track_ref
                .downcast_ref::<DRTrack>()
                .map(|track| track.properties())
        }))
        .ok()
        .flatten();
        let properties_ref = properties.as_deref();

        let mode = u32_from_track_dicts(info, properties_ref, unsafe { DRTrackModeKey });
        let is_empty = bool_from_track_dicts(info, properties_ref, unsafe { DRTrackIsEmptyKey })
            .unwrap_or(false);
        let session = u32_from_track_dicts(info, properties_ref, unsafe { DRSessionNumberKey });
        let Some(number) = u32_from_track_dicts(info, properties_ref, unsafe { DRTrackNumberKey })
        else {
            continue;
        };

        let duration_seconds = info
            .objectForKey(unsafe { ns_key(DRTrackLengthKey) })
            .or_else(|| {
                properties_ref
                    .and_then(|props| props.objectForKey(unsafe { ns_key(DRTrackLengthKey) }))
            })
            .as_ref()
            .and_then(|obj| track_length_seconds(obj));

        if let Some(duration_seconds) = duration_seconds {
            status_tracks.push(StatusTrack {
                number,
                session,
                mode,
                is_empty,
                duration_seconds,
            });
        }
    }

    audio_tracks_from_status(media_is_blank(device), &status_tracks)
}

/// One track as DiscRecording's status dictionary describes it.
#[derive(Debug, Clone, Copy, PartialEq)]
struct StatusTrack {
    number: u32,
    session: Option<u32>,
    mode: Option<u32>,
    is_empty: bool,
    duration_seconds: f64,
}

/// First-session audio tracks. A blank disc lists one empty mode-0 track whose length is the
/// free space, and an open disc lists its next writable track the same way: neither is audio.
fn audio_tracks_from_status(media_is_blank: bool, tracks: &[StatusTrack]) -> Vec<(u32, f64)> {
    if media_is_blank {
        return Vec::new();
    }
    let mut candidates: Vec<(u32, f64, Option<u32>)> = tracks
        .iter()
        .filter(|track| !track.is_empty && !track.mode.is_some_and(|mode| mode != 0))
        .map(|track| (track.number, track.duration_seconds, track.session))
        .collect();
    candidates.sort_by_key(|track| track.0);
    crate::cd::disc_id::keep_first_session(&candidates)
}

/// Replaces DiscRecording's lengths, which can be short, with those from the table of contents.
/// Tracks missing there keep the length they had.
fn with_toc_lengths(mut tracks: Vec<(u32, f64)>, sectors: &HashMap<u32, u32>) -> Vec<(u32, f64)> {
    for (number, seconds) in &mut tracks {
        if let Some(&length) = sectors.get(number) {
            *seconds = sectors_to_seconds(length);
        }
    }
    tracks
}

fn bool_from_track_dicts(
    info: &NSDictionary,
    properties: Option<&NSDictionary>,
    key: *mut AnyObject,
) -> Option<bool> {
    unsafe { dict_bool(info, key) }
        .or_else(|| properties.and_then(|props| unsafe { dict_bool(props, key) }))
}

fn u32_from_track_dicts(
    info: &NSDictionary,
    properties: Option<&NSDictionary>,
    key: *mut AnyObject,
) -> Option<u32> {
    unsafe { dict_u32(info, key) }
        .or_else(|| properties.and_then(|props| unsafe { dict_u32(props, key) }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(number: u32, mode: Option<u32>, is_empty: bool, seconds: f64) -> StatusTrack {
        StatusTrack {
            number,
            session: Some(1),
            mode,
            is_empty,
            duration_seconds: seconds,
        }
    }

    #[test]
    fn blank_disc_phantom_track_is_dropped() {
        // What a blank CD-R reports: one mode-0 track spanning the free space.
        let phantom = [track(1, Some(0), false, 4797.98)];
        assert!(audio_tracks_from_status(true, &phantom).is_empty());
    }

    #[test]
    fn audio_tracks_pass_unchanged() {
        let tracks = [
            track(2, Some(0), false, 200.0),
            track(1, None, false, 180.0),
        ];
        assert_eq!(
            audio_tracks_from_status(false, &tracks),
            vec![(1, 180.0), (2, 200.0)]
        );
    }

    #[test]
    fn data_and_empty_tracks_are_dropped() {
        let tracks = [
            track(1, Some(0), false, 180.0),
            track(2, Some(1), false, 600.0),
            // Next writable track of an open disc.
            track(3, Some(0), true, 3000.0),
        ];
        assert_eq!(audio_tracks_from_status(false, &tracks), vec![(1, 180.0)]);
    }

    #[test]
    fn later_sessions_are_dropped() {
        let mut second = track(2, Some(0), false, 200.0);
        second.session = Some(2);
        let tracks = [track(1, Some(0), false, 180.0), second];
        assert_eq!(audio_tracks_from_status(false, &tracks), vec![(1, 180.0)]);
    }

    #[test]
    fn a_burned_disc_gets_the_disc_id_of_its_table_of_contents() {
        // As DiscRecording lists a CD-R with a 2 s pause before track 3.
        let listed = [2998, 2248, 1873].map(sectors_to_seconds);
        let tracks = vec![(1, listed[0]), (2, listed[1]), (3, listed[2])];
        let sectors = HashMap::from([(1, 3000), (2, 2400), (3, 1875)]);

        let tracks = with_toc_lengths(tracks, &sectors);
        assert_eq!(tracks, vec![(1, 40.0), (2, 32.0), (3, 25.0)]);
        assert_eq!(
            crate::cd::disc_id::build_toc(&tracks),
            vec![1, 3, 7425, 150, 3150, 5550]
        );
        // Computed from the `.TOC.plist` macOS put on the disc's volume.
        assert_eq!(
            crate::cd::disc_id::compute_disc_id(&tracks),
            "2Ist4nQH5MFN4NfHEH0omdUEoMQ-"
        );
    }

    #[test]
    fn toc_lengths_neither_add_nor_drop_tracks() {
        // Track 2 is data, which was already dropped, and track 3 isn't in the table.
        let sectors = HashMap::from([(1, 7500), (2, 9000)]);
        assert_eq!(
            with_toc_lengths(vec![(1, 99.0), (3, 60.0)], &sectors),
            vec![(1, 100.0), (3, 60.0)]
        );
        let unchanged = vec![(1, 180.0)];
        assert_eq!(
            with_toc_lengths(unchanged.clone(), &HashMap::new()),
            unchanged
        );
    }
}
