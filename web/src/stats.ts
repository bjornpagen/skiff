// SharedArrayBuffer counters and 4-bit log-linear histograms between worker and page.
// Exposed on the main thread via `window.skiffStats`.

/** Running totals in the shared array, wrapping at 2^32. */
export const Count = {
	/** Video frames decoded and handed to the video track. */
	Frames: 0,
	/** Encoded video payload bytes arrived. */
	Bytes: 1,
} as const;
type Counter = (typeof Count)[keyof typeof Count];

/** Live decoder occupancy slots immediately after Count. */
const HOLDS = Object.keys(Count).length;
const SINCE = HOLDS + 1;

/** Timed distributions in microseconds (each uses the 4-bit log-linear histogram). */
export const Timed = {
	/** Keyframe arrival to decoded picture out of WebCodecs, in µs. */
	DecodeKey: 0,
	/** Delta frame arrival to decoded picture out of WebCodecs, in µs. */
	DecodeDelta: 1,
	/** Daemon capture to lane send (`Frame.pipeUs`), in µs. */
	Pipe: 2,
} as const;
export type Time = (typeof Timed)[keyof typeof Timed];

/** 4-bit log-linear histogram matching src/histogram.rs: exact for 0..15, then 16 steps per octave. */
const BITS = 4;
const STEPS = 1 << BITS;
export const BUCKETS = (32 - BITS + 1) << BITS;

const TIMES = SINCE + 1;
export const bucketsOf = (time: Time): number => TIMES + time * BUCKETS;

const MOST = 2 ** 32 - 1;
const US_PER_MS = 1000;

function bucket(time: number): number {
	const shift = Math.max(31 - Math.clz32(time | 1) - BITS, 0);
	return (shift << BITS) + (time >>> shift);
}

function least(index: number): number {
	const octave = index >>> BITS;
	const step = index & (STEPS - 1);
	return octave === 0 ? step : (STEPS + step) * 2 ** (octave - 1);
}

/** Records one sample of `time` (in microseconds) without allocating. */
export function took(counts: Uint32Array, time: Time, valueUs: number): void {
	const at = bucket(Math.min(Math.max(valueUs, 0), MOST) >>> 0);
	Atomics.add(counts, bucketsOf(time) + at, 1);
}

/** What the video decoder currently holds: idle, or decoding a frame arrived at `since` (ms). */
export type Decoder =
	| { readonly s: 'idle' }
	| { readonly s: 'decoding'; readonly since: number };

export function holds(counts: Uint32Array, decoder: Decoder): 'held' {
	switch (decoder.s) {
		case 'idle':
			Atomics.store(counts, HOLDS, 0);
			return 'held';
		case 'decoding':
			Atomics.store(counts, SINCE, decoder.since >>> 0);
			Atomics.store(counts, HOLDS, 1);
			return 'held';
	}
}

/** Median and p99 latency in milliseconds (lower edge of the 4-bit histogram bucket). */
export interface Spread {
	readonly p50: number;
	readonly p99: number;
}

export interface Rates {
	readonly fps: number;
	readonly kbps: number;
	readonly decodeKeyMs: Spread | null;
	readonly decodeDeltaMs: Spread | null;
	readonly pipeMs: Spread | null;
}

export interface Stats extends Rates {
	readonly codec: string | null;
	readonly decoder: Decoder;
}

interface Reading {
	readonly at: number;
	readonly totals: Uint32Array;
}

function spread(from: Reading, to: Reading, time: Time): Spread | null {
	const base = bucketsOf(time);
	const moved = (i: number) =>
		(to.totals[base + i] - from.totals[base + i]) >>> 0;
	let n = 0;
	for (let i = 0; i < BUCKETS; i++) n += moved(i);
	if (n === 0) return null;
	const half = Math.ceil(n / 2);
	const tail = Math.ceil((n * 99) / 100);
	let p50 = -1;
	let before = 0;
	for (let i = 0; i < BUCKETS; i++) {
		before += moved(i);
		if (p50 < 0 && before >= half) p50 = least(i) / US_PER_MS;
		if (before >= tail) return { p50, p99: least(i) / US_PER_MS };
	}
	throw new Error('skiff stats: a spread whose times are in no bucket');
}

function between(from: Reading, to: Reading): Rates {
	const moved = (c: Counter) => (to.totals[c] - from.totals[c]) >>> 0;
	const seconds = (to.at - from.at) / 1000;
	return {
		fps: seconds > 0 ? moved(Count.Frames) / seconds : 0,
		kbps: seconds > 0 ? (moved(Count.Bytes) * 8) / 1000 / seconds : 0,
		decodeKeyMs: spread(from, to, Timed.DecodeKey),
		decodeDeltaMs: spread(from, to, Timed.DecodeDelta),
		pipeMs: spread(from, to, Timed.Pipe),
	};
}

export class Meter {
	readonly counts = new Uint32Array(
		new SharedArrayBuffer(
			(TIMES + Object.keys(Timed).length * BUCKETS) *
				Uint32Array.BYTES_PER_ELEMENT
		)
	);
	#last: Reading;

	constructor(at: number) {
		this.#last = { at, totals: this.counts.slice() };
	}

	read(at: number): Rates {
		const from = this.#last;
		const to = { at, totals: this.counts.slice() };
		this.#last = to;
		return between(from, to);
	}

	decoder(now: number): Decoder {
		if (Atomics.load(this.counts, HOLDS) === 0) return { s: 'idle' };
		const at = Math.floor(now);
		const back = ((at >>> 0) - Atomics.load(this.counts, SINCE)) >>> 0;
		// Guard against cross-thread timeOrigin skew (worker slightly ahead of page clock),
		// which would otherwise underflow unsigned 32-bit subtraction to ~49.7 days.
		if (back >= 0x8000_0000) return { s: 'decoding', since: at };
		return { s: 'decoding', since: at - back };
	}
}
