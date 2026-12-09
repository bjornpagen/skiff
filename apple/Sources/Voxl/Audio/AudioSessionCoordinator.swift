@preconcurrency import AVFoundation
import Foundation
import Synchronization
import VoxlWire

/// Process-wide `AVAudioSession` mode uniquely determined by whether desktop playback and/or
/// microphone capture are currently running.
public enum AudioSessionMode: Equatable, Sendable {
    case inactive
    case playback
    case playAndRecord

    /// Derives the single valid audio session mode from active client flags.
    public init(playerRunning: Bool, micRunning: Bool) {
        switch (playerRunning, micRunning) {
        case (false, false): self = .inactive
        case (true, false): self = .playback
        case (_, true): self = .playAndRecord
        }
    }
}

/// Coordinates the shared `AVAudioSession` across `AudioPlayer` and `MicCapture` so category
/// upgrades/downgrades are serialized and stopping the last active audio client unconditionally
/// deactivates `AVAudioSession`.
public final class AudioSessionCoordinator: Sendable {
    private struct State: Sendable {
        var playerRunning = false
        var micRunning = false
        var mode: AudioSessionMode = .inactive
    }

    /// Shared production coordinator driving `AVAudioSession.sharedInstance()` on iOS/iPadOS.
    public static let shared = AudioSessionCoordinator(apply: AudioSessionCoordinator.applyPlatformMode)

    private let state = Mutex(State())
    private let applyMode: @Sendable (AudioSessionMode) throws -> Void

    public init(apply: @escaping @Sendable (AudioSessionMode) throws -> Void) {
        self.applyMode = apply
    }

    public var mode: AudioSessionMode {
        state.withLock { $0.mode }
    }

    /// Activates playback mode if needed; leaves state unchanged if activating fails.
    public func activatePlayer() throws {
        try state.withLock { state in
            let next = AudioSessionMode(playerRunning: true, micRunning: state.micRunning)
            if next != state.mode {
                try applyMode(next)
            }
            state.playerRunning = true
            state.mode = next
        }
    }

    /// Deactivates playback; transitions to `.inactive` (calling `setActive(false, ...)`) when mic
    /// is also inactive.
    public func deactivatePlayer() {
        state.withLock { state in
            let next = AudioSessionMode(playerRunning: false, micRunning: state.micRunning)
            state.playerRunning = false
            if next != state.mode {
                try? applyMode(next)
                state.mode = next
            }
        }
    }

    /// Activates play-and-record mode if needed; leaves state unchanged if activating fails.
    public func activateMic() throws {
        try state.withLock { state in
            let next = AudioSessionMode(playerRunning: state.playerRunning, micRunning: true)
            if next != state.mode {
                try applyMode(next)
            }
            state.micRunning = true
            state.mode = next
        }
    }

    /// Deactivates mic; downgrades to `.playback` if desktop playback is still running, or
    /// deactivates `AVAudioSession` completely (`.inactive`) otherwise.
    public func deactivateMic() {
        state.withLock { state in
            let next = AudioSessionMode(playerRunning: state.playerRunning, micRunning: false)
            state.micRunning = false
            if next != state.mode {
                try? applyMode(next)
                state.mode = next
            }
        }
    }

    #if os(iOS)
        /// Preferred Core Audio IO buffer durations matched to the protocol's Opus frame sizes:
        /// 10 ms (480 samples / 48 kHz) for desktop playback and 20 ms (960 samples / 48 kHz) for
        /// microphone capture.
        private static let playbackIOBufferDuration: TimeInterval =
            Double(AudioSamples.ms10.count) / OpusFormat.sampleRate
        private static let captureIOBufferDuration: TimeInterval =
            Double(MicCapture.frameLength) / OpusFormat.sampleRate

        private static func applyPlatformMode(_ mode: AudioSessionMode) throws {
            let session = AVAudioSession.sharedInstance()
            switch mode {
            case .inactive:
                try? session.setActive(false, options: .notifyOthersOnDeactivation)
            case .playback:
                try session.setCategory(
                    .playback,
                    mode: .default,
                    options: [.mixWithOthers])
                try session.setPreferredSampleRate(OpusFormat.sampleRate)
                try session.setPreferredIOBufferDuration(Self.playbackIOBufferDuration)
                try session.setActive(true)
            case .playAndRecord:
                try session.setCategory(
                    .playAndRecord,
                    mode: .voiceChat,
                    options: [.defaultToSpeaker, .allowBluetoothHFP])
                try session.setPreferredSampleRate(OpusFormat.sampleRate)
                try session.setPreferredIOBufferDuration(Self.captureIOBufferDuration)
                try session.setActive(true)
            }
        }
    #else
        private static func applyPlatformMode(_ mode: AudioSessionMode) throws {
            _ = mode
        }
    #endif
}
