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
                if liveSync {
                    tell([.wantsAudio(false)])
                }
            case .backgroundSilenced:
                audioPlayer.setMuted(true)
            case .unavailable(restoreOnReconnect: true):
                if liveSync, sceneActivity != .background {
                    tell([.wantsAudio(true)])
                }
            case .unavailable(restoreOnReconnect: false):
                audioPlayer.setMuted(true)
                if liveSync {
                    tell([.wantsAudio(false)])
                }
            }
            microphone.enabled = micEnabled
            if micEnabled {
                reconcileMicrophone()
            } else {
                stopMicrophone()
            }
        }

        /// Wait for a foreground session before asking the peer or iOS for audio.
        /// Permission dialogs can temporarily make a scene inactive.
        func reconcileMicrophone() {
            guard case .open(let active) = running else { return }
            switch microphone.action(for: active.id, activity: sceneActivity, state: micState) {
            case .wait: return
            case .request:
                micState.transition(to: .requested)
                say([.mic(.on)])
            case .start:
                requestAndStartMicCapture(sessionID: active.id)
            }
        }

        private func stopMicrophone() {
            microphone.confirmed = nil
            guard micState.isWanted || micCapture.isRunning else { return }
            micState.transition(to: .off)
            micCapture.stop()
            say([.mic(.off)])
        }

        /// Immediately silences mic & audio when entering background so no hot microphone or
        /// audio stream persists during the 30 s unlocked background grace window.
        func silenceAudioForBackground() {
            stopMicrophone()
            audioPlayer.setMuted(true)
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
            switch status {
            case .off, .unavailable: microphone.confirmed = nil
            case .active: break
            }
            switch (micState, status) {
            case (_, .unavailable):
                micState.transition(to: .unavailable)
                micCapture.stop()
            case (.unavailable, .off), (.unavailable, .active):
                micState.transition(to: .off)
                micCapture.stop()
            case (.requested, .active):
                microphone.confirmed = sessionID
                reconcileMicrophone()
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
                stopMicrophone()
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
                        self.micState.transition(to: .requested)
                        self.reconcileMicrophone()
                    } else {
                        self.stopMicrophone()
                    }
                }
                micState.transition(to: .awaitingPermission(sessionID: sessionID, task: task))
            @unknown default:
                stopMicrophone()
            }
        }

        private func startMicCaptureDirect(sessionID: UInt64) {
            guard !micCapture.isRunning, sceneActivity == .foregroundActive,
                microphone.enabled, microphone.confirmed == sessionID,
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
                stopMicrophone()
            }
        }
    }
#endif
