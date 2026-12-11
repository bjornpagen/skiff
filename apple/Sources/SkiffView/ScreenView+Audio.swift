#if canImport(UIKit)
    import AVFoundation
    import Skiff
    import SkiffWire
    import UIKit

    extension ScreenView {
        /// Applies the session's Settings preferences for desktop audio (OFF by default) and
        /// microphone forwarding (OFF by default). Audio & mic controls live in Settings rather
        /// than floating side buttons over the desktop.
        func configureAudioPreferences(
            audioEnabled: Bool,
            micEnabled: Bool,
            liveSync: Bool = false
        ) {
            audioState.applyPreference(
                enabled: audioEnabled,
                inBackground: sceneActivity == .background)
            switch audioState {
            case .enabled:
                if liveSync {
                    audioPlayer.setMuted(false)
                    tell([.wantsAudio(true)])
                }
            case .muted:
                audioPlayer.setMuted(true)
                audioPlayer.stop()
                if liveSync {
                    tell([.wantsAudio(false)])
                }
            case .backgroundSilenced:
                audioPlayer.setMuted(true)
                audioPlayer.stop()
            case .unavailable(restoreOnReconnect: true):
                if liveSync, sceneActivity != .background {
                    tell([.wantsAudio(true)])
                }
            case .unavailable(restoreOnReconnect: false):
                audioPlayer.setMuted(true)
                audioPlayer.stop()
                if liveSync {
                    tell([.wantsAudio(false)])
                }
            }
            if micEnabled {
                if case .off = micState {
                    micState.transition(to: .requested)
                    if liveSync, case .open = running {
                        say([.mic(.on)])
                    }
                }
            } else {
                let wasActive = micState.isWanted || micCapture.isRunning
                if case .unavailable = micState {
                    // keep unavailable until session reconnect
                } else {
                    micState.transition(to: .off)
                }
                micCapture.stop()
                if liveSync, wasActive {
                    say([.mic(.off)])
                }
            }
        }

        /// Immediately silences mic & audio when entering background so no hot microphone or
        /// audio stream persists during the 30 s unlocked background grace window.
        func silenceAudioForBackground() {
            let hadMic = micState.isWanted || micCapture.isRunning
            switch micState {
            case .unavailable:
                break
            case .off, .requested, .awaitingPermission, .capturing:
                micState.transition(to: .off)
            }
            if hadMic {
                micCapture.stop()
                say([.mic(.off)])
            }

            audioPlayer.setMuted(true)
            audioPlayer.stop()
            if audioState.silenceForBackground() {
                tell([.wantsAudio(false)])
            }
        }

        /// Resumes desktop audio when returning to foreground if it is still enabled.
        func resumeAudioForForeground() {
            guard audioState.resumeForForeground() else { return }
            if audioState == .enabled {
                audioPlayer.setMuted(false)
            }
            tell([.wantsAudio(true)])
        }

        func updateAudioStatus(_ status: AudioStatus, sessionID: UInt64) {
            guard running.activeSession?.id == sessionID else { return }
            switch status {
            case .unavailable:
                audioState = .unavailable(restoreOnReconnect: audioState.isControlLit)
                audioPlayer.setMuted(true)
                audioPlayer.stop()
            case .off, .active:
                if case .unavailable(let restore) = audioState {
                    if restore {
                        audioState = sceneActivity == .background ? .backgroundSilenced : .enabled
                        if audioState == .enabled {
                            audioPlayer.setMuted(false)
                        }
                    } else {
                        audioState = .muted
                    }
                }
            }
        }

        func updateMicStatus(_ status: AudioStatus, sessionID: UInt64) {
            guard running.activeSession?.id == sessionID else { return }
            switch (micState, status) {
            case (_, .unavailable):
                micState.transition(to: .unavailable)
                micCapture.stop()
            case (.unavailable, .off), (.unavailable, .active):
                micState.transition(to: .off)
                micCapture.stop()
            case (.requested, .active):
                requestAndStartMicCapture(sessionID: sessionID)
            case (.requested, .off):
                // Ignore stale initial `.off` status that crossed with our in-flight `Up.mic(.on)`.
                break
            case (.awaitingPermission, .active), (.capturing, .active):
                break
            case (.awaitingPermission, .off), (.capturing, .off):
                micState.transition(to: .off)
                micCapture.stop()
            case (.off, .off), (.off, .active):
                micCapture.stop()
            }
        }

        private func requestAndStartMicCapture(sessionID: UInt64) {
            guard !micCapture.isRunning else {
                micState.transition(to: .capturing(sessionID: sessionID))
                return
            }
            switch AVAudioApplication.shared.recordPermission {
            case .granted:
                startMicCaptureDirect(sessionID: sessionID)
            case .denied:
                micState.transition(to: .off)
                say([.mic(.off)])
            case .undetermined:
                let task = Task { [weak self] in
                    let granted = await AVAudioApplication.requestRecordPermission()
                    guard !Task.isCancelled, let self,
                        case .awaitingPermission(let pendingID, _) = self.micState,
                        pendingID == sessionID,
                        case .open(let active) = self.running,
                        active.id == sessionID
                    else { return }
                    if granted {
                        self.startMicCaptureDirect(sessionID: sessionID)
                    } else {
                        self.micState.transition(to: .off)
                        self.say([.mic(.off)])
                    }
                }
                micState.transition(to: .awaitingPermission(sessionID: sessionID, task: task))
            @unknown default:
                micState.transition(to: .off)
                say([.mic(.off)])
            }
        }

        private func startMicCaptureDirect(sessionID: UInt64) {
            guard !micCapture.isRunning,
                case .open(let active) = running,
                active.id == sessionID
            else { return }
            let inputs = active.inputs
            do {
                // Yield encoded 20 ms Opus packets directly into the Sendable stream continuation
                // without bouncing 50x/s through @MainActor!
                try micCapture.start { packet in
                    inputs.yield(.say(.micPacket(packet)))
                }
                micState.transition(to: .capturing(sessionID: sessionID))
            } catch {
                micState.transition(to: .off)
                say([.mic(.off)])
            }
        }
    }
#endif
