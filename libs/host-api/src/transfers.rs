//! The tracks each device is downloading right now.
//!
//! A download is a request for a track's whole file: a device that plays a
//! track asks for ranges of it. It counts from the start of the response, so
//! it shows even while the device's app is suspended and its system
//! downloads for it. One sent to the end still counts until the device next
//! says what it holds, so it doesn't look undone in between.

use axum::body::{Body, Bytes};
use axum::http::header::CONTENT_LENGTH;
use axum::response::Response;
use http_body::{Body as _, Frame, SizeHint};
use std::collections::{BTreeMap, BTreeSet};
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use tokio::sync::watch;

/// The downloads under way. Cheap to clone: clones share one set.
#[derive(Debug, Clone, Default)]
pub struct Transfers {
    devices: Arc<watch::Sender<BTreeMap<String, DeviceTransfers>>>,
}

/// One device's downloads.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DeviceTransfers {
    /// Responses being sent, by track.
    sending: BTreeMap<String, usize>,
    /// Sent since the device last said what it holds.
    sent: BTreeSet<String>,
}

impl DeviceTransfers {
    fn track_ids(&self) -> BTreeSet<String> {
        self.sending.keys().chain(&self.sent).cloned().collect()
    }
}

impl Transfers {
    /// The ids of the tracks downloading now, by device, in order.
    pub fn downloading(&self) -> BTreeMap<String, Vec<String>> {
        self.devices
            .borrow()
            .iter()
            .map(|(device, transfers)| {
                (device.clone(), transfers.track_ids().into_iter().collect())
            })
            .collect()
    }

    /// The downloads, sent again on every change.
    pub fn subscribe(&self) -> watch::Receiver<BTreeMap<String, DeviceTransfers>> {
        self.devices.subscribe()
    }

    /// Counts `track_id` as downloading to the device until `response`'s
    /// body is sent or dropped.
    pub(crate) fn watch(&self, device_id: &str, track_id: &str, response: Response) -> Response {
        self.change(device_id, |transfers| {
            *transfers.sending.entry(track_id.to_owned()).or_default() += 1;
        });
        let transfer = Transfer {
            transfers: self.clone(),
            device_id: device_id.to_owned(),
            track_id: track_id.to_owned(),
        };
        // A file's body doesn't know its length; the header does.
        let length = response
            .headers()
            .get(CONTENT_LENGTH)
            .and_then(|length| length.to_str().ok()?.parse().ok());
        response.map(|inner| {
            Body::new(TransferBody {
                left: length.or(inner.size_hint().exact()),
                inner,
                transfer,
            })
        })
    }

    /// The device said what it holds: what was sent is there, or never
    /// arrived.
    pub(crate) fn confirmed(&self, device_id: &str) {
        self.change(device_id, |transfers| transfers.sent.clear());
    }

    /// Changes one device's downloads, telling subscribers if the tracks
    /// downloading are other ones after.
    fn change(&self, device_id: &str, change: impl FnOnce(&mut DeviceTransfers)) {
        self.devices.send_if_modified(|devices| {
            let mut transfers = devices.remove(device_id).unwrap_or_default();
            let before = transfers.track_ids();
            change(&mut transfers);
            let after = transfers.track_ids();
            if !after.is_empty() {
                devices.insert(device_id.to_owned(), transfers);
            }
            before != after
        });
    }
}

/// One response's download.
struct Transfer {
    transfers: Transfers,
    device_id: String,
    track_id: String,
}

impl Transfer {
    fn end(&self, sent: bool) {
        self.transfers.change(&self.device_id, |transfers| {
            if let Some(count) = transfers.sending.get_mut(&self.track_id) {
                *count -= 1;
                if *count == 0 {
                    transfers.sending.remove(&self.track_id);
                }
            }
            if sent {
                transfers.sent.insert(self.track_id.clone());
            }
        });
    }
}

struct TransferBody {
    inner: Body,
    /// Bytes not sent yet, when the length is known.
    left: Option<u64>,
    transfer: Transfer,
}

impl http_body::Body for TransferBody {
    type Data = Bytes;
    type Error = axum::Error;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, axum::Error>>> {
        let polled = Pin::new(&mut self.inner).poll_frame(cx);
        if let Poll::Ready(Some(Ok(frame))) = &polled {
            if let (Some(left), Some(data)) = (&mut self.left, frame.data_ref()) {
                *left = left.saturating_sub(data.len() as u64);
            }
        }
        polled
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

impl Drop for TransferBody {
    fn drop(&mut self) {
        self.transfer.end(self.left == Some(0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use http_body_util::BodyExt;

    fn response() -> Response {
        Response::new(Body::from("hello"))
    }

    fn downloading(transfers: &Transfers) -> Vec<String> {
        transfers.downloading().remove("phone").unwrap_or_default()
    }

    #[tokio::test]
    async fn a_download_counts_until_the_device_reports() {
        let transfers = Transfers::default();
        let response = transfers.watch("phone", "t1", response());
        assert_eq!(downloading(&transfers), ["t1"]);
        // A report of something else doesn't end one being sent.
        transfers.confirmed("phone");
        assert_eq!(downloading(&transfers), ["t1"]);

        let body = response.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(&body[..], b"hello");
        assert_eq!(downloading(&transfers), ["t1"]);
        transfers.confirmed("phone");
        assert!(transfers.downloading().is_empty());
    }

    #[test]
    fn one_broken_off_stops_counting() {
        let transfers = Transfers::default();
        let first = transfers.watch("phone", "t1", response());
        let again = transfers.watch("phone", "t1", response());
        drop(first);
        assert_eq!(downloading(&transfers), ["t1"]);
        drop(again);
        assert!(transfers.downloading().is_empty());
    }

    #[test]
    fn only_a_change_of_tracks_is_told() {
        let transfers = Transfers::default();
        let mut changes = transfers.subscribe();
        let first = transfers.watch("phone", "t1", response());
        assert!(changes.has_changed().unwrap());
        changes.borrow_and_update();
        let again = transfers.watch("phone", "t1", response());
        drop(again);
        transfers.confirmed("phone");
        assert!(!changes.has_changed().unwrap());
        drop(first);
        assert!(changes.has_changed().unwrap());
    }
}
