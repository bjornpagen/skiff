import Testing
@testable import Skiff

struct FrameProgressTests {
    @Test func readIsExclusiveUntilCompletion() {
        let t = ContinuousClock.now
        var progress = Driver.FrameProgress.ready
        #expect(progress.sample(at: t) == nil)
        let first = progress.beginRead(at: t)
        #expect(first)
        let duplicate = progress.beginRead(at: t + .seconds(1))
        #expect(!duplicate)
        #expect(progress.sample(at: t + .milliseconds(1999))?.worthRecording == false)
        #expect(progress.sample(at: t + .seconds(2))?.worthRecording == true)
        progress.complete()
        #expect(progress == .ready)
    }

    @Test func staleCompletionAndUnrelatedWriteKeepTheCurrentOperation() {
        let t = ContinuousClock.now
        var progress = Driver.FrameProgress.decoding(7, t)
        progress.didDecode(6)
        #expect(progress == .decoding(7, t))
        progress.didDecode(7)
        #expect(progress == .ready)
        let started = progress.beginRead(at: t)
        #expect(started)
        let tracking = progress.beginAcknowledgment()
        #expect(!tracking)
        progress.didDecode(7)
        #expect(progress == .reading(t))
    }

    @Test func slowDecoderAndAckAreDistinctFromQuietScreens() {
        let t = ContinuousClock.now
        for (state, step) in [(Driver.FrameProgress.decoding(5, t), Driver.FrameProgress.Step.decode),
                              (.acknowledging(t), .took)] {
            var progress = state
            let blocked = progress.beginRead(at: t)
            #expect(!blocked)
            #expect(progress.sample(at: t + .milliseconds(249))?.worthRecording == false)
            let sample = progress.sample(at: t + .milliseconds(250))
            #expect(sample?.step == step)
            #expect(sample?.worthRecording == true)
            progress.complete(interrupted: true)
            let next = progress.beginRead(at: t)
            #expect(next)
        }
    }
}
