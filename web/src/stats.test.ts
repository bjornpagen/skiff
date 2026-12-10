// Property-based oracle tests for stats.ts (4-bit log-linear histograms + SharedArrayBuffer):
//   node web/src/stats.test.ts
// Verifies DecodeKey, DecodeDelta, and Pipe (all in microseconds), Uint32 wraparound on
// counters and buckets, and live Decoder occupancy across 2^32 ms timestamps.

import {
	BUCKETS,
	Count,
	Meter,
	Timed,
	bucketsOf,
	holds,
	took,
	type Decoder,
	type Rates,
	type Spread,
	type Time,
} from './stats.ts';

const RUNS = 10_000;
const READS = 10;

function random(seed: number) {
	let a = seed >>> 0;
	return (n: number) => {
		a = (a + 0x6d2b79f5) >>> 0;
		let t = a;
		t = Math.imul(t ^ (t >>> 15), t | 1);
		t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
		return ((t ^ (t >>> 14)) >>> 0) % n;
	};
}

const EVENTS = ['arrived', 'shownKey', 'shownDelta', 'decoder'] as const;
type Times = Map<number, number>;

interface Did {
	shown: number;
	bytes: number;
	decodeKeyUs: Times;
	decodeDeltaUs: Times;
	pipeUs: Times;
}

function leading(time: number): number {
	let v = time;
	let halved = 0;
	while (v >= 32) {
		v = Math.floor(v / 2);
		halved++;
	}
	return v * 2 ** halved;
}

const CUTS: number[] = [];
for (let v = 0; v < 16; v++) CUTS.push(v);
for (let doubled = 0; doubled < 28; doubled++) {
	for (let v = 16; v < 32; v++) CUTS.push(v * 2 ** doubled);
}
if (CUTS.length !== BUCKETS) {
	throw new Error(`${CUTS.length} cuts, ${BUCKETS} buckets`);
}

const count = (times: Times, cut: number, n: number) =>
	times.set(cut, (times.get(cut) ?? 0) + n);

function spreadOf(times: Times): Spread | null {
	let n = 0;
	for (const c of times.values()) n += c;
	if (n === 0) return null;
	const placed = (place: number) => {
		let before = 0;
		for (const cut of CUTS) {
			before += times.get(cut) ?? 0;
			if (before >= place) return cut / 1000;
		}
		throw new Error('a place past the times');
	};
	return {
		p50: placed(Math.ceil(n / 2)),
		p99: placed(Math.ceil((n * 99) / 100)),
	};
}

const reached = {
	idle: 0,
	keyAndDelta: 0,
	wrapped: 0,
	bucketWrapped: 0,
	tailApart: 0,
	decoderIdle: 0,
	decoding: 0,
	decodingAcrossAWrap: 0,
};

function run(seed: number) {
	const draw = random(seed);
	const fail = (why: string): never => {
		throw new Error(`seed ${seed}: ${why}`);
	};
	let at = draw(1_000_000) + draw(1000) / 1000;
	const meter = new Meter(at);
	const worker = structuredClone(meter.counts);
	let bytesTotal = 0;
	let wall =
		(400 + draw(8)) * 2 ** 32 - (draw(2) ? draw(20_000) : draw(2 ** 32));
	let inside: number | null = null;
	const seeded = new Map<number, number>();

	const counted = (time: Time, value: number) => {
		const place = bucketsOf(time) + CUTS.indexOf(leading(value));
		const held = seeded.get(place);
		if (held === undefined) return;
		if (held < 2 ** 32 && held + 1 >= 2 ** 32) reached.bucketWrapped++;
		seeded.set(place, held + 1);
	};

	for (let r = 0; r < READS; r++) {
		const did: Did = {
			shown: 0,
			bytes: 0,
			decodeKeyUs: new Map(),
			decodeDeltaUs: new Map(),
			pipeUs: new Map(),
		};
		if (r === 0) {
			did.shown = draw(2 ** 32);
			did.bytes = draw(2 ** 32);
			Atomics.add(worker, Count.Frames, did.shown);
			Atomics.add(worker, Count.Bytes, did.bytes);
			for (const [time, times] of [
				[Timed.DecodeKey, did.decodeKeyUs],
				[Timed.DecodeDelta, did.decodeDeltaUs],
				[Timed.Pipe, did.pipeUs],
			] as const) {
				for (let k = draw(4); k > 0; k--) {
					const b = draw(2) ? draw(BUCKETS) : 100 + draw(120);
					const n = draw(2) ? 2 ** 32 - 1 - draw(3) : draw(2 ** 32);
					if (times.has(CUTS[b])) continue;
					Atomics.add(worker, bucketsOf(time) + b, n);
					count(times, CUTS[b], n);
					seeded.set(bucketsOf(time) + b, n);
				}
			}
		} else {
			const events = draw(4) === 0 ? 0 : draw(260);
			for (let e = 0; e < events; e++) {
				wall += draw(50);
				const event = EVENTS[draw(EVENTS.length)];
				switch (event) {
					case 'arrived': {
						const bytes = 15 + draw(400_000);
						const pipe = draw(20) ? draw(200_000) : draw(2 ** 32);
						Atomics.add(worker, Count.Bytes, bytes);
						took(worker, Timed.Pipe, pipe);
						counted(Timed.Pipe, pipe);
						did.bytes += bytes;
						count(did.pipeUs, leading(pipe), 1);
						break;
					}
					case 'shownKey': {
						const us = draw(20) ? draw(30_000) : draw(2_000_000);
						Atomics.add(worker, Count.Frames, 1);
						took(worker, Timed.DecodeKey, us);
						counted(Timed.DecodeKey, us);
						did.shown++;
						count(did.decodeKeyUs, leading(us), 1);
						break;
					}
					case 'shownDelta': {
						const us = draw(20) ? draw(12_000) : draw(500_000);
						Atomics.add(worker, Count.Frames, 1);
						took(worker, Timed.DecodeDelta, us);
						counted(Timed.DecodeDelta, us);
						did.shown++;
						count(did.decodeDeltaUs, leading(us), 1);
						break;
					}
					case 'decoder':
						if (inside === null) {
							inside = wall + draw(1000) / 1000;
							holds(worker, { s: 'decoding', since: inside });
						} else {
							holds(worker, { s: 'idle' });
							inside = null;
						}
						break;
				}
			}
		}

		const before = bytesTotal;
		bytesTotal += did.bytes;
		if (
			r > 0 &&
			Math.floor(before / 2 ** 32) !== Math.floor(bytesTotal / 2 ** 32)
		) {
			reached.wrapped++;
		}
		if (!did.decodeKeyUs.size && !did.decodeDeltaUs.size && !did.pipeUs.size) {
			reached.idle++;
		} else if (did.decodeKeyUs.size && did.decodeDeltaUs.size) {
			reached.keyAndDelta++;
		}

		const from = at;
		at += 1 + draw(5000) + draw(1000) / 1000;
		const seconds = (at - from) / 1000;
		const expected: Rates = {
			fps: did.shown / seconds,
			kbps: (did.bytes * 8) / 1000 / seconds,
			decodeKeyMs: spreadOf(did.decodeKeyUs),
			decodeDeltaMs: spreadOf(did.decodeDeltaUs),
			pipeMs: spreadOf(did.pipeUs),
		};
		if (expected.pipeMs && expected.pipeMs.p99 > 4 * expected.pipeMs.p50) {
			reached.tailApart++;
		}
		const got = JSON.stringify(meter.read(at));
		if (got !== JSON.stringify(expected)) {
			fail(`read ${r}: ${got}, not ${JSON.stringify(expected)}`);
		}

		wall += 1 + draw(100_000);
		const decoder: Decoder =
			inside === null
				? { s: 'idle' }
				: { s: 'decoding', since: Math.floor(inside) };
		if (inside === null) reached.decoderIdle++;
		else {
			reached.decoding++;
			if (Math.floor(inside / 2 ** 32) !== Math.floor(wall / 2 ** 32)) {
				reached.decodingAcrossAWrap++;
			}
		}
		const read = JSON.stringify(meter.decoder(wall + draw(1000) / 1000));
		if (read !== JSON.stringify(decoder)) {
			fail(`read ${r}: decoder ${read}, not ${JSON.stringify(decoder)}`);
		}
	}
}

for (let seed = 1; seed <= RUNS; seed++) run(seed);
for (const [clause, n] of Object.entries(reached)) {
	if (!n) throw new Error(`stats.test: no run reached ${clause}`);
}

// Explicit regression checks: zero/negative elapsed time and cross-thread clock skew.
{
	const meter = new Meter(1000);
	Atomics.add(meter.counts, Count.Frames, 5);
	Atomics.add(meter.counts, Count.Bytes, 4000);
	const zeroDelta = meter.read(1000);
	if (zeroDelta.fps !== 0 || zeroDelta.kbps !== 0) {
		throw new Error(
			`zero-delta read must return 0 fps/kbps, got ${JSON.stringify(zeroDelta)}`
		);
	}
	const negDelta = meter.read(950);
	if (negDelta.fps !== 0 || negDelta.kbps !== 0) {
		throw new Error(
			`negative-delta read must return 0 fps/kbps, got ${JSON.stringify(negDelta)}`
		);
	}

	// Worker timestamp 5 ms ahead of main-thread clock must clamp to `now` instead of 49.7d underflow.
	holds(meter.counts, { s: 'decoding', since: 1_700_000_000_005 });
	const skewed = meter.decoder(1_700_000_000_000);
	if (skewed.s !== 'decoding' || skewed.since !== 1_700_000_000_000) {
		throw new Error(
			`clock skew underflowed decoder.since: ${JSON.stringify(skewed)}`
		);
	}
}

console.log(`stats: ${RUNS} runs ok`, reached);
