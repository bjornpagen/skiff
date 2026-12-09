// Property-based tests for the WebCodecs VideoDecoder pipeline (frames.ts):
//   node web/src/frames.test.ts
// Verifies normal key/delta decoding, recoverable `lost(version)` on delta decode throw /
// async delta error / idle decoder loss followed by delta, fatal `failed(why)` on
// NotSupportedError / keyframe failure / unsupported codec check, and Meter decoder state.

import {
	Frames,
	type CodecCheck,
	type FrameMeta,
	type World,
} from './frames.ts';
import { Meter, holds, type Decoder } from './stats.ts';

function assert(cond: boolean, msg: string): void {
	if (!cond) throw new Error(msg);
}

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

interface FakeDec {
	readonly codec: string;
	open: boolean;
	closes: number;
	failed: boolean;
	held: number[];
}

interface Picture {
	lets: number;
	presented: boolean;
}

const reached = {
	openedKey: 0,
	decodedDelta: 0,
	deltaThrowLost: 0,
	deltaAsyncErrorLost: 0,
	idleErrorThenDeltaLost: 0,
	idleErrorThenKeyReopen: 0,
	keyThrowFailed: 0,
	keyAsyncErrorFailed: 0,
	notSupportedFailed: 0,
	unsupportedCheckFailed: 0,
	lateOutputLetGo: 0,
	lateErrorIgnored: 0,
};

const RUNS = 8_000;
const STEPS = 70;

for (let seed = 1; seed <= RUNS; seed++) {
	const draw = random(seed);
	const decs: FakeDec[] = [];
	const pictures: Picture[] = [];
	const meter = new Meter(0);

	let activeCheck: CodecCheck | undefined = undefined;
	let toldCodec: string | undefined = undefined;
	let liveDec: FakeDec | undefined = undefined;
	let inFlight:
		| { version: number; coding: 'key' | 'delta'; at: number }
		| undefined = undefined;
	let lastLost: number | undefined = undefined;
	let failedCount = 0;
	let phase: 'none' | 'ready' | 'open' = 'none';
	let throwOnOpen = false;
	let throwOnDecode = false;

	const world: World<FakeDec, Picture, number> = {
		check(c) {
			activeCheck = c;
		},
		decodes(codec) {
			assert(toldCodec === undefined, `seed ${seed}: double decodes(${codec})`);
			toldCodec = codec;
		},
		decodesNothing() {
			assert(toldCodec !== undefined, `seed ${seed}: double decodesNothing`);
			toldCodec = undefined;
		},
		open(codec) {
			if (throwOnOpen) throw new TypeError('bad codec');
			const dec: FakeDec = {
				codec,
				open: true,
				closes: 0,
				failed: false,
				held: [],
			};
			decs.push(dec);
			liveDec = dec;
			return dec;
		},
		decode(dec, _coding, at) {
			assert(dec.open && dec === liveDec, `seed ${seed}: decode on bad dec`);
			if (throwOnDecode) throw new DOMException('corrupt', 'DataError');
			dec.held.push(at);
		},
		decoder(state: Decoder) {
			holds(meter.counts, state);
		},
		close(dec) {
			assert(dec.open, `seed ${seed}: closed twice`);
			dec.open = false;
			dec.closes++;
			dec.held.length = 0;
		},
		letGo(p) {
			p.lets++;
		},
		present(p, version, coding, since) {
			assert(
				inFlight !== undefined &&
					inFlight.version === version &&
					inFlight.coding === coding &&
					inFlight.at === since,
				`seed ${seed}: present metadata mismatch`
			);
			p.lets++;
			p.presented = true;
			inFlight = undefined;
		},
		lost(version) {
			lastLost = version;
			inFlight = undefined;
		},
		failed() {
			failedCount++;
			inFlight = undefined;
			phase = 'none';
		},
	};

	const frames = new Frames(world);
	let nextVer = 1;

	const getLive = (): FakeDec | undefined => liveDec;
	const getInFlight = () => inFlight;
	const getActiveCheck = (): CodecCheck | undefined => activeCheck;
	const getLastLost = (): number | undefined => lastLost;
	const getFailedCount = (): number => failedCount;

	const startSession = () => {
		frames.openSession('av01.0.08M.08');
		phase = 'ready';
		inFlight = undefined;
		liveDec = undefined;
	};
	startSession();

	for (let step = 1; step <= STEPS; step++) {
		if (phase === 'none') startSession();
		const r = draw(100);
		lastLost = undefined;
		const failedBefore = getFailedCount();
		const curInFlight = getInFlight();
		const curLive = getLive();
		const curCheck = getActiveCheck();

		if (r < 35 && curInFlight === undefined) {
			const ver = nextVer++;
			const coding: 'key' | 'delta' =
				phase === 'ready'
					? draw(4) === 0
						? 'delta'
						: 'key'
					: draw(4) === 0
						? 'key'
						: 'delta';
			throwOnOpen = coding === 'key' && phase === 'ready' && draw(25) === 0;
			throwOnDecode = draw(15) === 0;
			const meta: FrameMeta = { version: ver, coding };
			const wasReady = phase === 'ready';
			const hadPriorDec = decs.length > 0;
			frames.decode(step, meta, ver);
			throwOnOpen = false;
			throwOnDecode = false;

			const lostNow = getLastLost();
			if (wasReady && coding === 'delta') {
				assert(lostNow === ver, `seed ${seed}: delta while ready must lost()`);
				if (hadPriorDec) reached.idleErrorThenDeltaLost++;
			} else if (getFailedCount() > failedBefore) {
				if (coding === 'key') reached.keyThrowFailed++;
			} else if (lostNow !== undefined) {
				assert(coding === 'delta', 'only delta throw triggers lost');
				assert(lostNow === ver, 'lost version mismatch');
				phase = 'ready';
				liveDec = undefined;
				reached.deltaThrowLost++;
			} else {
				if (wasReady && coding === 'key') {
					if (hadPriorDec) reached.idleErrorThenKeyReopen++;
					else reached.openedKey++;
				} else if (coding === 'delta') {
					reached.decodedDelta++;
				}
				phase = 'open';
				inFlight = { version: ver, coding, at: step };
				const m = meter.decoder(step + 1);
				assert(
					m.s === 'decoding' && m.since === step,
					`seed ${seed}: meter should read decoding since ${step}`
				);
			}
		} else if (r < 68 && curInFlight !== undefined && curLive !== undefined) {
			const p: Picture = { lets: 0, presented: false };
			pictures.push(p);
			curLive.held.shift();
			frames.output(curLive, p);
			assert(p.presented && p.lets === 1, 'live output must present once');
			assert(meter.decoder(step + 1).s === 'idle', 'meter idle after output');
		} else if (r < 80 && curLive !== undefined && curLive.open) {
			const dec = curLive;
			const isNotSupported = draw(5) === 0;
			const name = isNotSupported ? 'NotSupportedError' : 'EncodingError';
			dec.open = false;
			dec.failed = true;
			dec.held.length = 0;
			const wasInFlight = curInFlight;
			frames.error(dec, name, 'boom');
			liveDec = undefined;

			if (isNotSupported) {
				assert(
					getFailedCount() === failedBefore + 1,
					'NotSupportedError fatal'
				);
				reached.notSupportedFailed++;
			} else if (wasInFlight !== undefined) {
				if (wasInFlight.coding === 'key') {
					assert(getFailedCount() === failedBefore + 1, 'keyframe error fatal');
					reached.keyAsyncErrorFailed++;
				} else {
					assert(
						getLastLost() === wasInFlight.version,
						'delta async error triggers lost()'
					);
					phase = 'ready';
					reached.deltaAsyncErrorLost++;
				}
			} else {
				assert(getFailedCount() === failedBefore, 'idle error is recoverable');
				phase = 'ready';
			}
		} else if (r < 87 && curCheck !== undefined) {
			frames.unsupported(curCheck);
			assert(getFailedCount() === failedBefore + 1, 'unsupported check fatal');
			reached.unsupportedCheckFailed++;
		} else if (r < 94 && decs.length > 0) {
			// Stale output or error from a closed/old decoder.
			const old = decs[draw(decs.length)];
			if (old !== curLive || curInFlight === undefined) {
				const p: Picture = { lets: 0, presented: false };
				pictures.push(p);
				frames.output(old, p);
				assert(!p.presented && p.lets === 1, 'stale output letGo once');
				reached.lateOutputLetGo++;
			}
			if (old !== curLive) {
				frames.error(old, 'EncodingError', 'late');
				assert(getFailedCount() === failedBefore, 'late error ignored');
				reached.lateErrorIgnored++;
			}
		} else {
			frames.closed();
			phase = 'none';
			inFlight = undefined;
			liveDec = undefined;
		}
	}

	frames.closed();
	for (const d of decs) {
		assert(
			!d.open && d.closes + Number(d.failed) === 1,
			`seed ${seed}: decoder leaked (closes=${d.closes}, failed=${d.failed})`
		);
	}
	for (const p of pictures) {
		assert(p.lets === 1, `seed ${seed}: picture lets=${p.lets}`);
	}
}

for (const [clause, n] of Object.entries(reached)) {
	assert(n > 0, `frames.test: never reached ${clause}`);
}
console.log(`frames: ${RUNS} runs ok`, reached);
