#if canImport(UIKit)
    import UIKit
    import Voxl
    import VoxlWire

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
                micCapture.stop()
                say([.mic(.off)])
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
                startMicCapture()
            case .off, .unavailable, .active:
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

        private func startMicCapture() {
            guard !micCapture.isRunning else { return }
            do {
                try micCapture.start { [weak self] packet in
                    Task { @MainActor [weak self] in
                        self?.say([.micPacket(packet)])
                    }
                }
            } catch {
                micWanted = false
                say([.mic(.off)])
                updateAudioControls()
            }
        }
    }
#endif
