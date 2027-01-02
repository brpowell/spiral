import AVFoundation
import MediaPlayer
import Observation
import OSLog
import SpiralCore
import UIKit

/// Plays a queue of tracks, from the downloaded file when the phone holds
/// one and streamed from the paired host otherwise, in the background too,
/// with the lock screen's controls. One per library session.
@MainActor
@Observable
final class Player {
    private(set) var queue: PlayQueue?
    /// Playing, or waiting for audio to play.
    private(set) var isPlaying = false {
        didSet { if isPlaying != oldValue { onPlayingChanged?(isPlaying) } }
    }
    /// Waiting for audio: starting, after a seek, or stalled.
    private(set) var isBuffering = false
    /// Where playback is, for views. Frozen while the app is in the background,
    /// where nothing shows it (a locked phone still drew the scrubber twice a
    /// second), and caught up when it comes back. The lock screen's position
    /// comes from Now Playing info, not from this.
    private(set) var elapsed: Double = 0
    /// Where playback is, in seconds.
    @ObservationIgnored private var playhead: Double = 0 {
        didSet { showPlayhead() }
    }
    @ObservationIgnored private var inBackground = UIApplication.shared.applicationState == .background
    /// Visualizers on screen. While there are none, the audio feeds don't analyse.
    @ObservationIgnored private var visualizers = 0
    private(set) var duration: Double = 0
    /// Why playback stopped, until the user plays again or dismisses it.
    private(set) var failure: PlaybackFailure?

    var current: TrackInfo? { queue?.current }

    /// Called when the host refuses this device's token while streaming.
    var onUnauthorized: (() -> Void)?
    /// Called when `isPlaying` changes.
    var onPlayingChanged: ((Bool) -> Void)?
    /// Called when the last item of the queue has played to its end.
    var onEnded: (() -> Void)?
    /// Called when a held file was missing from disk (and recorded so).
    var onMissingFile: (() -> Void)?
    /// Called when a play of a track that was heard at all is over.
    var onListen: ((LocalListen, ListenEnd) -> Void)?
    /// Called on each pause and every 15 seconds of playing, with the play so
    /// far.
    var onListenProgress: ((LocalListen) -> Void)?

    private let transport: HostTransport
    private let files: HeldFiles?
    private let artwork: ArtworkStore
    private let artworkHash: @MainActor (TrackInfo) -> String?
    private let player = AVQueuePlayer()
    private var loader: StreamLoaderDelegate?
    /// The address the current loader streams from.
    private var streamBase: URL?
    /// An address a stream lost the host at. The next load has the transport
    /// forget it first, so it tries every saved address again.
    private var lostBase: URL?
    /// Each queued item's place in the queue's play order.
    private var positions: [ObjectIdentifier: Int] = [:]
    /// The queued items that play a downloaded file.
    private var localItems: Set<ObjectIdentifier> = []
    /// Each queued item's visualizer audio.
    private var feeds: [ObjectIdentifier: AudioFeed] = [:]
    /// Tracks whose downloaded file failed to play: they stream instead,
    /// until the next queue.
    private var streamOnly: Set<String> = []
    /// The position whose item is being looked up to queue next.
    private var preparing: Int?
    /// What the stream loader last reported for each track.
    private var streamFailures: [String: StreamFailure] = [:]
    /// Bumped by every load, so a slow one never replaces a newer one.
    private var generation = 0
    private var loading: Task<Void, Never>?
    private var resumeAfterInterruption = false
    /// Times the play of the current track, until it's over.
    private var listen: ListenTimer?
    /// Ticks until the next `onListenProgress`.
    private var ticksToProgress = Player.progressTicks
    /// 15 seconds of them.
    private static let progressTicks = 30
    private var observations: [NSKeyValueObservation] = []
    private var itemObservations: [ObjectIdentifier: NSKeyValueObservation] = [:]
    private var timeObserver: Any?
    private var notificationTokens: [any NSObjectProtocol] = []
    private var commandTargets: [(MPRemoteCommand, Any)] = []
    private var nowPlayingArt: (hash: String, artwork: MPMediaItemArtwork)?
    private var artTask: Task<Void, Never>?
    /// The cover `artTask` was started for. Updates while it's on its way
    /// don't restart it, and one that found no image isn't asked for again.
    private var artRequested: String?
    /// The cover's own colours for visualizers, picked once when it loads.
    private(set) var artSwatches: (hash: String, colors: [String])?
    /// Swatches already picked, by cover hash, so a cover seen again isn't
    /// read again.
    private var swatchCache = SwatchCache()
    private var closed = false

    private static let log = Logger(subsystem: "com.spiralpowered.music", category: "playback")

    init(
        transport: HostTransport, artwork: ArtworkStore, files: HeldFiles? = nil,
        artworkHash: @escaping @MainActor (TrackInfo) -> String?
    ) {
        self.transport = transport
        self.files = files
        self.artwork = artwork
        self.artworkHash = artworkHash
        player.automaticallyWaitsToMinimizeStalling = true
        // AirPlay carries decoded audio from this phone. The receiver must
        // never be handed the item's URL: a custom scheme means nothing there.
        player.allowsExternalPlayback = false
        observePlayer()
        observeSession()
        setUpRemoteCommands()
    }

    // MARK: Controls

    /// Plays `tracks` from `start` (an index into `tracks`), shuffled or in order.
    func play(_ tracks: [TrackInfo], startingAt start: Int?, shuffled: Bool = false) {
        guard !closed, let queue = PlayQueue(tracks: tracks, start: start, shuffled: shuffled) else { return }
        self.queue = queue
        streamOnly.removeAll()
        load(at: 0, autoplay: true)
    }

    func play() {
        guard !closed, queue != nil else { return }
        if failure != nil || player.currentItem == nil {
            // After a failure or the end of the queue: start the current track
            // again from where it stopped. Only the user's tap gets here, so
            // there is never more than one try per tap.
            load(at: failure != nil ? playhead : 0, autoplay: true, resuming: failure != nil)
            return
        }
        activateSession()
        player.play()
    }

    func pause() {
        player.pause()
        updateNowPlaying()
    }

    func togglePlayPause() {
        isPlaying ? pause() : play()
    }

    func next() {
        guard var queue, queue.hasNext else { return }
        let target = queue.position + 1
        if failure == nil, let second = player.items().dropFirst().first,
           positions[ObjectIdentifier(second)] == target {
            // Already queued (and likely buffered): move on to it.
            closeListen(.skipped)
            player.advanceToNextItem()
            syncToCurrentItem()
            return
        }
        queue.advance()
        self.queue = queue
        load(at: 0, autoplay: isPlaying)
    }

    func previous() {
        guard var queue else { return }
        switch queue.previousAction(elapsed: playhead) {
        case .restart:
            seek(to: 0)
        case .back:
            queue.retreat()
            self.queue = queue
            load(at: 0, autoplay: isPlaying)
        }
    }

    func seek(to seconds: Double) {
        guard player.currentItem != nil else {
            playhead = seconds
            return
        }
        let target = max(0, duration > 0 ? min(seconds, duration) : seconds)
        playhead = target
        player.seek(to: CMTime(seconds: target, preferredTimescale: 600)) { @Sendable [weak self] _ in
            Task { @MainActor in self?.updateNowPlaying() }
        }
        updateNowPlaying()
    }

    func dismissFailure() {
        failure = nil
    }

    /// Stops for good: the host was forgotten or the session closed.
    func shutdown() {
        guard !closed else { return }
        closed = true
        loading?.cancel()
        artTask?.cancel()
        closeListen(.interrupted)
        stopItems()
        queue = nil
        for (command, target) in commandTargets { command.removeTarget(target) }
        commandTargets.removeAll()
        if let timeObserver { player.removeTimeObserver(timeObserver) }
        timeObserver = nil
        observations.removeAll()
        for token in notificationTokens { NotificationCenter.default.removeObserver(token) }
        notificationTokens.removeAll()
        MPNowPlayingInfoCenter.default().nowPlayingInfo = nil
        try? AVAudioSession.sharedInstance().setActive(false, options: .notifyOthersOnDeactivation)
    }

    // MARK: Loading

    /// Replaces the player's items with the queue's current track (and the one
    /// after, so it buffers before it's needed), starting `seconds` in.
    /// `resuming` carries on the same play of the same track.
    private func load(at seconds: Double, autoplay: Bool, resuming: Bool = false) {
        guard let queue else { return }
        generation += 1
        let generation = generation
        loading?.cancel()
        if !resuming { closeListen(failure == nil ? .skipped : .interrupted) }
        stopItems()
        if listen == nil { openListen() }
        failure = nil
        playhead = seconds
        duration = queue.current.durationSeconds ?? 0
        isBuffering = autoplay
        isPlaying = autoplay
        updateNowPlaying()
        let lost = lostBase
        lostBase = nil
        let trackId = queue.current.id
        loading = Task { [weak self] in
            guard let self else { return }
            // A downloaded track starts at once, without the host; the
            // stream loader for the tracks after it comes when the host
            // answers.
            let file = await source(trackId)
            guard generation == self.generation, !closed else { return }
            if let file { start(endpoint: nil, file: file, at: seconds, autoplay: autoplay, generation: generation) }
            if let lost { await transport.forget(base: lost) }
            let endpoint: AudioEndpoint
            do throws(TransportError) {
                endpoint = try await transport.audioEndpoint()
            } catch {
                guard generation == self.generation, file == nil else { return }
                if let failure = PlaybackFailure(error) { fail(failure) }
                return
            }
            guard generation == self.generation, !closed else { return }
            if file != nil {
                attachLoader(endpoint, generation: generation)
                queueNext()
            } else {
                start(endpoint: endpoint, file: nil, at: seconds, autoplay: autoplay, generation: generation)
            }
        }
    }

    /// The downloaded file to play for a track, or nil to stream it. Looked
    /// up off the main actor; a held file missing from disk is recorded so
    /// it downloads again.
    private func source(_ trackId: String) async -> URL? {
        guard let files, !streamOnly.contains(trackId) else { return nil }
        switch await files.resolve(trackId) {
        case .file(let url): return url
        case .missing:
            onMissingFile?()
            return nil
        case .notHeld: return nil
        }
    }

    /// Makes the stream loader for `endpoint`.
    private func attachLoader(_ endpoint: AudioEndpoint, generation: Int) {
        // Failures are tagged with the load that made the loader: one still
        // on its way from an earlier loader must not stop this one.
        loader = StreamLoaderDelegate(loader: StreamLoader(
            fetcher: PinnedAudioFetcher(endpoint: endpoint),
            onFailure: { [weak self] track, failure in
                Task { @MainActor in self?.streamFailed(track, failure, generation: generation) }
            }))
        streamBase = endpoint.base
        streamFailures.removeAll()
    }

    /// Queues the current track (from `file` when downloaded) and the one
    /// after, starting `seconds` in. Without an endpoint only downloaded
    /// tracks can be queued.
    private func start(endpoint: AudioEndpoint?, file: URL?, at seconds: Double, autoplay: Bool, generation: Int) {
        if let endpoint { attachLoader(endpoint, generation: generation) }
        guard let queue else { return }
        enqueue(position: queue.position, file: file)
        queueNext()
        if seconds > 0 {
            player.seek(to: CMTime(seconds: seconds, preferredTimescale: 600))
        }
        if autoplay {
            activateSession()
            player.play()
        }
        syncToCurrentItem()
    }

    /// Looks up the track after the current one, then queues it.
    private func queueNext() {
        guard let queue, queue.hasNext else { return }
        let position = queue.position + 1
        guard preparing != position, !positions.values.contains(position) else { return }
        preparing = position
        let generation = generation
        let trackId = queue.tracks[queue.order[position]].id
        Task { [weak self] in
            guard let self else { return }
            let file = await source(trackId)
            guard generation == self.generation, preparing == position else { return }
            preparing = nil
            guard self.queue?.position == position - 1, !positions.values.contains(position) else { return }
            enqueue(position: position, file: file)
        }
    }

    private func enqueue(position: Int, file: URL?) {
        guard let queue, queue.order.indices.contains(position) else { return }
        let track = queue.tracks[queue.order[position]]
        let asset: AVURLAsset
        if let file {
            asset = AVURLAsset(url: file)
        } else if let loader {
            asset = loader.asset(track: track.id)
        } else {
            return
        }
        let item = AVPlayerItem(asset: asset)
        // The host is on the LAN: a modest buffer is plenty.
        item.preferredForwardBufferDuration = 30
        let id = ObjectIdentifier(item)
        positions[id] = position
        if asset.url.isFileURL { localItems.insert(id) }
        itemObservations[id] = item.observe(\.status) { @Sendable [weak self] item, _ in
            guard item.status == .failed else { return }
            let error = item.error.map { String(describing: $0) } ?? "unknown"
            Task { @MainActor in self?.itemFailed(id, error: error) }
        }
        tapAudio(of: item, asset: asset)
        player.insert(item, after: nil)
    }

    /// Feeds the visualizer from `item`'s decoded audio. The mix can only be
    /// set once the asset knows its audio track.
    private func tapAudio(of item: AVPlayerItem, asset: AVURLAsset) {
        let feed = AudioFeed()
        feed.setAnalysing(visualizers > 0)
        feeds[ObjectIdentifier(item)] = feed
        Task { @MainActor in
            guard let track = try? await asset.loadTracks(withMediaType: .audio).first else { return }
            item.audioMix = feed.mix(for: track)
        }
    }

    /// A visualizer came on screen (`true`) or left it. Each call to show one
    /// is matched by one to hide it.
    func visualizerShown(_ shown: Bool) {
        let was = visualizers > 0
        visualizers = max(0, visualizers + (shown ? 1 : -1))
        guard was != (visualizers > 0) else { return }
        for feed in feeds.values { feed.setAnalysing(visualizers > 0) }
    }

    /// The analyser frame to draw now, and whether music is playing. Nil
    /// bytes when nothing has been analysed for this moment.
    func visualizerFrame() -> (bytes: Data?, playing: Bool) {
        guard let item = player.currentItem, let feed = feeds[ObjectIdentifier(item)] else { return (nil, false) }
        let time = item.currentTime().seconds
        guard time.isFinite else { return (nil, isPlaying) }
        return (feed.frame(at: time), isPlaying)
    }

    /// Empties the player and lets go of the loader, which cancels its requests.
    private func stopItems() {
        listenHeard(false)
        player.pause()
        player.removeAllItems()
        positions.removeAll()
        itemObservations.removeAll()
        localItems.removeAll()
        feeds.removeAll()
        preparing = nil
        if let loader {
            let streams = loader.loader
            streams.queue.async { streams.invalidate() }
        }
        loader = nil
        streamBase = nil
    }

    /// Follows the player onto its current item: the queue moves with it, and
    /// the track after it is queued.
    private func syncToCurrentItem() {
        guard var queue else { return }
        guard let item = player.currentItem else {
            // The last item played to its end. A load or failure empties
            // `positions` with the player, so it's never mistaken for this.
            if !positions.isEmpty, failure == nil { ended() }
            return
        }
        guard let position = positions[ObjectIdentifier(item)] else { return }
        if item.status == .failed {
            // It failed while queued: handle it now that it's current.
            itemFailed(ObjectIdentifier(item), error: item.error.map { String(describing: $0) } ?? "unknown")
            return
        }
        if position != queue.position {
            // `next()` has closed the play it cut short.
            closeListen(.finished)
            queue.move(to: position)
            self.queue = queue
            openListen()
            playhead = 0
            duration = queue.current.durationSeconds ?? 0
        }
        // Forget items the player has moved past.
        let live = Set(player.items().map(ObjectIdentifier.init))
        positions = positions.filter { live.contains($0.key) }
        itemObservations = itemObservations.filter { live.contains($0.key) }
        localItems.formIntersection(live)
        feeds = feeds.filter { live.contains($0.key) }
        queueNext()
        updateNowPlaying()
    }

    private func ended() {
        closeListen(.finished)
        positions.removeAll()
        itemObservations.removeAll()
        localItems.removeAll()
        feeds.removeAll()
        isPlaying = false
        isBuffering = false
        playhead = 0
        updateNowPlaying()
        onEnded?()
    }

    // MARK: Listens

    private func openListen() {
        guard let track = current else { return }
        listen = ListenTimer(trackId: track.id, duration: track.durationSeconds)
        ticksToProgress = Self.progressTicks
        listenHeard(isHeard)
    }

    private func closeListen(_ end: ListenEnd) {
        guard let listen else { return }
        self.listen = nil
        if let listen = listen.listen() { onListen?(listen, end) }
    }

    /// Whether the current item is making sound, as the player says now.
    private var isHeard: Bool {
        player.currentItem != nil && player.timeControlStatus == .playing
    }

    private func listenHeard(_ heard: Bool) {
        guard listen?.setHeard(heard) == true, !heard else { return }
        reportListenProgress()
    }

    private func reportListenProgress() {
        ticksToProgress = Self.progressTicks
        if let listen = listen?.listen() { onListenProgress?(listen) }
    }

    // MARK: Failures

    private func streamFailed(_ track: String, _ failure: StreamFailure, generation: Int) {
        guard !closed, loader != nil, generation == self.generation else { return }
        Self.log.error("stream failed: \(String(describing: failure), privacy: .public)")
        streamFailures[track] = failure
        // The host may have moved: don't stream from this address again
        // without trying the saved ones.
        if failure == .unreachable, let streamBase { lostBase = streamBase }
        if failure.isHostWide, let item = player.currentItem, localItems.contains(ObjectIdentifier(item)) {
            // The downloaded track playing now needs no host: let it play
            // on, and drop the streams queued after it. The next load tries
            // the host again.
            for queued in player.items().dropFirst() where !localItems.contains(ObjectIdentifier(queued)) {
                player.remove(queued)
            }
            if let streams = loader?.loader { streams.queue.async { streams.invalidate() } }
            loader = nil
            streamBase = nil
            return
        }
        // Nothing more can come from this host: stop now, even if the current
        // track is buffered, rather than fail item by item.
        if failure.isHostWide || track == current?.id {
            fail(PlaybackFailure(failure))
        }
    }

    private func itemFailed(_ id: ObjectIdentifier, error: String) {
        guard let position = positions[id], failure == nil, let queue else { return }
        if localItems.contains(id) {
            // A downloaded file that won't play (removed or replaced since it
            // was queued, or damaged): stream the track instead.
            let trackId = queue.tracks[queue.order[position]].id
            Self.log.error("downloaded file failed, streaming: \(error, privacy: .public)")
            streamOnly.insert(trackId)
            if position == queue.position {
                load(at: playhead, autoplay: isPlaying, resuming: true)
            } else if let item = player.items().first(where: { ObjectIdentifier($0) == id }) {
                player.remove(item)
                positions[id] = nil
                itemObservations[id] = nil
                localItems.remove(id)
                queueNext()
            }
            return
        }
        guard position == queue.position else { return }
        Self.log.error("item failed: \(error, privacy: .public)")
        let streamed = current.flatMap { streamFailures[$0.id] }
        fail(streamed.map(PlaybackFailure.init) ?? .unplayable)
    }

    /// Stops cleanly and shows why. The queue stays, so play tries again.
    private func fail(_ failure: PlaybackFailure) {
        loading?.cancel()
        let at = playhead
        stopItems()
        playhead = at
        isPlaying = false
        isBuffering = false
        self.failure = failure
        updateNowPlaying()
        if failure == .unauthorized { onUnauthorized?() }
    }

    // MARK: Observing

    private func observePlayer() {
        timeObserver = player.addPeriodicTimeObserver(
            forInterval: CMTime(value: 1, timescale: 2), queue: .main
        ) { [weak self] time in
            MainActor.assumeIsolated { self?.tick(time) }
        }
        observations.append(player.observe(\.timeControlStatus) { @Sendable [weak self] player, _ in
            let status = player.timeControlStatus
            let reason = player.reasonForWaitingToPlay?.rawValue
            Task { @MainActor in self?.statusChanged(status, waitingFor: reason) }
        })
        observations.append(player.observe(\.currentItem) { @Sendable [weak self] _, _ in
            Task { @MainActor in self?.syncToCurrentItem() }
        })
    }

    private func tick(_ time: CMTime) {
        guard player.currentItem != nil else { return }
        if time.seconds.isFinite {
            playhead = time.seconds
            // Nothing draws the current item's frames, which would drop the old audio.
            if visualizers == 0, let item = player.currentItem {
                feeds[ObjectIdentifier(item)]?.played(to: time.seconds)
            }
        }
        if let seconds = player.currentItem?.duration.seconds, seconds.isFinite, seconds > 0, seconds != duration {
            duration = seconds
            if listen?.duration == nil { listen?.duration = seconds }
            updateNowPlaying()
        }
        if listen?.isHeard == true {
            ticksToProgress -= 1
            if ticksToProgress <= 0 { reportListenProgress() }
        }
    }

    private func statusChanged(_ status: AVPlayer.TimeControlStatus, waitingFor reason: String?) {
        // The status now, not the one this call was made for: a track may
        // have taken over since.
        listenHeard(isHeard)
        guard player.currentItem != nil else { return }
        switch status {
        case .playing:
            isPlaying = true
            isBuffering = false
        case .waitingToPlayAtSpecifiedRate:
            isPlaying = true
            isBuffering = true
            // Logged to catch the AirPlay spinner the spike saw once.
            Self.log.info("waiting: \(reason ?? "none", privacy: .public)")
        case .paused:
            isPlaying = false
            isBuffering = false
        @unknown default:
            break
        }
        updateNowPlaying()
    }

    private func showPlayhead() {
        if !inBackground, elapsed != playhead { elapsed = playhead }
    }

    private func observeSession() {
        let center = NotificationCenter.default
        notificationTokens.append(center.addObserver(
            forName: UIApplication.didEnterBackgroundNotification, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.inBackground = true }
        })
        notificationTokens.append(center.addObserver(
            forName: UIApplication.willEnterForegroundNotification, object: nil, queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated {
                self?.inBackground = false
                self?.showPlayhead()
            }
        })
        notificationTokens.append(center.addObserver(
            forName: AVAudioSession.interruptionNotification, object: nil, queue: .main
        ) { [weak self] note in
            let type = (note.userInfo?[AVAudioSessionInterruptionTypeKey] as? UInt)
                .flatMap(AVAudioSession.InterruptionType.init(rawValue:))
            let options = AVAudioSession.InterruptionOptions(
                rawValue: (note.userInfo?[AVAudioSessionInterruptionOptionKey] as? UInt) ?? 0)
            MainActor.assumeIsolated { self?.interrupted(type, options: options) }
        })
        notificationTokens.append(center.addObserver(
            forName: AVAudioSession.routeChangeNotification, object: nil, queue: .main
        ) { [weak self] note in
            let reason = (note.userInfo?[AVAudioSessionRouteChangeReasonKey] as? UInt)
                .flatMap(AVAudioSession.RouteChangeReason.init(rawValue:))
            MainActor.assumeIsolated { self?.routeChanged(reason) }
        })
        notificationTokens.append(center.addObserver(
            forName: AVPlayerItem.failedToPlayToEndTimeNotification, object: nil, queue: .main
        ) { [weak self] note in
            guard let item = note.object as? AVPlayerItem else { return }
            let id = ObjectIdentifier(item)
            let error = (note.userInfo?[AVPlayerItemFailedToPlayToEndTimeErrorKey] as? NSError)
                .map { "\($0.domain) \($0.code)" } ?? "unknown"
            MainActor.assumeIsolated { self?.itemFailed(id, error: error) }
        })
    }

    private func interrupted(_ type: AVAudioSession.InterruptionType?, options: AVAudioSession.InterruptionOptions) {
        switch type {
        case .began:
            // The system paused us; resume afterwards only if we were playing.
            resumeAfterInterruption = isPlaying
            isPlaying = false
            listenHeard(false)
            updateNowPlaying()
        case .ended:
            if resumeAfterInterruption, options.contains(.shouldResume) { play() }
            resumeAfterInterruption = false
        default:
            break
        }
    }

    private func routeChanged(_ reason: AVAudioSession.RouteChangeReason?) {
        let outputs = AVAudioSession.sharedInstance().currentRoute.outputs
            .map(\.portType.rawValue).joined(separator: ", ")
        Self.log.info("route change \(reason?.rawValue ?? 0, privacy: .public) to \(outputs, privacy: .public)")
        // Headphones unplugged (or a Bluetooth device gone): pause rather than
        // carry on out loud.
        if reason == .oldDeviceUnavailable { pause() }
    }

    private func activateSession() {
        let session = AVAudioSession.sharedInstance()
        do {
            try session.setCategory(.playback, mode: .default, policy: .longFormAudio)
            try session.setActive(true)
        } catch {
            Self.log.error("audio session: \(String(describing: error), privacy: .public)")
        }
    }

    // MARK: Lock screen and Control Center

    private func setUpRemoteCommands() {
        let center = MPRemoteCommandCenter.shared()
        func on(_ command: MPRemoteCommand, _ action: @escaping @MainActor (Player, MPRemoteCommandEvent) -> Bool) {
            let target = command.addTarget { [weak self] event in
                MainActor.assumeIsolated {
                    guard let self else { return .commandFailed }
                    return action(self, event) ? .success : .commandFailed
                }
            }
            commandTargets.append((command, target))
        }
        on(center.playCommand) { player, _ in player.play(); return true }
        on(center.pauseCommand) { player, _ in player.pause(); return true }
        on(center.togglePlayPauseCommand) { player, _ in player.togglePlayPause(); return true }
        on(center.nextTrackCommand) { player, _ in
            guard player.queue?.hasNext == true else { return false }
            player.next()
            return true
        }
        on(center.previousTrackCommand) { player, _ in player.previous(); return true }
        on(center.changePlaybackPositionCommand) { player, event in
            guard let event = event as? MPChangePlaybackPositionCommandEvent else { return false }
            player.seek(to: event.positionTime)
            return true
        }
    }

    private func updateNowPlaying() {
        let center = MPNowPlayingInfoCenter.default()
        guard let track = current, !closed else {
            center.nowPlayingInfo = nil
            return
        }
        let commands = MPRemoteCommandCenter.shared()
        commands.nextTrackCommand.isEnabled = queue?.hasNext == true
        var info: [String: Any] = [
            MPMediaItemPropertyTitle: track.title,
            MPMediaItemPropertyArtist: DisplayName.artist(track.artist),
            MPMediaItemPropertyAlbumTitle: DisplayName.album(track.album),
            MPMediaItemPropertyPlaybackDuration: duration,
            MPNowPlayingInfoPropertyElapsedPlaybackTime: playhead,
            MPNowPlayingInfoPropertyPlaybackRate: isPlaying && !isBuffering ? 1.0 : 0.0,
            MPNowPlayingInfoPropertyMediaType: MPNowPlayingInfoMediaType.audio.rawValue,
        ]
        let hash = artworkHash(track)
        if let hash, let art = nowPlayingArt, art.hash == hash {
            info[MPMediaItemPropertyArtwork] = art.artwork
        } else if let hash {
            loadArtwork(hash)
        }
        center.nowPlayingInfo = info
    }

    /// The lock screen's artwork for `image`. MediaPlayer calls the handler
    /// on its own queue, so it must not be main-actor isolated (as a closure
    /// written in this class would be): Swift 6 traps on the isolation check.
    nonisolated static func artwork(_ image: UIImage) -> MPMediaItemArtwork {
        MPMediaItemArtwork(boundsSize: image.size) { @Sendable _ in image }
    }

    /// Finds the cover in the local artwork cache (fetching the large size
    /// only if no size is saved), then shows it on the lock screen.
    private func loadArtwork(_ hash: String) {
        guard artRequested != hash, let key = ArtworkKey(hash: hash, size: .large) else { return }
        artTask?.cancel()
        artRequested = hash
        let store = artwork
        artTask = Task { [weak self] in
            var image = await store.nearest(key)
            if image == nil || store.isSaved(key) { image = await store.image(key) ?? image }
            guard let image, !Task.isCancelled, let self else { return }
            let art = Self.artwork(image)
            nowPlayingArt = (hash, art)
            if current.flatMap(artworkHash) == hash { updateNowPlaying() }
            if let colors = swatchCache[hash] {
                artSwatches = (hash, colors)
                return
            }
            let colors = await Task.detached(priority: .utility) { Self.swatches(of: image) }.value
            guard !Task.isCancelled else { return }
            swatchCache[hash] = colors
            artSwatches = (hash, colors)
        }
    }

    /// The current track's cover colours for visualizers; empty while its
    /// cover loads, and when it has none or none usable.
    var currentArtSwatches: [String] {
        guard let art = artSwatches, current.flatMap(artworkHash) == art.hash else { return [] }
        return art.colors
    }

    /// The cover's swatches, from a copy of it drawn at most 128 px on its
    /// longest side (64 KB, the size `spiral_appearance` samples at), so a
    /// large cover is never quantized whole. Runs off the main actor.
    nonisolated static func swatches(of image: UIImage) -> [String] {
        guard let cg = image.cgImage, cg.width > 0, cg.height > 0 else { return [] }
        // spiral_appearance's ART_SAMPLE_SIDE: anything larger it samples down.
        let side = 128.0
        let scale = min(1, side / Double(max(cg.width, cg.height)))
        let width = max(1, Int((Double(cg.width) * scale).rounded()))
        let height = max(1, Int((Double(cg.height) * scale).rounded()))
        var pixels = [UInt8](repeating: 0, count: width * height * 4)
        let drawn = pixels.withUnsafeMutableBytes { buffer -> Bool in
            guard let context = CGContext(
                data: buffer.baseAddress, width: width, height: height, bitsPerComponent: 8,
                bytesPerRow: width * 4, space: CGColorSpace(name: CGColorSpace.sRGB)!,
                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
            else { return false }
            context.interpolationQuality = .medium
            context.draw(cg, in: CGRect(x: 0, y: 0, width: width, height: height))
            return true
        }
        guard drawn else { return [] }
        // CoreGraphics premultiplies; the swatches are picked from straight colour.
        for at in stride(from: 0, to: pixels.count, by: 4) {
            let alpha = Int(pixels[at + 3])
            guard alpha > 0, alpha < 255 else { continue }
            for channel in 0..<3 {
                pixels[at + channel] = UInt8(min(255, (Int(pixels[at + channel]) * 255 + alpha / 2) / alpha))
            }
        }
        return visualizerArtSwatches(rgba: Data(pixels), width: UInt32(width), height: UInt32(height))
    }
}

/// Cover swatches by art hash, for the last `limit` covers picked.
struct SwatchCache {
    let limit: Int
    private var colors: [String: [String]] = [:]
    private var order: [String] = []

    init(limit: Int = 64) {
        self.limit = max(1, limit)
    }

    subscript(hash: String) -> [String]? {
        get { colors[hash] }
        set {
            guard let newValue else {
                colors[hash] = nil
                order.removeAll { $0 == hash }
                return
            }
            if colors.updateValue(newValue, forKey: hash) == nil { order.append(hash) }
            while order.count > limit { colors[order.removeFirst()] = nil }
        }
    }
}
