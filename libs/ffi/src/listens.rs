//! The listening history through the bindings: recording plays, sending them,
//! reading the host's history, and the counts and scores it gives.

use crate::{Replica, SpiralError};
use spiral_listening::PopularityParams;
use spiral_sync::replica::listens as sync_listens;
use std::collections::HashMap;

/// A play on this device, as the player saw it.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct LocalListen {
    pub track_id: String,
    /// Unix milliseconds.
    pub started_at_ms: i64,
    /// Unix milliseconds. For a play that goes on, now.
    pub ended_at_ms: i64,
    /// Time the track was heard: pauses and waits for data don't count.
    pub listened_seconds: f64,
    pub track_duration_seconds: Option<f64>,
}

impl From<LocalListen> for sync_listens::LocalListen {
    fn from(l: LocalListen) -> Self {
        sync_listens::LocalListen {
            track_id: l.track_id,
            started_at_ms: l.started_at_ms,
            ended_at_ms: l.ended_at_ms,
            listened_seconds: l.listened_seconds,
            track_duration_seconds: l.track_duration_seconds,
        }
    }
}

/// How a play ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ListenEnd {
    /// The track played to its end.
    Finished,
    /// The user went to another track.
    Skipped,
    /// It stopped for another reason: a failure, or the library going away.
    Interrupted,
}

/// Plays to send as `POST /v1/listens`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ListensUploadRequest {
    /// The JSON body. Hand it back with the answer.
    pub body: Vec<u8>,
    /// There are more to send after these.
    pub more: bool,
}

/// The `epoch`, `after` and `last` of `GET /v1/listens`. One that is `nil` is
/// left out.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ListensPlace {
    pub epoch: Option<String>,
    pub after: u64,
    /// The last listen the host sent.
    pub last: Option<String>,
}

/// What storing a page of the history did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ListensOutcome {
    Applied {
        /// Play counts or scores may differ now.
        changed: bool,
        /// Fetch from `listens_place()` again.
        more: bool,
    },
    /// The host has switched library. Nothing was stored: sync the catalog
    /// first.
    OtherLibrary,
}

/// How often a track was played, and when last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct PlayStats {
    pub play_count: u32,
    /// Unix milliseconds.
    pub last_played_at_ms: i64,
}

#[uniffi::export]
impl Replica {
    /// Keeps a finished play, to be sent. False when it isn't kept: the host
    /// records no history, or there is no library yet.
    pub fn record_listen(&self, listen: LocalListen, end: ListenEnd) -> Result<bool, SpiralError> {
        let completion = match end {
            ListenEnd::Finished => spiral_listening::NATURAL_END,
            ListenEnd::Skipped => spiral_listening::SKIPPED,
            ListenEnd::Interrupted => spiral_listening::INTERRUPTED,
        };
        let listen = listen.into();
        self.with_mut(|r| r.record_listen(&listen, completion))
    }

    /// Saves how far the play got, in case the app is killed. Call it on a
    /// pause and every half minute of playing.
    pub fn checkpoint_listen(&self, listen: LocalListen) -> Result<(), SpiralError> {
        let listen = listen.into();
        self.with_mut(|r| r.checkpoint_listen(&listen))
    }

    /// Keeps the play an earlier run of the app left open. Call it once at
    /// launch, before playing. True if there was one.
    pub fn recover_open_listen(&self) -> Result<bool, SpiralError> {
        self.with_mut(|r| r.recover_open_listen())
    }

    /// The oldest plays the host doesn't have, as one `POST` body; `nil` when
    /// it has them all.
    pub fn pending_listens(&self) -> Result<Option<ListensUploadRequest>, SpiralError> {
        self.with(|r| r.pending_listens())?
            .map(|pending| {
                Ok(ListensUploadRequest {
                    body: crate::downloads::body(serde_json::to_vec(&pending.upload))?,
                    more: pending.more,
                })
            })
            .transpose()
    }

    /// Takes the host's answer to an upload: `sent` is the body that was
    /// sent, `response` the answer's JSON body. Call it only for a 200; after
    /// anything else the plays stay, to be sent again.
    pub fn listens_uploaded_json(
        &self,
        sent: Vec<u8>,
        response: Vec<u8>,
    ) -> Result<(), SpiralError> {
        self.with_mut(|r| r.listens_uploaded_json(&sent, &response))
    }

    /// Where to read the host's history on from.
    pub fn listens_place(&self) -> Result<ListensPlace, SpiralError> {
        let query = self.with(|r| r.listens_query())?;
        Ok(ListensPlace {
            epoch: query.epoch,
            after: query.after,
            last: query.last,
        })
    }

    /// Stores the JSON body of `GET /v1/listens`. Sync the catalog first.
    pub fn apply_listens_page_json(&self, json: Vec<u8>) -> Result<ListensOutcome, SpiralError> {
        Ok(match self.with_mut(|r| r.apply_listens_page_json(&json))? {
            sync_listens::ListensOutcome::Applied { changed, more, .. } => {
                ListensOutcome::Applied { changed, more }
            }
            sync_listens::ListensOutcome::OtherLibrary => ListensOutcome::OtherLibrary,
        })
    }

    /// Play count and last played by track id, from every device's plays and
    /// those not sent yet. A track not here hasn't been played.
    pub fn play_stats(&self) -> Result<HashMap<String, PlayStats>, SpiralError> {
        Ok(self
            .with(|r| r.play_stats())?
            .into_iter()
            .map(|(id, s)| {
                let stats = PlayStats {
                    play_count: s.play_count,
                    last_played_at_ms: s.last_played_at_ms,
                };
                (id, stats)
            })
            .collect())
    }

    /// Popularity by track id at `now_ms`, scored as on the desktop: how much
    /// a track is listened to, recent plays weighing more. Scores only mean
    /// something next to each other. A track not here scores 0.
    pub fn track_scores(&self, now_ms: i64) -> Result<HashMap<String, f64>, SpiralError> {
        self.with(|r| r.popularity(now_ms, &PopularityParams::default()))
    }
}
