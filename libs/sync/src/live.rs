//! Messages on the live channel: the WebSocket a device holds open to its
//! host (`/v1/devices/self/live`) while it can.
//!
//! The channel itself is what says the device is connected. Beyond that it
//! carries small notices, one JSON object per text message:
//!
//! ```json
//! {"v":1,"type":"subscribe","types":[]}
//! {"v":1,"type":"sync","percent":42}
//! {"v":1,"type":"plan_changed"}
//! {"v":1,"type":"customization_changed","revision":42}
//! ```
//!
//! Data never travels on it: a notice says something happened, and the
//! reader fetches what it needs over the HTTP routes, from its saved cursor.
//!
//! Both ends ignore a message whose `v` or `type` they don't know, so either
//! can be updated first. A host sends a device only the types it subscribed
//! to ([`HostMessage`]).

use crate::customization::CustomizationRevision;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// The live channel's message version, carried as `v`.
pub const LIVE_VERSION: u32 = 1;

/// What a device tells its host on the live channel.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum DeviceMessage {
    /// The message types the device wants from now on, replacing what it
    /// asked for before. Names the host doesn't know are fine.
    Subscribe { types: BTreeSet<String> },
    /// How far along the device's sync is, 0 to 100: the catalog, its images
    /// and its downloads together. `None` once it isn't syncing, which is
    /// also what a device that never says means.
    Sync {
        #[serde(default)]
        percent: Option<u8>,
    },
    /// A type this version doesn't know.
    #[serde(other, skip_serializing)]
    Unknown,
}

/// What a host tells a device on the live channel.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostMessage {
    /// The device's download plan was edited on the host. Time to sync.
    PlanChanged,
    /// What the host shows its devices moved on to `revision`. Time to fetch
    /// `/v1/customization` again; a device already there can skip it.
    CustomizationChanged { revision: CustomizationRevision },
}

impl HostMessage {
    /// The `type` of [`HostMessage::PlanChanged`], and its subscription name.
    pub const PLAN_CHANGED: &'static str = "plan_changed";
    /// The `type` of [`HostMessage::CustomizationChanged`], and its
    /// subscription name.
    pub const CUSTOMIZATION_CHANGED: &'static str = "customization_changed";

    /// The name in `type`, and in a subscription.
    pub fn kind(self) -> &'static str {
        match self {
            HostMessage::PlanChanged => Self::PLAN_CHANGED,
            HostMessage::CustomizationChanged { .. } => Self::CUSTOMIZATION_CHANGED,
        }
    }

    /// The text message.
    pub fn to_text(self) -> String {
        let mut message = serde_json::json!({ "v": LIVE_VERSION, "type": self.kind() });
        match self {
            HostMessage::PlanChanged => {}
            HostMessage::CustomizationChanged { revision } => {
                message["revision"] = serde_json::json!(revision);
            }
        }
        message.to_string()
    }
}

impl DeviceMessage {
    /// Reads one text message. `Ok(None)` is a message to ignore: another
    /// version's, or a type this one doesn't know.
    pub fn parse(text: &str) -> Result<Option<Self>, serde_json::Error> {
        #[derive(Deserialize)]
        struct Header {
            v: u32,
        }
        // The version first: another one's fields may not read as this one's.
        let Header { v } = serde_json::from_str(text)?;
        if v != LIVE_VERSION {
            return Ok(None);
        }
        Ok(match serde_json::from_str(text)? {
            DeviceMessage::Unknown => None,
            message => Some(message),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_a_subscription() {
        let read = DeviceMessage::parse(r#"{"v":1,"type":"subscribe","types":["a","b"]}"#);
        assert_eq!(
            read.unwrap(),
            Some(DeviceMessage::Subscribe {
                types: ["a", "b"].map(String::from).into()
            })
        );
        // What the iOS app sends now.
        assert_eq!(
            DeviceMessage::parse(r#"{"v":1,"type":"subscribe","types":[]}"#).unwrap(),
            Some(DeviceMessage::Subscribe {
                types: BTreeSet::new()
            })
        );
    }

    #[test]
    fn writes_a_notice() {
        let text: serde_json::Value =
            serde_json::from_str(&HostMessage::PlanChanged.to_text()).unwrap();
        assert_eq!(text, serde_json::json!({ "v": 1, "type": "plan_changed" }));
    }

    #[test]
    fn writes_a_customization_notice() {
        let notice = HostMessage::CustomizationChanged {
            revision: CustomizationRevision(42),
        };
        assert_eq!(notice.kind(), "customization_changed");
        let text: serde_json::Value = serde_json::from_str(&notice.to_text()).unwrap();
        assert_eq!(
            text,
            serde_json::json!({ "v": 1, "type": "customization_changed", "revision": 42 })
        );
    }

    #[test]
    fn reads_a_sync() {
        for (text, percent) in [
            (r#"{"v":1,"type":"sync","percent":42}"#, Some(42)),
            (r#"{"v":1,"type":"sync","percent":null}"#, None),
            (r#"{"v":1,"type":"sync"}"#, None),
        ] {
            assert_eq!(
                DeviceMessage::parse(text).unwrap(),
                Some(DeviceMessage::Sync { percent }),
                "{text}"
            );
        }
    }

    #[test]
    fn ignores_what_it_does_not_know() {
        for text in [
            r#"{"v":1,"type":"from_the_future","n":1}"#,
            r#"{"v":2,"type":"subscribe","types":"another shape"}"#,
        ] {
            assert_eq!(DeviceMessage::parse(text).unwrap(), None, "{text}");
        }
    }

    #[test]
    fn rejects_what_is_not_a_message() {
        for text in [
            "",
            "hi",
            "[]",
            r#"{"type":"subscribe","types":[]}"#,
            r#"{"v":1}"#,
        ] {
            assert!(DeviceMessage::parse(text).is_err(), "{text}");
        }
    }
}
