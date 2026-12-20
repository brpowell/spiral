import AVFoundation

/// The reveal's jingle: the desktop's synthesised sounds, rendered to
/// `RevealJingle.m4a` by the Spiral Logo Motion Lab (Sound design › Export
/// jingle, then `scripts/import-jingle.sh`). Sample 0 is beat 0, so it starts
/// together with the animation.
///
/// Plays as ambient sound: the ring/silent switch silences it, and it mixes
/// with whatever else is playing instead of stopping it.
@MainActor
final class RevealJingle {
    /// The file is the desktop's mix, which peaks near full scale (the click):
    /// too loud from a phone held close. 0.4 is about 8 dB down.
    static let volume: Float = 0.4

    private let player: AVAudioPlayer?

    init(bundle: Bundle = .main) {
        player = bundle.url(forResource: "RevealJingle", withExtension: "m4a")
            .flatMap { try? AVAudioPlayer(contentsOf: $0) }
        player?.volume = Self.volume
        // Decodes ahead, so play() starts on the first frame of the reveal.
        player?.prepareToPlay()
    }

    func play() {
        guard let player else { return }
        let session = AVAudioSession.sharedInstance()
        // The library's player owns the session while music plays: join it as is.
        if session.category != .playback {
            try? session.setCategory(.ambient)
            try? session.setActive(true)
        }
        player.currentTime = 0
        player.play()
    }

    func stop() {
        player?.stop()
    }
}
