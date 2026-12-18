//! The live channel: one WebSocket per device, held open while the device
//! can, so the host knows at once when it comes and goes.
//!
//! Its messages are in [`spiral_sync`]'s `live` module.

use crate::presence::PresenceHold;
use crate::sync_progress::SyncReporter;
use axum::extract::ws::{close_code, CloseFrame, Message};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use spiral_sync::{CustomizationRevision, DeviceMessage, HostMessage};
use std::collections::{BTreeSet, HashMap};
use std::fmt::Display;
use std::future::Future;
use std::time::Duration;
use tokio::sync::watch;
use tokio::time::Instant;

/// How often the host pings. With [`MAX_UNANSWERED`], a device that
/// vanishes is let go 16 to 24 s later.
pub(crate) const PING_INTERVAL: Duration = Duration::from_secs(8);

/// Pings that may go unanswered before the device counts as gone.
const MAX_UNANSWERED: u32 = 2;

/// How long a send, or the closing handshake, may take.
const SEND_TIMEOUT: Duration = Duration::from_secs(2);

/// The largest message a device may send. They are small notices.
pub(crate) const MAX_MESSAGE_BYTES: usize = 16 * 1024;

/// Why a channel ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum End {
    /// The device closed it, or the connection broke.
    Closed,
    /// The device stopped answering pings.
    Silent,
    /// The device was revoked, or presence was cleared under it.
    Revoked,
    /// The host is stopping.
    Stopping,
}

/// The host's edits of one device's download plan, since the channel opened.
pub(crate) struct PlanEdits {
    edits: watch::Receiver<HashMap<String, u64>>,
    device_id: String,
    seen: u64,
}

impl PlanEdits {
    pub(crate) fn new(mut edits: watch::Receiver<HashMap<String, u64>>, device_id: String) -> Self {
        let seen = edits
            .borrow_and_update()
            .get(&device_id)
            .copied()
            .unwrap_or_default();
        PlanEdits {
            edits,
            device_id,
            seen,
        }
    }

    /// Returns after the next edit, or at once if there was one since the
    /// last call. Never once the store is gone.
    async fn edited(&mut self) {
        let PlanEdits {
            edits,
            device_id,
            seen,
        } = self;
        let count = |edits: &HashMap<String, u64>| edits.get(device_id).copied().unwrap_or(0);
        let now = match edits.wait_for(|edits| count(edits) != *seen).await {
            Ok(edits) => Some(count(&edits)),
            Err(_) => None,
        };
        let Some(now) = now else {
            return std::future::pending().await;
        };
        *seen = now;
    }
}

/// The host's customization revisions, since the channel opened.
pub(crate) struct CustomizationChanges {
    revisions: Option<watch::Receiver<CustomizationRevision>>,
}

impl CustomizationChanges {
    /// From the current revision on. `None` for a host without
    /// customization, which never changes.
    pub(crate) fn new(revisions: Option<watch::Receiver<CustomizationRevision>>) -> Self {
        let revisions = revisions.map(|mut revisions| {
            revisions.mark_unchanged();
            revisions
        });
        CustomizationChanges { revisions }
    }

    /// Returns the next revision, or at once the latest if there was one
    /// since the last call. Never once the source is gone.
    async fn changed(&mut self) -> CustomizationRevision {
        if let Some(revisions) = &mut self.revisions {
            if revisions.changed().await.is_ok() {
                return *revisions.borrow_and_update();
            }
            self.revisions = None;
        }
        std::future::pending().await
    }
}

/// Runs a device's channel until either end closes it, with `hold` keeping
/// the device connected meanwhile. `presence` is a subscription taken before
/// `hold`, so a revoke in between isn't missed. What the device says of its
/// syncs goes to `sync`, and it is told of each of `plan`'s edits and each
/// new `customization` revision if it subscribed to them.
pub(crate) async fn run<S, E>(
    mut socket: S,
    hold: PresenceHold,
    mut presence: watch::Receiver<BTreeSet<String>>,
    sync: SyncReporter,
    mut plan: PlanEdits,
    mut customization: CustomizationChanges,
    stopping: impl Future<Output = ()>,
) where
    S: Stream<Item = Result<Message, E>> + Sink<Message, Error = E> + Unpin,
    E: Display,
{
    tokio::pin!(stopping);
    // When the device was last heard from.
    let mut heard = Instant::now();
    let mut unanswered = 0;
    let mut subscribed = BTreeSet::new();
    let mut pings = tokio::time::interval_at(heard + PING_INTERVAL, PING_INTERVAL);
    pings.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let end = loop {
        if !hold.still_holding() {
            break End::Revoked;
        }
        tokio::select! {
            message = socket.next() => match message {
                Some(Ok(Message::Close(_))) | None => break End::Closed,
                Some(Ok(message)) => {
                    heard = Instant::now();
                    unanswered = 0;
                    if let Message::Text(text) = message {
                        received(&text, &sync, &mut subscribed);
                    }
                }
                Some(Err(e)) => {
                    tracing::debug!(error = %e, "a device's live channel broke");
                    break End::Closed;
                }
            },
            _ = pings.tick() => {
                if unanswered >= MAX_UNANSWERED {
                    break End::Silent;
                }
                unanswered += 1;
                // One that can't be sent goes unanswered.
                let ping = socket.send(Message::Ping(Default::default()));
                let _ = tokio::time::timeout(SEND_TIMEOUT, ping).await;
            }
            () = plan.edited(), if subscribed.contains(HostMessage::PlanChanged.kind()) => {
                let notice = socket.send(Message::Text(HostMessage::PlanChanged.to_text().into()));
                let _ = tokio::time::timeout(SEND_TIMEOUT, notice).await;
            }
            revision = customization.changed(),
                if subscribed.contains(HostMessage::CUSTOMIZATION_CHANGED) =>
            {
                let message = HostMessage::CustomizationChanged { revision };
                let notice = socket.send(Message::Text(message.to_text().into()));
                let _ = tokio::time::timeout(SEND_TIMEOUT, notice).await;
            }
            changed = presence.changed() => if changed.is_err() {
                break End::Revoked;
            },
            () = &mut stopping => break End::Stopping,
        }
    };
    // A sync shows only while the device can be heard.
    drop(sync);
    tracing::debug!(?end, "a device's live channel ended");
    let code = match end {
        End::Closed => {
            hold.leave(Instant::now());
            close_code::NORMAL
        }
        End::Silent => {
            hold.leave(heard);
            return;
        }
        End::Revoked => close_code::POLICY,
        End::Stopping => {
            hold.leave(Instant::now());
            close_code::AWAY
        }
    };
    // Says goodbye, and reads until the device has too.
    let goodbye = async {
        let frame = CloseFrame {
            code,
            reason: Default::default(),
        };
        let _ = socket.send(Message::Close(Some(frame))).await;
        while let Some(Ok(_)) = socket.next().await {}
    };
    let _ = tokio::time::timeout(SEND_TIMEOUT, goodbye).await;
}

fn received(text: &str, sync: &SyncReporter, subscribed: &mut BTreeSet<String>) {
    match DeviceMessage::parse(text) {
        Ok(Some(DeviceMessage::Subscribe { types })) => {
            tracing::debug!(?types, "a device subscribed");
            *subscribed = types;
        }
        Ok(Some(DeviceMessage::Sync { percent })) => sync.report(percent),
        Ok(_) => tracing::debug!("ignored a live message of an unknown kind"),
        Err(e) => tracing::debug!(error = %e, "ignored a malformed live message"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::presence::{DevicePresence, IDLE_WINDOW};
    use crate::sync_progress::SyncProgress;
    use futures_channel::mpsc;
    use std::convert::Infallible;
    use std::pin::Pin;
    use std::task::{Context, Poll};
    use tokio::sync::oneshot;
    use tokio::task::JoinHandle;

    /// The host's end of a channel in memory.
    struct Pipe {
        incoming: mpsc::UnboundedReceiver<Message>,
        outgoing: mpsc::UnboundedSender<Message>,
    }

    impl Stream for Pipe {
        type Item = Result<Message, Infallible>;
        fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
            self.incoming.poll_next_unpin(cx).map(|m| m.map(Ok))
        }
    }

    impl Sink<Message> for Pipe {
        type Error = Infallible;
        fn poll_ready(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
            Poll::Ready(Ok(()))
        }
        fn start_send(self: Pin<&mut Self>, message: Message) -> Result<(), Infallible> {
            let _ = self.outgoing.unbounded_send(message);
            Ok(())
        }
        fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
            Poll::Ready(Ok(()))
        }
        fn poll_close(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<Result<(), Infallible>> {
            Poll::Ready(Ok(()))
        }
    }

    fn no_edits() -> watch::Sender<HashMap<String, u64>> {
        watch::Sender::new(HashMap::new())
    }

    /// The device's end.
    struct Device {
        to_host: mpsc::UnboundedSender<Message>,
        from_host: mpsc::UnboundedReceiver<Message>,
        stop: Option<oneshot::Sender<()>>,
        task: JoinHandle<()>,
    }

    impl Device {
        fn connect(presence: &DevicePresence) -> Device {
            Device::connect_to(presence, &SyncProgress::default(), &no_edits())
        }

        fn connect_reporting(presence: &DevicePresence, progress: &SyncProgress) -> Device {
            Device::connect_to(presence, progress, &no_edits())
        }

        fn connect_to(
            presence: &DevicePresence,
            progress: &SyncProgress,
            plans: &watch::Sender<HashMap<String, u64>>,
        ) -> Device {
            Device::connect_with(presence, progress, plans, None)
        }

        fn connect_with(
            presence: &DevicePresence,
            progress: &SyncProgress,
            plans: &watch::Sender<HashMap<String, u64>>,
            revisions: Option<watch::Receiver<CustomizationRevision>>,
        ) -> Device {
            presence.touch("phone");
            let changes = presence.subscribe();
            let hold = presence.hold("phone");
            let (to_host, incoming) = mpsc::unbounded();
            let (outgoing, from_host) = mpsc::unbounded();
            let (stop, stopped) = oneshot::channel::<()>();
            let sync = progress.reporter("phone");
            let task = tokio::spawn(run(
                Pipe { incoming, outgoing },
                hold,
                changes,
                sync,
                PlanEdits::new(plans.subscribe(), "phone".into()),
                CustomizationChanges::new(revisions),
                async {
                    let _ = stopped.await;
                },
            ));
            Device {
                to_host,
                from_host,
                stop: Some(stop),
                task,
            }
        }

        fn send(&self, message: Message) {
            self.to_host.unbounded_send(message).unwrap();
        }

        /// Answers pings for `time`.
        async fn answer_for(&mut self, time: Duration) {
            let until = Instant::now() + time;
            while let Ok(Some(message)) =
                tokio::time::timeout_at(until, self.from_host.next()).await
            {
                if let Message::Ping(data) = message {
                    self.send(Message::Pong(data));
                }
            }
        }

        /// The code of the close frame the host sends next, pings aside.
        async fn close_code(&mut self) -> u16 {
            loop {
                match self.from_host.next().await.expect("a close frame") {
                    Message::Close(Some(frame)) => return frame.code,
                    Message::Ping(_) => {}
                    other => panic!("unexpected {other:?}"),
                }
            }
        }
    }

    async fn settle() {
        for _ in 0..8 {
            tokio::task::yield_now().await;
        }
    }

    fn connected(presence: &DevicePresence) -> bool {
        presence.connected().contains("phone")
    }

    #[tokio::test(start_paused = true)]
    async fn a_device_that_answers_stays_connected() {
        let presence = DevicePresence::default();
        let mut phone = Device::connect(&presence);
        phone.answer_for(Duration::from_secs(600)).await;
        assert!(connected(&presence));
        assert!(!phone.task.is_finished());
    }

    #[tokio::test(start_paused = true)]
    async fn a_device_that_stops_answering_is_dropped_within_25_seconds() {
        let presence = DevicePresence::default();
        // Whatever the ping cycle's phase when it vanishes.
        for offset in 0..8 {
            let mut phone = Device::connect(&presence);
            phone
                .answer_for(Duration::from_secs(60 + offset) + Duration::from_millis(1))
                .await;
            let vanished = Instant::now();
            let mut changes = presence.subscribe();
            while connected(&presence) {
                changes.changed().await.unwrap();
            }
            let took = vanished.elapsed();
            assert!(took >= Duration::from_secs(15), "{took:?}");
            assert!(took <= Duration::from_secs(25), "{took:?}");
            phone.task.await.unwrap();
        }
    }

    #[tokio::test(start_paused = true)]
    async fn one_missed_pong_is_forgiven() {
        let presence = DevicePresence::default();
        let mut phone = Device::connect(&presence);
        tokio::time::sleep(PING_INTERVAL * 2 + Duration::from_secs(1)).await;
        assert!(connected(&presence));
        phone.answer_for(Duration::from_secs(60)).await;
        assert!(connected(&presence));
    }

    #[tokio::test(start_paused = true)]
    async fn a_request_after_a_dead_channel_counts_for_itself() {
        let presence = DevicePresence::default();
        let mut phone = Device::connect(&presence);
        phone.answer_for(Duration::from_secs(1)).await;
        // The channel goes dead, but the device calls on another connection.
        tokio::time::sleep(Duration::from_secs(20)).await;
        presence.touch("phone");
        phone.task.await.unwrap();
        assert!(connected(&presence));
        tokio::time::sleep(IDLE_WINDOW + Duration::from_secs(1)).await;
        assert!(!connected(&presence));
    }

    #[tokio::test(start_paused = true)]
    async fn a_clean_close_drops_the_device_at_once() {
        let presence = DevicePresence::default();
        let phone = Device::connect(&presence);
        phone.send(Message::Close(None));
        settle().await;
        assert!(!connected(&presence));
    }

    #[tokio::test(start_paused = true)]
    async fn a_broken_connection_drops_the_device_at_once() {
        let presence = DevicePresence::default();
        let phone = Device::connect(&presence);
        phone.to_host.close_channel();
        settle().await;
        assert!(!connected(&presence));
    }

    #[tokio::test(start_paused = true)]
    async fn a_clean_close_waits_for_a_request_in_flight() {
        let presence = DevicePresence::default();
        let phone = Device::connect(&presence);
        let streaming = presence.hold("phone");
        phone.send(Message::Close(None));
        tokio::time::sleep(IDLE_WINDOW * 3).await;
        assert!(connected(&presence));
        // And no longer than that: no idle window.
        drop(streaming);
        assert!(!connected(&presence));
    }

    #[tokio::test(start_paused = true)]
    async fn a_reconnect_brings_the_device_back() {
        let presence = DevicePresence::default();
        let phone = Device::connect(&presence);
        phone.send(Message::Close(None));
        settle().await;
        assert!(!connected(&presence));

        let mut again = Device::connect(&presence);
        assert!(connected(&presence));
        again.answer_for(IDLE_WINDOW * 3).await;
        assert!(connected(&presence));
    }

    #[tokio::test(start_paused = true)]
    async fn an_old_channel_ending_leaves_a_newer_one_connected() {
        let presence = DevicePresence::default();
        let old = Device::connect(&presence);
        let mut new = Device::connect(&presence);
        // The old one goes silent and is dropped.
        new.answer_for(Duration::from_secs(60)).await;
        assert!(old.task.is_finished());
        assert!(connected(&presence));
    }

    #[tokio::test(start_paused = true)]
    async fn a_revoke_closes_the_channel() {
        let presence = DevicePresence::default();
        let mut phone = Device::connect(&presence);
        settle().await;
        presence.gone("phone");
        assert_eq!(phone.close_code().await, close_code::POLICY);
        phone.task.await.unwrap();
        assert!(!connected(&presence));
    }

    #[tokio::test(start_paused = true)]
    async fn a_revoke_closes_the_channel_even_if_the_device_is_back() {
        let presence = DevicePresence::default();
        let mut phone = Device::connect(&presence);
        // Nothing runs in between, so the channel sees only the last set.
        presence.gone("phone");
        presence.touch("phone");
        assert_eq!(phone.close_code().await, close_code::POLICY);
        assert!(connected(&presence));
    }

    #[tokio::test(start_paused = true)]
    async fn a_stopping_host_says_so() {
        let presence = DevicePresence::default();
        let mut phone = Device::connect(&presence);
        phone.stop.take().unwrap().send(()).unwrap();
        assert_eq!(phone.close_code().await, close_code::AWAY);
        assert!(!connected(&presence));
    }

    #[tokio::test(start_paused = true)]
    async fn a_sync_shows_until_it_or_the_channel_ends() {
        let presence = DevicePresence::default();
        let progress = SyncProgress::default();
        let phone = Device::connect_reporting(&presence, &progress);
        let say = |text: &str| phone.send(Message::Text(text.into()));

        say(r#"{"v":1,"type":"sync","percent":42}"#);
        settle().await;
        assert_eq!(progress.syncing()["phone"], 42);
        say(r#"{"v":1,"type":"sync","percent":null}"#);
        settle().await;
        assert!(progress.syncing().is_empty());

        say(r#"{"v":1,"type":"sync","percent":7}"#);
        settle().await;
        assert_eq!(progress.syncing()["phone"], 7);
        phone.send(Message::Close(None));
        settle().await;
        assert!(progress.syncing().is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_subscriber_is_told_of_edits_to_its_plan() {
        let presence = DevicePresence::default();
        let plans = watch::Sender::new(HashMap::from([("phone".to_owned(), 3)]));
        let edit = |id: &str| plans.send_modify(|e| *e.entry(id.to_owned()).or_default() += 1);
        let mut phone = Device::connect_to(&presence, &SyncProgress::default(), &plans);
        let told = |phone: &mut Device| {
            let mut texts = Vec::new();
            while let Ok(message) = phone.from_host.try_recv() {
                if let Message::Text(text) = message {
                    texts.push(text.to_string());
                }
            }
            texts
        };

        // Not before it asks.
        edit("phone");
        settle().await;
        assert!(told(&mut phone).is_empty());
        let subscribe = r#"{"v":1,"type":"subscribe","types":["plan_changed"]}"#;
        phone.send(Message::Text(subscribe.into()));
        settle().await;
        assert_eq!(told(&mut phone), [HostMessage::PlanChanged.to_text()]);

        edit("tablet");
        settle().await;
        assert!(told(&mut phone).is_empty(), "another device's");
        // Edits close together need one notice.
        edit("phone");
        edit("phone");
        settle().await;
        assert_eq!(told(&mut phone), [HostMessage::PlanChanged.to_text()]);
        assert!(connected(&presence));
    }

    #[tokio::test(start_paused = true)]
    async fn a_subscriber_is_told_of_new_customization_revisions() {
        let presence = DevicePresence::default();
        let revisions = watch::Sender::new(CustomizationRevision(7));
        let mut phone = Device::connect_with(
            &presence,
            &SyncProgress::default(),
            &no_edits(),
            Some(revisions.subscribe()),
        );
        let told = |phone: &mut Device| {
            let mut texts = Vec::new();
            while let Ok(message) = phone.from_host.try_recv() {
                if let Message::Text(text) = message {
                    texts.push(text.to_string());
                }
            }
            texts
        };
        let notice = |revision| {
            HostMessage::CustomizationChanged {
                revision: CustomizationRevision(revision),
            }
            .to_text()
        };

        // The revision it connected at is no news.
        let subscribe = r#"{"v":1,"type":"subscribe","types":["customization_changed"]}"#;
        phone.send(Message::Text(subscribe.into()));
        settle().await;
        assert!(told(&mut phone).is_empty());

        // Changes close together need one notice, with the latest revision.
        revisions.send_replace(CustomizationRevision(8));
        revisions.send_replace(CustomizationRevision(9));
        settle().await;
        assert_eq!(told(&mut phone), [notice(9)]);

        // A change while unsubscribed waits for the next subscription.
        phone.send(Message::Text(
            r#"{"v":1,"type":"subscribe","types":[]}"#.into(),
        ));
        settle().await;
        revisions.send_replace(CustomizationRevision(10));
        settle().await;
        assert!(told(&mut phone).is_empty());
        phone.send(Message::Text(subscribe.into()));
        settle().await;
        assert_eq!(told(&mut phone), [notice(10)]);

        // A source that goes away leaves the channel open.
        drop(revisions);
        settle().await;
        assert!(told(&mut phone).is_empty());
        assert!(connected(&presence));
    }

    #[tokio::test(start_paused = true)]
    async fn odd_messages_are_ignored() {
        let presence = DevicePresence::default();
        let mut phone = Device::connect(&presence);
        for text in [
            r#"{"v":1,"type":"subscribe","types":["anything"]}"#,
            r#"{"v":9,"type":"later"}"#,
            "not json",
        ] {
            phone.send(Message::Text(text.into()));
        }
        phone.send(Message::Binary(vec![1, 2].into()));
        phone.answer_for(Duration::from_secs(30)).await;
        assert!(connected(&presence));
    }
}
