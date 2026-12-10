//! How long the pipeline's steps took, as distributions: every time is counted in the bucket
//! it falls in, so `skiff stats` says a step's median and its tail, which a sum hides (one
//! frame that waited an hour and 3,600 that waited a second have the same sum).
//!
//! A bucket is a time's leading bits: every time under [`STEPS`] microseconds has a bucket
//! of its own, and above that the times of one bucket share their [`BITS`] + 1 most
//! significant bits. So a bucket is never wider than a [`STEPS`]th of the times in it, and
//! every `u64` of microseconds has one: nothing is clamped, and no time is out of range.
//!
//! The same buckets count sizes ([`Sizes`], an update's bytes), and times kept apart by the
//! size of what took them ([`ByOctave`]), so a large frame's time is read beside a small
//! one's.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

/// The bits of a time, below its leading one, that pick its bucket: a bucket is at most
/// 2^-BITS of its times wide.
///
/// @limitKind derived
/// @owner the daemon's `skiff stats`
/// @unit bits
/// @scope every histogram
/// @constraint a quantile read off a bucket is its lower bound, under the true one by less
/// than the bucket's width: the width must be under the least difference a decision here
/// was made on
/// @source src/av1.rs's `COST_UPDATES` kept a change measured as 43.3 to 20.5 ms and
/// `SPEED`'s deltas are told apart as 15.1 to 18.7 ms; the least difference this tree's
/// tuning reports as a result is typing's 8.6 against 9.4 ms a frame, 9.3%. 3 bits is
/// 12.5%, which hides it; 4 is 6.25%, which shows it
/// @verified 2026-11-19
const BITS: u32 = 4;

/// The buckets an octave has, and the times under it that each have their own.
const STEPS: u64 = 1 << BITS;

/// Every bucket: [`STEPS`] for the times under [`STEPS`], and [`STEPS`] for each of the
/// 64 - [`BITS`] octaves from there to `u64::MAX`.
const BUCKETS: usize = ((u64::BITS - BITS + 1) << BITS) as usize;

/// The bucket of a time of `micros`.
fn bucket(micros: u64) -> usize {
    // How far its leading bits are shifted down: none under two octaves of STEPS.
    let shift = (micros | 1).ilog2().saturating_sub(BITS);
    ((u64::from(shift) << BITS) + (micros >> shift)) as usize
}

/// The least time of bucket `index`, in microseconds.
fn least(index: usize) -> u64 {
    let (octave, step) = ((index as u64) >> BITS, (index as u64) & (STEPS - 1));
    match octave.checked_sub(1) {
        None => step,
        Some(shift) => (STEPS + step) << shift,
    }
}

/// The times a step took, counted by bucket, and their sum. Counted from any thread; read
/// as one pass over the buckets, which another thread may count into meanwhile: a reading
/// is every time counted before it began, and some of those counted while it ran.
pub struct Histogram {
    buckets: [AtomicU64; BUCKETS],
    /// Every time counted, summed, in microseconds: wraps after 584,000 years of them.
    sum: AtomicU64,
}

impl Default for Histogram {
    fn default() -> Histogram {
        Histogram {
            buckets: std::array::from_fn(|_| AtomicU64::new(0)),
            sum: AtomicU64::new(0),
        }
    }
}

/// A part of a whole: `of` in every `in_all`.
#[derive(Clone, Copy, Debug)]
struct Share {
    of: u64,
    in_all: u64,
}

/// The median.
const HALF: Share = Share { of: 1, in_all: 2 };
/// The tail `skiff stats` says: the time 99 in 100 are within.
const TAIL: Share = Share {
    of: 99,
    in_all: 100,
};

/// A histogram as one pass read it: each bucket's count.
struct Reading(Vec<u64>);

impl Reading {
    fn count(&self) -> u64 {
        self.0.iter().sum()
    }

    /// The least time of the bucket that holds the time `share` of them are within: of `n`
    /// times in order, the one at place `ceil(n * share)`, counted from 1. None of no times.
    fn within(&self, share: Share) -> Option<u64> {
        let n = u128::from(self.count());
        let place = (n * u128::from(share.of)).div_ceil(u128::from(share.in_all));
        let mut before = 0u128;
        self.0.iter().enumerate().find_map(|(index, count)| {
            before += u128::from(*count);
            (*count > 0 && before >= place).then(|| least(index))
        })
    }
}

/// What a histogram's values are, as `skiff stats` names its fields: `sum_us` and the rest
/// of times in microseconds, `sum_bytes` and the rest of sizes in bytes.
#[derive(Clone, Copy, Debug)]
enum Unit {
    Micros,
    Bytes,
}

impl Unit {
    /// The end of each field's name that has the unit.
    fn suffix(self) -> &'static str {
        match self {
            Unit::Micros => "us",
            Unit::Bytes => "bytes",
        }
    }
}

impl Histogram {
    /// A step took `time`: counted. A time past `u64::MAX` microseconds is counted as that.
    pub fn took(&self, time: Duration) {
        self.count(u64::try_from(time.as_micros()).unwrap_or(u64::MAX));
    }

    /// One value counted, in its bucket and in the sum.
    fn count(&self, value: u64) {
        self.buckets[bucket(value)].fetch_add(1, Ordering::Relaxed);
        self.sum.fetch_add(value, Ordering::Relaxed);
    }

    /// What `skiff stats` says of it: `together` of it alone.
    pub fn stats(&self) -> serde_json::Value {
        Histogram::together(&[self])
    }

    /// What `skiff stats` says of the times counted in `parts`, all together: how many times,
    /// their sum, the median and the time 99 in 100 are within (each the least time of its
    /// bucket, so under the true one by less than a sixteenth; null of no times), and every
    /// bucket that holds any, as its least time and its count.
    pub fn together(parts: &[&Histogram]) -> serde_json::Value {
        Histogram::read(parts, Unit::Micros)
    }

    /// What `skiff stats` says of the values counted in `parts`, all together, each field
    /// named for `unit` (`together`).
    fn read(parts: &[&Histogram], unit: Unit) -> serde_json::Value {
        serde_json::Value::Object(Histogram::fields(parts, unit))
    }

    /// The fields of `read`.
    fn fields(parts: &[&Histogram], unit: Unit) -> serde_json::Map<String, serde_json::Value> {
        let count = |index: usize| -> u64 {
            let counted = |h: &&Histogram| h.buckets[index].load(Ordering::Relaxed);
            parts.iter().map(counted).sum()
        };
        let reading = Reading((0..BUCKETS).map(count).collect());
        let sum = parts.iter().map(|h| h.sum.load(Ordering::Relaxed));
        let held: Vec<_> = reading
            .0
            .iter()
            .enumerate()
            .filter(|(_, count)| **count > 0)
            .map(|(index, count)| serde_json::json!([least(index), count]))
            .collect();
        let u = unit.suffix();
        let mut o = serde_json::Map::new();
        o.insert("count".into(), reading.count().into());
        o.insert(format!("sum_{u}"), sum.fold(0u64, u64::wrapping_add).into());
        o.insert(format!("p50_{u}"), reading.within(HALF).into());
        o.insert(format!("p99_{u}"), reading.within(TAIL).into());
        o.insert(format!("buckets_{u}"), held.into());
        o
    }
}

/// Sizes, as a distribution: every size counted in the bucket it falls in, as a time is.
#[derive(Default)]
pub struct Sizes(Histogram);

impl Sizes {
    /// Something of `bytes` was made: counted.
    pub fn size(&self, bytes: u64) {
        self.0.count(bytes);
    }

    /// What `skiff stats` says of it: as of a [`Histogram`], each field in bytes
    /// (`count`, `sum_bytes`, `p50_bytes`, `p99_bytes`, `buckets_bytes`).
    pub fn stats(&self) -> serde_json::Value {
        Histogram::read(&[&self.0], Unit::Bytes)
    }
}

/// The classes [`ByOctave`] keeps a size's times apart by: a size's octave, the place of its
/// leading bit, so a class holds the sizes from a power of two to under the next; and one
/// class more, of nothing at all. So every `u64` of bytes has a class, and none is clamped.
///
/// @limitKind derived
/// @owner the daemon's `skiff stats`
/// @unit classes
/// @scope a frame's time to its took, by its size (`seat::stats::Tooks`)
/// @constraint the classes must tell apart sizes that cost the transport a different number
/// of round trips, and no finer, or a class's few times say nothing
/// @source the coarse step of this module's own scale (a bucket's octave, above), and the
/// transport's congestion window, which in slow start grows by every byte acknowledged and
/// so doubles each round trip (RFC 9002 §7.3.1): a frame of the next octave needs at most
/// one round trip more than one of this
/// @verified 2026-12-07
const OCTAVES: usize = u64::BITS as usize + 1;

/// The class of a size of `bytes`: 0 of nothing, else one more than its leading bit's place.
fn octave(bytes: u64) -> usize {
    bytes.checked_ilog2().map_or(0, |place| place as usize + 1)
}

/// The least size of class `class`.
fn octave_from(class: usize) -> u64 {
    match class.checked_sub(1) {
        None => 0,
        Some(place) => 1 << place,
    }
}

/// Times kept apart by the size of what took them, a [`Histogram`] for each octave of a
/// size ([`OCTAVES`]). A class's histogram is made when its first time is counted, so only
/// the sizes that came hold any memory.
pub struct ByOctave {
    classes: [OnceLock<Box<Histogram>>; OCTAVES],
}

impl Default for ByOctave {
    fn default() -> ByOctave {
        ByOctave {
            classes: std::array::from_fn(|_| OnceLock::new()),
        }
    }
}

impl ByOctave {
    /// Something of `bytes` took `time`: counted in its size's class.
    pub fn took(&self, bytes: u64, time: Duration) {
        self.classes[octave(bytes)]
            .get_or_init(Box::default)
            .took(time);
    }

    /// The classes that hold any time, smallest first, each with its least size.
    fn held(&self) -> impl Iterator<Item = (u64, &Histogram)> {
        let classes = self.classes.iter().enumerate();
        classes.filter_map(|(class, h)| h.get().map(|h| (octave_from(class), &**h)))
    }

    /// What `skiff stats` says of it: each class that holds any time, smallest first, as a
    /// [`Histogram`]'s reading with `from_bytes`, the class's least size, beside it (it holds
    /// the sizes under twice that, or nothing but 0 at 0).
    pub fn stats(&self) -> serde_json::Value {
        let class = |(from, h): (u64, &Histogram)| {
            let mut fields = Histogram::fields(&[h], Unit::Micros);
            fields.insert("from_bytes".into(), from.into());
            serde_json::Value::Object(fields)
        };
        serde_json::Value::Array(self.held().map(class).collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::xorshift::Xorshift;

    /// A time of any size: a generated number of bits, then generated bits.
    fn any_time(rng: &mut Xorshift) -> u64 {
        rng.next() >> rng.below(64)
    }

    /// `micros` with only its five leading bits kept, written apart from `bucket`: halved
    /// until it is under two octaves of steps, and doubled back.
    fn leading(micros: u64) -> u64 {
        let (mut v, mut halved) = (micros, 0);
        while v >= 2 * STEPS {
            v /= 2;
            halved += 1;
        }
        v << halved
    }

    /// A time's bucket is its five leading bits, and nothing else of it. Over every time
    /// under 4,096 microseconds, the times either side of every power of two, and generated
    /// times of every size: the bucket's least time is the time's leading bits, so the time
    /// is in its bucket and over the least by less than a sixteenth of itself; a greater
    /// time's bucket is no earlier; the next bucket begins past the time; and every bucket
    /// there is is some time's, the last `u64::MAX`'s.
    #[test]
    fn a_bucket_is_a_times_leading_bits() {
        let mut rng = Xorshift::new(0x7f4a_7c15_9e37_79b9);
        let edges = (0..64).flat_map(|b| {
            let p = 1u64 << b;
            [p - 1, p, p + 1]
        });
        let times: Vec<u64> = (0..4096)
            .chain(edges)
            .chain((0..200_000).map(|_| any_time(&mut rng)))
            .chain([u64::MAX])
            .collect();
        let mut reached = vec![false; BUCKETS];
        for &t in &times {
            let b = bucket(t);
            reached[b] = true;
            assert_eq!(least(b), leading(t), "{t}");
            assert!(
                t - least(b) <= t >> BITS,
                "{t} in a bucket from {}",
                least(b)
            );
            if b + 1 < BUCKETS {
                assert!(least(b + 1) > t, "{t}");
            }
            let more = t.saturating_add(any_time(&mut rng));
            assert!(bucket(more) >= b, "{t} then {more}");
        }
        assert_eq!(bucket(u64::MAX), BUCKETS - 1);
        // Every bucket is reached by its own least time, which the times above need not hold.
        for index in 0..BUCKETS {
            assert_eq!(bucket(least(index)), index);
        }
        assert!(reached.iter().filter(|r| **r).count() > BUCKETS * 9 / 10);
    }

    /// What `skiff stats` says of a histogram is what was counted: over generated runs of
    /// times of every size (none, one, and up to 400, some runs all in a narrow band), kept
    /// apart in order, the count is theirs, the sum theirs, the median and the 99th
    /// percentile are the leading bits of the times at places `ceil(n/2)` and
    /// `ceil(99n/100)` in order, null of none, and the buckets are exactly the times'
    /// leading bits, each with how many times have them, in order. And the same times
    /// counted in two histograms, each in either, read together as the one does.
    #[test]
    fn a_reading_is_what_was_counted() {
        let mut rng = Xorshift::new(0x1b87_3593_cc9e_2d51);
        let (mut empty, mut narrow) = (0, 0);
        for run in 0..2_000 {
            let h = Histogram::default();
            let n = match rng.below(8) {
                0 => 0,
                1 => 1,
                2.. => rng.range(2, 401),
            };
            let band = rng.below(3) == 0;
            let mut times: Vec<u64> = (0..n)
                .map(|_| match band {
                    true => rng.range(8_000, 12_000),
                    false => any_time(&mut rng) >> 8,
                })
                .collect();
            for &t in &times {
                h.took(Duration::from_micros(t));
            }
            times.sort_unstable();
            let at = |of: u64, in_all: u64| {
                let place = (n * of).div_ceil(in_all);
                place
                    .checked_sub(1)
                    .map(|i| leading(times[i as usize]))
                    .map_or(serde_json::Value::Null, Into::into)
            };
            let mut buckets: Vec<(u64, u64)> = Vec::new();
            for &t in &times {
                match buckets.last_mut() {
                    Some((from, count)) if *from == leading(t) => *count += 1,
                    Some(_) | None => buckets.push((leading(t), 1)),
                }
            }
            let want = serde_json::json!({
                "count": n,
                "sum_us": times.iter().sum::<u64>(),
                "p50_us": at(1, 2),
                "p99_us": at(99, 100),
                "buckets_us": buckets,
            });
            assert_eq!(h.stats(), want, "run {run}");
            // The same times counted in two histograms, any of them in either, are the same
            // reading together.
            let parts = [Histogram::default(), Histogram::default()];
            for &t in &times {
                parts[rng.below(2) as usize].took(Duration::from_micros(t));
            }
            let together = Histogram::together(&[&parts[0], &parts[1]]);
            assert_eq!(together, want, "run {run}, in two");
            empty += usize::from(n == 0);
            narrow += usize::from(band && n > 1);
        }
        assert!(empty > 100 && narrow > 300, "{empty} {narrow}");
    }

    /// A reading's fields with `_us` at their ends ended `_bytes` instead.
    fn in_bytes(reading: serde_json::Value) -> serde_json::Value {
        let serde_json::Value::Object(fields) = reading else {
            panic!("a reading is an object: {reading}");
        };
        let renamed = fields.into_iter().map(|(name, value)| {
            let name = match name.strip_suffix("_us") {
                Some(stem) => format!("{stem}_bytes"),
                None => name,
            };
            (name, value)
        });
        serde_json::Value::Object(renamed.collect())
    }

    /// A size is counted as a time of as many microseconds is, and said in bytes. Over
    /// generated runs of sizes of every size (none, one, and up to 300): the reading of
    /// [`Sizes`] is a [`Histogram`]'s of the same numbers as times, its fields named in bytes.
    #[test]
    fn a_size_is_counted_as_a_time_is() {
        let mut rng = Xorshift::new(0x6a09_e667_f3bc_c908);
        for run in 0..500 {
            let (sizes, times) = (Sizes::default(), Histogram::default());
            for _ in 0..rng.below(301) {
                let bytes = any_time(&mut rng);
                sizes.size(bytes);
                times.took(Duration::from_micros(bytes));
            }
            assert_eq!(sizes.stats(), in_bytes(times.stats()), "run {run}");
        }
    }

    /// Times kept apart by size are each counted in the class of its size, and nowhere else.
    /// Over generated runs of times of things of generated sizes (none, every size, and runs
    /// whose sizes are a few apart around a power of two): the classes said are exactly those
    /// some size fell in, smallest first, each named by its least size, a power of two or 0;
    /// a class's reading is a [`Histogram`]'s of exactly the times whose size is from its
    /// least to under twice that (0 alone in the class of 0); so every time is in one class.
    #[test]
    fn a_time_is_counted_in_the_octave_of_its_size() {
        let mut rng = Xorshift::new(0xbb67_ae85_84ca_a73b);
        let (mut zero, mut edges, mut several) = (0, 0, 0);
        for run in 0..800 {
            let by = ByOctave::default();
            let around = 1u64 << rng.below(64);
            let pairs: Vec<(u64, u64)> = (0..rng.below(120))
                .map(|_| {
                    let bytes = match rng.below(4) {
                        0 => around.saturating_add(rng.below(3)).saturating_sub(1),
                        1 => rng.below(2),
                        2.. => any_time(&mut rng),
                    };
                    (bytes, any_time(&mut rng) >> 16)
                })
                .collect();
            for &(bytes, time) in &pairs {
                by.took(bytes, Duration::from_micros(time));
            }
            let said = by.stats();
            let classes = said.as_array().expect("an array of classes");
            let mut froms: Vec<u64> = Vec::new();
            let mut counted = 0;
            for class in classes {
                let from = class["from_bytes"].as_u64().expect("a least size");
                assert!(
                    from == 0 || from.is_power_of_two(),
                    "run {run}: from {from}"
                );
                let within = |bytes: u64| match from {
                    0 => bytes == 0,
                    1.. => from <= bytes && u128::from(bytes) < 2 * u128::from(from),
                };
                let want = Histogram::default();
                for &(bytes, time) in &pairs {
                    if within(bytes) {
                        want.took(Duration::from_micros(time));
                    }
                }
                let mut reading = class.clone();
                reading.as_object_mut().unwrap().remove("from_bytes");
                assert_eq!(reading, want.stats(), "run {run}: from {from}");
                counted += reading["count"].as_u64().unwrap();
                froms.push(from);
            }
            assert!(
                froms.windows(2).all(|w| w[0] < w[1]),
                "run {run}: {froms:?}"
            );
            assert_eq!(
                counted,
                pairs.len() as u64,
                "run {run}: every time in a class"
            );
            zero += usize::from(froms.first() == Some(&0));
            edges += usize::from(froms.contains(&around) && froms.contains(&(around / 2)));
            several += usize::from(froms.len() > 3);
        }
        assert!(
            zero > 200 && edges > 100 && several > 200,
            "{zero} {edges} {several}"
        );
    }
}
