#if canImport(UIKit)
    import AVFoundation
    import Skiff
    import SkiffWire
    import UIKit

    extension ScreenView {
        static let audioOnFace = Control.Face(
            symbol: "speaker.wave.2.fill", says: "Mute desktop audio", lit: true)
        static let audioOffFace = Control.Face(
            symbol: "speaker.slash", says: "Enable desktop audio", lit: false)
        static let micOnFace = Control.Face(
            symbol: "mic.fill", says: "Mute microphone", lit: true)
        static let micOffFace = Control.Face(
            symbol: "mic.slash", says: "Enable microphone", lit: false)

        @objc func toggleAudio() {
            switch audioState {
            case .muted:
                audioState = .enabled
                audioPlayer.setMuted(false)
                tell([.wantsAudio(true)])
            case .enabled:
                audioState = .muted
                audioPlayer.setMuted(true)
                audioPlayer.stop()
                tell([.wantsAudio(false)])
            case .backgroundSilenced:
                audioState = .muted
                audioPlayer.setMuted(true)
                audioPlayer.stop()
            case .unavailable:
                return
            }
            updateAudioControls()
        }

        @objc func toggleMic() {
            switch micState {
            case .off:
                micState.transition(to: .requested)
                say([.mic(.on)])
            case .requested, .awaitingPermission, .capturing:
                micState.transition(to: .off)
                micCapture.stop()
                say([.mic(.off)])
            case .unavailable:
                return
            }
            updateAudioControls()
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

            audioPlayer.stop()
            switch audioState {
            case .enabled:
                audioState = .backgroundSilenced
                tell([.wantsAudio(false)])
            case .unavailable(restoreOnReconnect: true):
                tell([.wantsAudio(false)])
            case .muted, .backgroundSilenced, .unavailable(restoreOnReconnect: false):
                break
            }
            updateAudioControls()
        }

        /// Resumes desktop audio when returning to foreground if it was enabled before
        /// backgrounding.
        func resumeAudioForForeground() {
            switch audioState {
            case .backgroundSilenced:
                audioState = .enabled
                audioPlayer.setMuted(false)
                tell([.wantsAudio(true)])
                updateAudioControls()
            case .enabled:
                audioPlayer.setMuted(false)
                tell([.wantsAudio(true)])
            case .unavailable(restoreOnReconnect: true):
                tell([.wantsAudio(true)])
            case .muted, .unavailable(restoreOnReconnect: false):
                break
            }
        }

        func updateAudioStatus(_ status: AudioStatus, sessionID: UInt64) {
            guard running.activeSession?.id == sessionID else { return }
            switch status {
            case .unavailable:
                audioState = .unavailable(restoreOnReconnect: audioState.isControlLit)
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
            updateAudioControls()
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
            updateAudioControls()
        }

        func updateAudioControls() {
            audioControl.face = audioState.isControlLit ? Self.audioOnFace : Self.audioOffFace
            audioControl.isEnabled = audioState.isControlEnabled

            micControl.face = micState.isControlLit ? Self.micOnFace : Self.micOffFace
            micControl.isEnabled = micState.isControlEnabled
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
                    self.updateAudioControls()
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
