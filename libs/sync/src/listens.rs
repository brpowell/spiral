//! What hosts and clients exchange about the listening history.
//!
//! The host holds the one history. A client sends the listens it recorded
//! ([`ListenUpload`]) and reads everyone's back as a feed ([`ListensPage`]),
//! then works out play counts and scores itself. Counts are never sent.
//!
//! This is apart from the catalog's change log: clients that don't know it
//! never ask, and a play is not a catalog change.

use crate::ids::LibraryId;
use serde::{Deserialize, Serialize};

/// The most listens one [`ListenUpload`] may hold.
pub const MAX_UPLOAD_LISTENS: usize = 500;

/// A listen in the host's history.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ListenRecord {
    pub id: String,
    pub track_id: String,
    /// RFC 3339.
    pub started_at: String,
    /// RFC 3339.
    pub ended_at: String,
    pub listened_seconds: f64,
    #[serde(default)]
    pub track_duration_seconds: Option<f64>,
    pub completion: String,
    /// The [`ListenDevice`] it was heard on. `None` when the host couldn't
    /// tell.
    #[serde(default)]
    pub device_id: Option<String>,
    #[serde(default)]
    pub profile_id: Option<String>,
}

/// A device that recorded listens: a phone, or a computer the library was
/// open on. It stays in the history after it is unpaired.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListenDevice {
    pub id: String,
    /// `computer`, `phone` or `tablet`; later hosts may name others.
    pub kind: String,
    pub name: String,
}

/// Where a client got to in the host's listens (`GET /v1/listens`).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ListensQuery {
    /// The epoch the client's copy is from; `None` when it has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub epoch: Option<String>,
    /// The `seq` of the last page it stored.
    #[serde(default)]
    pub after: u64,
    /// The id of the last listen it was sent, if any since it started over.
    /// A host that doesn't have it at or before `after` was restored from a
    /// backup and has handed those places out again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<String>,
}

/// The next listens in the feed, oldest place first.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ListensPage {
    pub library_id: LibraryId,
    /// Changes when history is cleared.
    pub epoch: String,
    /// The client's copy doesn't lead up to this page: history was cleared,
    /// or the host's library was restored from a backup. It starts
    /// over from this page, and once it has the last one holds only what came
    /// since, and its own unsent listens.
    pub reset: bool,
    /// The place to read on from once this page is stored.
    pub seq: u64,
    /// There is another page.
    pub more: bool,
    /// Whether the host records history. When it doesn't, clients don't
    /// either, and drop what they haven't sent.
    pub recording: bool,
    /// A listen the client holds already has moved to another track: the
    /// one here replaces it.
    pub listens: Vec<ListenRecord>,
    /// Every device in the history, each time.
    pub devices: Vec<ListenDevice>,
}

/// Listens a client recorded (`POST /v1/listens`), safe to send again: the
/// host keeps one of each id. The host works out which device sent them.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ListenUpload {
    /// The library the client heard them from.
    pub library_id: LibraryId,
    pub listens: Vec<NewListen>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NewListen {
    /// A UUID the client made when it recorded the listen.
    pub id: String,
    pub track_id: String,
    pub started_at: String,
    pub ended_at: String,
    pub listened_seconds: f64,
    #[serde(default)]
    pub track_duration_seconds: Option<f64>,
    pub completion: String,
}

/// The host is done with every listen in the upload: each is stored, was
/// stored before, or never will be (its track is gone, or the host doesn't
/// record history). The client sends none of them again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ListenUploadResponse {
    /// As [`ListensPage::recording`].
    pub recording: bool,
}
