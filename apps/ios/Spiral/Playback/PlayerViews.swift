import AVKit
import SpiralCore
import SwiftUI

/// The bar above the tab bar while something is queued: the track, play or
/// pause, and next. A tap opens Now Playing.
struct MiniPlayer: View {
    let player: Player
    let library: LibraryModel
    let open: () -> Void
    @Environment(\.theme) private var theme

    var body: some View {
        if let track = player.current {
            HStack(spacing: 12) {
                Button(action: open) {
                    HStack(spacing: 12) {
                        ArtworkImage(hash: library.artwork(for: track), size: .small)
                            .frame(width: 44, height: 44)
                        VStack(alignment: .leading, spacing: 2) {
                            Text(track.title).lineLimit(1)
                            if player.failure != nil {
                                Text("Playback stopped")
                                    .themeFont(.footnote)
                                    .foregroundStyle(theme.warning)
                            } else {
                                Text(DisplayName.artist(track.artist))
                                    .themeFont(.footnote)
                                    .foregroundStyle(theme.textSecondary)
                                    .lineLimit(1)
                            }
                        }
                        Spacer(minLength: 0)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(Text("Now Playing: \(track.title)"))
                PlayPauseButton(player: player, font: .title2)
                Button { player.next() } label: {
                    Image(systemName: "forward.fill").font(.title3)
                }
                .disabled(player.queue?.hasNext != true)
                .accessibilityLabel(Text("Next"))
            }
            .padding(.horizontal)
            .padding(.vertical, 8)
            .foregroundStyle(theme.text)
            .background(theme.surface)
            .overlay(alignment: .top) { theme.border.frame(height: 1) }
            .tint(theme.text)
            .accessibilityIdentifier("miniPlayer")
        }
    }
}

struct PlayPauseButton: View {
    let player: Player
    let font: Font

    var body: some View {
        Button { player.togglePlayPause() } label: {
            ZStack {
                Image(systemName: player.isPlaying ? "pause.fill" : "play.fill")
                    .opacity(player.isBuffering ? 0 : 1)
                if player.isBuffering { ProgressView() }
            }
            .font(font)
            .frame(width: 44, height: 44)
        }
        .accessibilityLabel(player.isPlaying ? Text("Pause") : Text("Play"))
    }
}

/// The current track full screen: cover, scrubber, controls, AirPlay.
struct NowPlayingView: View {
    let player: Player
    let library: LibraryModel
    let customization: Customization
    let hostName: String
    @Environment(\.theme) private var theme
    @Environment(\.dismiss) private var dismiss
    /// The visualizer in place of the cover.
    @AppStorage("nowPlaying.visualizer") private var showsVisualizer = false
    /// The scrubber's position while it's being dragged.
    @State private var scrubbing: Double?

    var body: some View {
        VStack(spacing: 24) {
            Capsule()
                .fill(theme.textMuted)
                .frame(width: 36, height: 5)
                .padding(.top, 8)
            if let track = player.current {
                Group {
                    if showsVisualizer {
                        VisualizerView(player: player, customization: customization)
                            .clipShape(RoundedRectangle(cornerRadius: 8))
                            .accessibilityLabel(Text("Visualizer"))
                            .accessibilityIdentifier("visualizer")
                    } else {
                        ArtworkImage(hash: library.artwork(for: track), size: .large)
                            .shadow(radius: 12, y: 6)
                    }
                }
                .aspectRatio(1, contentMode: .fit)
                .frame(maxWidth: 360)
                VStack(spacing: 4) {
                    Text(track.title).themeFont(.title3, weight: 600).lineLimit(2)
                    Text("\(DisplayName.artist(track.artist)) · \(DisplayName.album(track.album))")
                        .foregroundStyle(theme.textSecondary)
                        .lineLimit(1)
                }
                .multilineTextAlignment(.center)
                if let failure = player.failure {
                    Label(failure.message(host: hostName), systemImage: "exclamationmark.triangle")
                        .themeFont(.footnote)
                        .foregroundStyle(theme.warning)
                        .accessibilityIdentifier("playbackFailure")
                }
                scrubber
                controls
                HStack(spacing: 40) {
                    Button { showsVisualizer.toggle() } label: {
                        Image(systemName: showsVisualizer ? "waveform.circle.fill" : "waveform.circle")
                            .font(.title2)
                    }
                    .accessibilityLabel(Text(showsVisualizer ? "Show Cover" : "Show Visualizer"))
                    .accessibilityIdentifier("visualizerToggle")
                    AirPlayButton(color: theme.text, activeColor: theme.accent)
                        .frame(width: 44, height: 44)
                }
            } else {
                Spacer()
                ContentUnavailableView("Nothing Playing", systemImage: "music.note")
            }
            Spacer(minLength: 0)
        }
        .padding(.horizontal, 24)
        .foregroundStyle(theme.text)
        .tint(theme.text)
        .presentationBackground(theme.pageFill)
        .presentationDragIndicator(.hidden)
    }

    private var scrubber: some View {
        let duration = max(player.duration, 0)
        let position = scrubbing ?? min(player.elapsed, duration)
        return VStack(spacing: 4) {
            Slider(
                value: Binding(get: { position }, set: { scrubbing = $0 }),
                in: 0...max(duration, 1)
            ) { editing in
                if !editing, let scrubbing {
                    player.seek(to: scrubbing)
                    self.scrubbing = nil
                }
            }
            .disabled(duration <= 0)
            .accessibilityLabel(Text("Position"))
            HStack {
                Text(Self.time(position))
                Spacer()
                Text(verbatim: "-" + Self.time(max(duration - position, 0)))
            }
            .themeFont(.caption1)
            .monospacedDigit()
            .foregroundStyle(theme.textSecondary)
        }
    }

    private var controls: some View {
        HStack(spacing: 40) {
            Button { player.previous() } label: {
                Image(systemName: "backward.fill").font(.title)
            }
            .accessibilityLabel(Text("Previous"))
            PlayPauseButton(player: player, font: .largeTitle)
            Button { player.next() } label: {
                Image(systemName: "forward.fill").font(.title)
            }
            .disabled(player.queue?.hasNext != true)
            .accessibilityLabel(Text("Next"))
        }
    }

    static func time(_ seconds: Double) -> String {
        Duration.seconds(seconds.isFinite ? seconds : 0).formatted(.time(pattern: .minuteSecond))
    }
}

/// The system's AirPlay and output picker.
struct AirPlayButton: UIViewRepresentable {
    /// The icon, and the icon while playing elsewhere.
    let color: Color
    let activeColor: Color

    func makeUIView(context: Context) -> AVRoutePickerView {
        let view = AVRoutePickerView()
        view.prioritizesVideoDevices = false
        updateUIView(view, context: context)
        return view
    }

    func updateUIView(_ view: AVRoutePickerView, context: Context) {
        view.tintColor = UIColor(color)
        view.activeTintColor = UIColor(activeColor)
    }
}

/// Play and Shuffle for a whole list, above its tracks.
struct PlayAllButtons: View {
    let tracks: [TrackInfo]
    @Environment(\.play) private var play

    var body: some View {
        HStack(spacing: 12) {
            Button { play(tracks, startingAt: 0) } label: {
                Label("Play", systemImage: "play.fill").frame(maxWidth: .infinity)
            }
            Button { play.shuffle(tracks) } label: {
                Label("Shuffle", systemImage: "shuffle").frame(maxWidth: .infinity)
            }
        }
        .buttonStyle(.bordered)
        .disabled(tracks.isEmpty)
        .listRowSeparator(.hidden)
    }
}
