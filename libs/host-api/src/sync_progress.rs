//! How far along each device's sync is, as it says on its live channel.
//!
//! [`SyncProgress`] keeps the percentage of every device syncing right now
//! and publishes it on every change. Each channel reports through its own
//! [`SyncReporter`], which takes its report back when the channel ends.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use tokio::sync::watch;

/// The syncs under way. Cheap to clone: clones share one set.
#[derive(Debug, Clone, Default)]
pub struct SyncProgress {
    inner: Arc<Inner>,
}

#[derive(Debug, Default)]
struct Inner {
    syncing: watch::Sender<BTreeMap<String, SyncReport>>,
    /// Numbers reporters, so a channel outlived by a newer one of the same
    /// device can't speak for it.
    next_serial: AtomicU64,
}

/// One device's sync.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SyncReport {
    /// 0 to 100.
    pub percent: u8,
    serial: u64,
}

impl SyncProgress {
    /// The devices syncing now, by id, with how far along each is.
    pub fn syncing(&self) -> BTreeMap<String, u8> {
        self.inner
            .syncing
            .borrow()
            .iter()
            .map(|(id, report)| (id.clone(), report.percent))
            .collect()
    }

    /// The devices syncing, sent again on every change.
    pub fn subscribe(&self) -> watch::Receiver<BTreeMap<String, SyncReport>> {
        self.inner.syncing.subscribe()
    }

    /// A new channel's reporter. What an older one said no longer counts.
    pub(crate) fn reporter(&self, device_id: &str) -> SyncReporter {
        let reporter = SyncReporter {
            progress: self.clone(),
            device_id: device_id.to_owned(),
            serial: self.inner.next_serial.fetch_add(1, Ordering::Relaxed),
        };
        reporter.report(None);
        reporter
    }
}

/// Reports one channel's device. Dropping it ends the device's sync.
#[derive(Debug)]
pub(crate) struct SyncReporter {
    progress: SyncProgress,
    device_id: String,
    serial: u64,
}

impl SyncReporter {
    /// The device is this far along, or `None`: it isn't syncing.
    pub(crate) fn report(&self, percent: Option<u8>) {
        self.progress.inner.syncing.send_if_modified(|syncing| {
            let current = syncing.get(&self.device_id).copied();
            if current.is_some_and(|report| report.serial > self.serial) {
                return false;
            }
            match percent {
                Some(percent) => {
                    let percent = percent.min(100);
                    let report = SyncReport {
                        percent,
                        serial: self.serial,
                    };
                    syncing.insert(self.device_id.clone(), report);
                    current.map(|report| report.percent) != Some(percent)
                }
                None => syncing.remove(&self.device_id).is_some(),
            }
        });
    }
}

impl Drop for SyncReporter {
    fn drop(&mut self) {
        self.report(None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_report_lasts_until_the_sync_or_the_channel_ends() {
        let progress = SyncProgress::default();
        let mut changes = progress.subscribe();
        let phone = progress.reporter("phone");
        assert!(!changes.has_changed().unwrap());

        phone.report(Some(40));
        assert_eq!(progress.syncing(), [("phone".to_owned(), 40)].into());
        assert!(changes.has_changed().unwrap());
        changes.borrow_and_update();
        phone.report(Some(40));
        assert!(!changes.has_changed().unwrap(), "nothing new");

        phone.report(None);
        assert!(progress.syncing().is_empty());
        phone.report(Some(250));
        assert_eq!(progress.syncing()["phone"], 100);
        drop(phone);
        assert!(progress.syncing().is_empty());
    }

    #[test]
    fn a_newer_channel_speaks_for_the_device() {
        let progress = SyncProgress::default();
        let old = progress.reporter("phone");
        old.report(Some(10));
        let new = progress.reporter("phone");
        assert!(progress.syncing().is_empty());
        new.report(Some(20));
        old.report(Some(15));
        drop(old);
        assert_eq!(progress.syncing()["phone"], 20);
    }
}
