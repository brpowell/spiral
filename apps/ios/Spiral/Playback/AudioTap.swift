import AVFoundation
import MediaToolbox
import OSLog
import SpiralCore
import os

/// Visualizer audio for one player item: an `MTAudioProcessingTap` on the
/// item's audio mix hands each decoded buffer, as mono, to a Rust
/// `AudioFrameTimeline` with the item time it plays at. The visualizer draws
/// the frame for the player's current time.
///
/// The tap sees audio when it is decoded, not when it is heard: about 190 ms
/// early on the speaker, and over AirPlay up to two minutes early, in bursts.
/// That is why frames are keyed by time, and why the tap runs whether or not
/// a visualizer is on screen: one opened mid-song over AirPlay would otherwise
/// have nothing to draw until the tap caught up. With no visualizer on screen
/// the feed only keeps the audio from just before the playhead on, and
/// analyses it when one appears.
final class AudioFeed: Sendable {
    private struct Format {
        var sampleRate: Double = 0
        var interleaved = false
        var timeline: AudioFrameTimeline?
        var analysing = true
    }

    private let state = OSAllocatedUnfairLock(initialState: Format())
    /// Analyses what a feed kept while no visualizer was on screen, off the main thread.
    private static let catchUpQueue = DispatchQueue(label: "com.spiralpowered.music.audio-feed", qos: .userInitiated)

    /// Whether a visualizer is on screen to draw this feed. Off, the analyser
    /// (the FFT, a few ms a second) doesn't run; on again, the audio kept
    /// meanwhile is analysed in pieces, so the frames for what's playing come
    /// back within a moment.
    func setAnalysing(_ analysing: Bool) {
        let timeline = state.withLock {
            $0.analysing = analysing
            return $0.timeline
        }
        guard let timeline else { return }
        timeline.setAnalysing(analysing: analysing)
        if analysing { Self.catchUp(timeline) }
    }

    /// Playback reached `time` while no visualizer is on screen: audio from
    /// more than a moment before it needn't be kept.
    func played(to time: Double) {
        guard time.isFinite, let timeline = state.withLock({ $0.timeline }) else { return }
        timeline.dropBefore(time: time)
    }

    private static func catchUp(_ timeline: AudioFrameTimeline) {
        // A few frames at a time, so the tap and the visualizer never wait long for the lock.
        catchUpQueue.async { while timeline.catchUp(maxFrames: 30) {} }
    }

    /// The frame to draw at `time` seconds into the item. Drops frames more
    /// than a second behind, which can't be drawn again.
    func frame(at time: Double) -> Data? {
        guard let timeline = state.withLock({ $0.timeline }) else { return nil }
        timeline.dropBefore(time: time - 1)
        return timeline.frameAt(time: time)
    }

    fileprivate func prepare(_ format: AudioStreamBasicDescription) {
        let float = format.mFormatID == kAudioFormatLinearPCM && format.mFormatFlags & kAudioFormatFlagIsFloat != 0
            && format.mBitsPerChannel == 32
        state.withLock {
            $0.sampleRate = format.mSampleRate
            $0.interleaved = format.mFormatFlags & kAudioFormatFlagIsNonInterleaved == 0
            // Anything but float PCM isn't analysed: the visualizer draws silence.
            let timeline = float ? AudioFrameTimeline(sampleRate: format.mSampleRate) : nil
            timeline?.setAnalysing(analysing: $0.analysing)
            $0.timeline = timeline
        }
    }

    fileprivate func unprepare() {
        state.withLock { $0.timeline = nil }
    }

    /// On the tap's thread.
    fileprivate func append(_ list: UnsafeMutablePointer<AudioBufferList>, frames count: Int, start: CMTime) {
        let (timeline, interleaved) = state.withLock { ($0.timeline, $0.interleaved) }
        guard let timeline, count > 0, start.isValid, start.isNumeric else { return }
        let buffers = UnsafeMutableAudioBufferListPointer(list)
        var mono = [Float](repeating: 0, count: count)
        if interleaved, let buffer = buffers.first, let data = buffer.mData {
            let channels = max(1, Int(buffer.mNumberChannels))
            guard Int(buffer.mDataByteSize) >= count * channels * MemoryLayout<Float>.size else { return }
            let samples = data.assumingMemoryBound(to: Float.self)
            for i in 0..<count {
                var sum: Float = 0
                for c in 0..<channels { sum += samples[i * channels + c] }
                mono[i] = sum / Float(channels)
            }
        } else {
            let share = 1 / Float(max(1, buffers.count))
            for buffer in buffers {
                guard let data = buffer.mData, Int(buffer.mDataByteSize) >= count * MemoryLayout<Float>.size
                else { continue }
                let samples = data.assumingMemoryBound(to: Float.self)
                for i in 0..<count { mono[i] += samples[i] * share }
            }
        }
        timeline.push(samples: mono, start: start.seconds)
    }

    /// An audio mix for `track` whose tap feeds this. Nil if the tap can't be made.
    func mix(for track: AVAssetTrack) -> AVAudioMix? {
        var callbacks = MTAudioProcessingTapCallbacks(
            version: kMTAudioProcessingTapCallbacksVersion_0,
            clientInfo: Unmanaged.passRetained(self).toOpaque(),
            init: { _, clientInfo, storageOut in
                storageOut.pointee = clientInfo
            },
            finalize: { tap in
                Unmanaged<AudioFeed>.fromOpaque(MTAudioProcessingTapGetStorage(tap)).release()
            },
            prepare: { tap, _, format in
                Unmanaged<AudioFeed>.fromOpaque(MTAudioProcessingTapGetStorage(tap))
                    .takeUnretainedValue().prepare(format.pointee)
            },
            unprepare: { tap in
                Unmanaged<AudioFeed>.fromOpaque(MTAudioProcessingTapGetStorage(tap))
                    .takeUnretainedValue().unprepare()
            },
            process: { tap, frames, _, bufferList, framesOut, flagsOut in
                var range = CMTimeRange()
                let status = MTAudioProcessingTapGetSourceAudio(tap, frames, bufferList, flagsOut, &range, framesOut)
                guard status == noErr else { return }
                Unmanaged<AudioFeed>.fromOpaque(MTAudioProcessingTapGetStorage(tap))
                    .takeUnretainedValue().append(bufferList, frames: framesOut.pointee, start: range.start)
            })
        var tap: MTAudioProcessingTap?
        let status = MTAudioProcessingTapCreate(
            kCFAllocatorDefault, &callbacks, kMTAudioProcessingTapCreationFlag_PostEffects, &tap)
        guard status == noErr, let tap else {
            // The tap never took ownership of the retain above.
            Unmanaged.passUnretained(self).release()
            Self.log.error("audio tap: MTAudioProcessingTapCreate failed \(status)")
            return nil
        }
        let params = AVMutableAudioMixInputParameters(track: track)
        params.audioTapProcessor = tap
        let mix = AVMutableAudioMix()
        mix.inputParameters = [params]
        return mix
    }

    private static let log = Logger(subsystem: "com.spiralpowered.music", category: "playback")
}
