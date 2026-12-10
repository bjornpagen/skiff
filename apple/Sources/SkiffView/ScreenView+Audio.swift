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
            audioWanted.toggle()
            audioPlayer.setMuted(!audioWanted)
            if !audioWanted {
                audioPlayer.stop()
            }
            tell([.wantsAudio(audioWanted)])
            updateAudioControls()
        }

        @objc func toggleMic() {
            micWanted.toggle()
            if micWanted {
                say([.mic(.on)])
            } else {
                micPermissionTask?.cancel()
                micPermissionTask = nil
                micCapture.stop()
                say([.mic(.off)])
            }
            updateAudioControls()
        }

        /// Immediately silences mic & audio when entering background so no hot microphone or
        /// audio stream persists during the 30 s unlocked background grace window.
        func silenceAudioForBackground() {
            micPermissionTask?.cancel()
            micPermissionTask = nil
            if micWanted || micCapture.isRunning {
                micCapture.stop()
                micWanted = false
                say([.mic(.off)])
            }
            audioPlayer.stop()
            if audioWanted {
                tell([.wantsAudio(false)])
            }
            updateAudioControls()
        }

        func updateAudioStatus(_ status: AudioStatus, sessionID: UInt64) {
            guard running.activeSession?.id == sessionID else { return }
            remoteAudioStatus = status
            if case .unavailable = status {
                audioPlayer.stop()
            }
            updateAudioControls()
        }

        func updateMicStatus(_ status: AudioStatus, sessionID: UInt64) {
            guard running.activeSession?.id == sessionID else { return }
            remoteMicStatus = status
            switch status {
            case .active where micWanted:
                requestAndStartMicCapture(sessionID: sessionID)
            case .off, .unavailable, .active:
                micPermissionTask?.cancel()
                micPermissionTask = nil
                micCapture.stop()
                if case .unavailable = status {
                    micWanted = false
                }
            }
            updateAudioControls()
        }

        func updateAudioControls() {
            audioControl.face = audioWanted ? Self.audioOnFace : Self.audioOffFace
            if case .unavailable = remoteAudioStatus {
                audioControl.isEnabled = false
            } else {
                audioControl.isEnabled = true
            }

            let micLit = micWanted && remoteMicStatus == .active
            micControl.face = micLit ? Self.micOnFace : Self.micOffFace
            if case .unavailable = remoteMicStatus {
                micControl.isEnabled = false
            } else {
                micControl.isEnabled = true
            }
        }

        private func requestAndStartMicCapture(sessionID: UInt64) {
            guard !micCapture.isRunning else { return }
            switch AVAudioApplication.shared.recordPermission {
            case .granted:
                startMicCaptureDirect(sessionID: sessionID)
            case .denied:
                micWanted = false
                say([.mic(.off)])
                updateAudioControls()
            case .undetermined:
                micPermissionTask?.cancel()
                micPermissionTask = Task { [weak self] in
                    let granted = await AVAudioApplication.requestRecordPermission()
                    guard !Task.isCancelled, let self else { return }
                    guard case .open(let active) = self.running,
                        active.id == sessionID,
                        self.micWanted,
                        self.remoteMicStatus == .active
                    else { return }
                    if granted {
                        self.startMicCaptureDirect(sessionID: sessionID)
                    } else {
                        self.micWanted = false
                        self.say([.mic(.off)])
                        self.updateAudioControls()
                    }
                }
            @unknown default:
                micWanted = false
                say([.mic(.off)])
                updateAudioControls()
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
            } catch {
                micWanted = false
                say([.mic(.off)])
                updateAudioControls()
            }
        }
    }
#endif
