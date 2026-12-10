//! Preallocated lock-free single-producer single-consumer (SPSC) ring buffer decoupling
//! real-time OS audio callbacks (`PipeWire` / `CoreAudio`) from heap allocations, Opus
//! encoding, resampling, logging, and `Desk` locking.

use std::cell::UnsafeCell;
use std::sync::atomic::{fence, AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::Thread;
use std::time::Duration;

/// Shared lock-free ring storage with power-of-two capacity.
struct Inner<T> {
    buf: Box<[UnsafeCell<T>]>,
    mask: usize,
    head: AtomicUsize,
    tail: AtomicUsize,
    closed: AtomicBool,
    consumer_parked: AtomicBool,
    consumer_thread: OnceLock<Thread>,
    dropped: AtomicU64,
}

// SAFETY: `SpscProducer` exclusively writes slots in `[tail, head + cap)` and advances `tail`;
// `SpscConsumer` exclusively reads slots in `[head, tail)` and advances `head`.
// Acquire/Release synchronization on `head`/`tail` guarantees strictly disjoint element access.
unsafe impl<T: Send> Sync for Inner<T> {}
unsafe impl<T: Send> Send for Inner<T> {}

/// Wait-free RT producer half (`!Clone`, `Send`). Never allocates or locks.
pub(crate) struct SpscProducer<T: Copy + Default + Send> {
    inner: Arc<Inner<T>>,
}

/// Blocking worker consumer half (`!Clone`, `Send`).
pub(crate) struct SpscConsumer<T: Copy + Default + Send> {
    inner: Arc<Inner<T>>,
}

/// Creates a preallocated lock-free SPSC ring buffer with power-of-two capacity `capacity`.
pub(crate) fn spsc_ring<T: Copy + Default + Send>(
    capacity: usize,
) -> (SpscProducer<T>, SpscConsumer<T>) {
    assert!(
        capacity.is_power_of_two() && capacity >= 2,
        "SPSC ring capacity must be a power of two >= 2"
    );
    let mut vec = Vec::with_capacity(capacity);
    for _ in 0..capacity {
        vec.push(UnsafeCell::new(T::default()));
    }
    let inner = Arc::new(Inner {
        buf: vec.into_boxed_slice(),
        mask: capacity - 1,
        head: AtomicUsize::new(0),
        tail: AtomicUsize::new(0),
        closed: AtomicBool::new(false),
        consumer_parked: AtomicBool::new(false),
        consumer_thread: OnceLock::new(),
        dropped: AtomicU64::new(0),
    });
    (
        SpscProducer {
            inner: inner.clone(),
        },
        SpscConsumer { inner },
    )
}

impl<T: Copy + Default + Send> SpscProducer<T> {
    /// Appends as many samples from `src` as fit without blocking or allocating.
    /// Overflow samples are dropped and counted atomically for non-RT diagnostics.
    pub(crate) fn push_slice(&mut self, src: &[T]) -> usize {
        if src.is_empty() {
            return 0;
        }
        let cap = self.inner.buf.len();
        let tail = self.inner.tail.load(Ordering::Relaxed);
        let head = self.inner.head.load(Ordering::Acquire);
        let used = tail.wrapping_sub(head);
        let free = cap.saturating_sub(used);
        let to_write = src.len().min(free);
        let overflow = src.len() - to_write;
        if overflow > 0 {
            self.inner
                .dropped
                .fetch_add(overflow as u64, Ordering::Relaxed);
        }
        if to_write == 0 {
            return 0;
        }
        let mask = self.inner.mask;
        for (i, &sample) in src[..to_write].iter().enumerate() {
            let idx = tail.wrapping_add(i) & mask;
            // SAFETY: slot `idx` is outside `[head, tail)` so consumer cannot read it yet.
            unsafe { *self.inner.buf[idx].get() = sample };
        }
        self.inner
            .tail
            .store(tail.wrapping_add(to_write), Ordering::Release);
        self.wake_consumer();
        to_write
    }

    #[inline]
    fn wake_consumer(&self) {
        fence(Ordering::SeqCst);
        if self.inner.consumer_parked.swap(false, Ordering::AcqRel) {
            if let Some(thread) = self.inner.consumer_thread.get() {
                thread.unpark();
            }
        }
    }
}

impl<T: Copy + Default + Send> Drop for SpscProducer<T> {
    fn drop(&mut self) {
        self.inner.closed.store(true, Ordering::Release);
        self.wake_consumer();
    }
}

impl<T: Copy + Default + Send> SpscConsumer<T> {
    /// Registers the calling worker thread as the wake target for this consumer.
    pub(crate) fn bind_current_thread(&self) {
        let _ = self.inner.consumer_thread.set(std::thread::current());
    }

    /// Returns and resets the number of samples dropped by the producer due to overflow.
    pub(crate) fn take_dropped(&self) -> u64 {
        self.inner.dropped.swap(0, Ordering::Relaxed)
    }

    #[inline]
    fn available(&self) -> usize {
        let head = self.inner.head.load(Ordering::Relaxed);
        let tail = self.inner.tail.load(Ordering::Acquire);
        tail.wrapping_sub(head)
    }

    /// Reads up to `dst.len()` immediately available samples without blocking.
    pub(crate) fn try_pop_slice(&mut self, dst: &mut [T]) -> usize {
        if dst.is_empty() {
            return 0;
        }
        let head = self.inner.head.load(Ordering::Relaxed);
        let tail = self.inner.tail.load(Ordering::Acquire);
        let avail = tail.wrapping_sub(head);
        let to_read = dst.len().min(avail);
        if to_read == 0 {
            return 0;
        }
        let mask = self.inner.mask;
        for (i, out) in dst[..to_read].iter_mut().enumerate() {
            let idx = head.wrapping_add(i) & mask;
            // SAFETY: producer published `idx` via Release store on `tail` before we read it.
            *out = unsafe { *self.inner.buf[idx].get() };
        }
        self.inner
            .head
            .store(head.wrapping_add(to_read), Ordering::Release);
        to_read
    }

    /// Blocks until `dst` is completely filled with samples, or returns `false` once the
    /// producer has closed and fewer than `dst.len()` samples remain.
    pub(crate) fn pop_exact_blocking(&mut self, dst: &mut [T]) -> bool {
        let mut filled = 0;
        while filled < dst.len() {
            let n = self.try_pop_slice(&mut dst[filled..]);
            filled += n;
            if filled == dst.len() {
                return true;
            }
            if !self.wait_for_data() {
                // Drain any final samples published right before close.
                filled += self.try_pop_slice(&mut dst[filled..]);
                return filled == dst.len();
            }
        }
        true
    }

    /// Blocks until at least one sample is read into `dst` (up to `dst.len()`), returning
    /// `0` only after the producer has closed and the ring is empty.
    #[cfg(any(target_os = "macos", test))]
    pub(crate) fn pop_some_blocking(&mut self, dst: &mut [T]) -> usize {
        if dst.is_empty() {
            return 0;
        }
        loop {
            let n = self.try_pop_slice(dst);
            if n > 0 {
                return n;
            }
            if !self.wait_for_data() {
                return self.try_pop_slice(dst);
            }
        }
    }

    /// Parks the consumer thread until data arrives or the producer closes.
    /// Returns `false` iff the producer is closed and no data is available.
    fn wait_for_data(&self) -> bool {
        self.inner.consumer_parked.store(true, Ordering::Release);
        fence(Ordering::SeqCst);
        if self.available() > 0 {
            self.inner.consumer_parked.store(false, Ordering::Relaxed);
            return true;
        }
        if self.inner.closed.load(Ordering::Acquire) {
            self.inner.consumer_parked.store(false, Ordering::Relaxed);
            return false;
        }
        std::thread::park_timeout(Duration::from_millis(20));
        self.inner.consumer_parked.store(false, Ordering::Relaxed);
        self.available() > 0 || !self.inner.closed.load(Ordering::Acquire)
    }
}
