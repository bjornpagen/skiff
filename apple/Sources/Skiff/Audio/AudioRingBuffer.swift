import Synchronization

/// Lock-free single-producer / single-consumer Float32 PCM ring buffer.
///
/// Safe to write from a decoder thread and read from a real-time Core Audio render callback:
/// zero locks, zero heap allocations after `init`, acquire/release atomic cursors only.
public final class AudioRingBuffer: @unchecked Sendable {
    public let capacity: Int
    private let mask: Int
    private let storage: UnsafeMutableBufferPointer<Float>
    private let writeCursor = Atomic<Int>(0)
    private let readCursor = Atomic<Int>(0)

    /// Creates a ring buffer whose capacity is rounded up to a power of two (`>= 2`).
    public init(minimumCapacity: Int) {
        var cap = 2
        let target = max(2, minimumCapacity)
        while cap < target {
            cap <<= 1
        }
        capacity = cap
        mask = cap - 1
        storage = .allocate(capacity: cap)
        storage.initialize(repeating: 0)
    }

    deinit {
        storage.deinitialize()
        storage.deallocate()
    }

    /// Number of Float32 samples currently buffered for reading.
    public var availableToRead: Int {
        let w = writeCursor.load(ordering: .acquiring)
        let r = readCursor.load(ordering: .relaxed)
        return max(0, w - r)
    }

    /// Number of free Float32 sample slots currently available for writing.
    public var availableToWrite: Int {
        let w = writeCursor.load(ordering: .relaxed)
        let r = readCursor.load(ordering: .acquiring)
        return max(0, capacity - (w - r))
    }

    /// Appends up to `samples.count` interleaved Float32 samples (producer thread only).
    /// Returns the number of samples written; excess samples are dropped if full.
    @discardableResult
    public func write(_ samples: UnsafeBufferPointer<Float>) -> Int {
        guard let src = samples.baseAddress, !samples.isEmpty else { return 0 }
        let w = writeCursor.load(ordering: .relaxed)
        let r = readCursor.load(ordering: .acquiring)
        let free = capacity - (w - r)
        let count = min(samples.count, max(0, free))
        guard count > 0, let dst = storage.baseAddress else { return 0 }

        let start = w & mask
        let first = min(count, capacity - start)
        dst.advanced(by: start).update(from: src, count: first)
        let second = count - first
        if second > 0 {
            dst.update(from: src.advanced(by: first), count: second)
        }
        writeCursor.store(w + count, ordering: .releasing)
        return count
    }

    /// Appends samples from a Swift array (producer thread only).
    @discardableResult
    public func write(_ samples: [Float]) -> Int {
        samples.withUnsafeBufferPointer { write($0) }
    }

    /// Reads up to `destination.count` interleaved Float32 samples (consumer thread only),
    /// zero-filling any remaining tail on underrun. Returns samples read before zero-fill.
    @discardableResult
    public func read(into destination: UnsafeMutableBufferPointer<Float>) -> Int {
        guard let dst = destination.baseAddress, !destination.isEmpty else { return 0 }
        let r = readCursor.load(ordering: .relaxed)
        let w = writeCursor.load(ordering: .acquiring)
        let avail = max(0, w - r)
        let count = min(destination.count, avail)
        if count > 0, let src = storage.baseAddress {
            let start = r & mask
            let first = min(count, capacity - start)
            dst.update(from: src.advanced(by: start), count: first)
            let second = count - first
            if second > 0 {
                dst.advanced(by: first).update(from: src, count: second)
            }
            readCursor.store(r + count, ordering: .releasing)
        }
        if count < destination.count {
            dst.advanced(by: count).initialize(repeating: 0, count: destination.count - count)
        }
        return count
    }

    /// Reads `frameCount` interleaved stereo pairs directly into separate left/right planes
    /// (real-time Core Audio render thread safe), zero-filling any underrun tail.
    /// Returns the number of stereo frames read before zero-fill.
    @discardableResult
    public func readDeinterleavedStereo(
        left: UnsafeMutablePointer<Float>,
        right: UnsafeMutablePointer<Float>,
        frameCount: Int
    ) -> Int {
        guard frameCount > 0 else { return 0 }
        let r = readCursor.load(ordering: .relaxed)
        let w = writeCursor.load(ordering: .acquiring)
        let availableFrames = max(0, (w - r) / 2)
        let frames = min(frameCount, availableFrames)
        if frames > 0, let src = storage.baseAddress {
            var index = r
            for i in 0..<frames {
                left[i] = src[index & mask]
                right[i] = src[(index + 1) & mask]
                index += 2
            }
            readCursor.store(r + frames * 2, ordering: .releasing)
        }
        if frames < frameCount {
            for i in frames..<frameCount {
                left[i] = 0
                right[i] = 0
            }
        }
        return frames
    }

    /// Reads `frameCount` stereo frames with pre-buffer priming and SPSC-safe overrun trimming
    /// (consumer thread only).
    ///
    /// While `priming` is `true`, outputs silence until at least `prebufferFrames` are buffered.
    /// If buffered latency exceeds `maxLatencyFrames`, advances `readCursor` forward to
    /// `targetLatencyFrames` so clock drift never accumulates audible lag.
    @discardableResult
    public func readDeinterleavedStereoPaced(
        left: UnsafeMutablePointer<Float>,
        right: UnsafeMutablePointer<Float>,
        frameCount: Int,
        priming: inout Bool,
        prebufferFrames: Int,
        maxLatencyFrames: Int,
        targetLatencyFrames: Int
    ) -> Int {
        guard frameCount > 0 else { return 0 }
        var r = readCursor.load(ordering: .relaxed)
        let w = writeCursor.load(ordering: .acquiring)
        var availableFrames = max(0, (w - r) / 2)

        if priming {
            if availableFrames < prebufferFrames {
                for i in 0..<frameCount {
                    left[i] = 0
                    right[i] = 0
                }
                return 0
            }
            priming = false
        }

        if maxLatencyFrames > 0, availableFrames > maxLatencyFrames {
            let target = max(prebufferFrames, min(targetLatencyFrames, maxLatencyFrames))
            let dropFrames = availableFrames - target
            r += dropFrames * 2
            availableFrames -= dropFrames
        }

        let frames = min(frameCount, availableFrames)
        if frames > 0, let src = storage.baseAddress {
            var index = r
            for i in 0..<frames {
                left[i] = src[index & mask]
                right[i] = src[(index + 1) & mask]
                index += 2
            }
            readCursor.store(r + frames * 2, ordering: .releasing)
        } else if r != readCursor.load(ordering: .relaxed) {
            readCursor.store(r, ordering: .releasing)
        }

        if frames < frameCount {
            for i in frames..<frameCount {
                left[i] = 0
                right[i] = 0
            }
            priming = true
        }
        return frames
    }

    /// Drops all buffered samples by advancing the read cursor (call only when consumer is stopped).
    public func reset() {
        let w = writeCursor.load(ordering: .acquiring)
        readCursor.store(w, ordering: .releasing)
    }
}
