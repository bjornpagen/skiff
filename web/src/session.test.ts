// Exhaustive property-based and trace-replay tests for web/src/session/:
//   node web/src/session.test.ts
// Covers unkeyed/keyed/ended transitions, Expecting (FirstKey | ResyncKey | Any),
// decoderLost -> Took + Watch(HoldsNothing) -> ResyncKey discarding stale deltas with Took,
// lane reopen while free or drainingHeld, full audio/mic decoupling, schema mismatch,
// displaced/refused/relay terminal and retryable ends, and a clean trace-replay helper
// matching proto/fixtures.proto's SessionTrace for Phase 3 sessions.binpb replay.

import {
	Session,
	describeEnd,
	holdsOf,
	isTerminalEnd,
	type End,
	type Expecting,
	type SessionAction,
	type SessionEvent,
} from './session/index.ts';
import {
	SCHEMA_DIGEST,
	encodeLaneOpening,
	encodeUp,
	type AudioPacket,
	type AudioStatus,
	type AudioWish,
	type Frame,
	type Open,
} from './wire/index.ts';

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

function sameValue(a: unknown, b: unknown): boolean {
	if (a instanceof Uint8Array && b instanceof Uint8Array) {
		if (a.byteLength !== b.byteLength) return false;
		for (let i = 0; i < a.byteLength; i++) {
			if (a[i] !== b[i]) return false;
		}
		return true;
	}
	if (typeof a === 'bigint' || typeof b === 'bigint') return a === b;
	if (
		typeof a !== 'object' ||
		typeof b !== 'object' ||
		a === null ||
		b === null
	) {
		return a === b;
	}
	if (Array.isArray(a) || Array.isArray(b)) {
		return (
			Array.isArray(a) &&
			Array.isArray(b) &&
			a.length === b.length &&
			a.every((v, i) => sameValue(v, b[i]))
		);
	}
	const ea = Object.entries(a);
	const mb = new Map<string, unknown>(Object.entries(b));
	return (
		ea.length === mb.size &&
		ea.every(([k, v]) => mb.has(k) && sameValue(v, mb.get(k)))
	);
}

// ---------------------------------------------------------------------------
// Trace-replay helper ready for apple/Fixtures/sessions.binpb (Phase 3).

export interface SessionTraceStep {
	readonly event: SessionEvent;
	readonly expectedActions: readonly SessionAction[];
}

export interface SessionTraceSpec {
	readonly name: string;
	readonly initialWatch: boolean;
	readonly initialAudio: AudioWish;
	readonly steps: readonly SessionTraceStep[];
}

export function replaySessionTrace(trace: SessionTraceSpec): void {
	const { session, actions: initActions } = Session.begin({
		wantsVideo: trace.initialWatch,
		wantsAudio: trace.initialAudio,
	});
	assert(
		sameValue(initActions, [{ kind: 'connectLane' }]),
		`${trace.name}: initial actions mismatch`
	);
	for (let i = 0; i < trace.steps.length; i++) {
		const step = trace.steps[i];
		const got = session.handle(step.event);
		for (const action of got) {
			if (action.kind === 'send') encodeUp(action.up);
			if (action.kind === 'attachLane') encodeLaneOpening(action.opening);
		}
		assert(
			sameValue(got, step.expectedActions),
			`${trace.name}[${i}] (${step.event.kind}):\n  got:  ${JSON.stringify(got, (_: string, v: unknown): unknown => (typeof v === 'bigint' ? v.toString() : v))}\n  want: ${JSON.stringify(step.expectedActions, (_: string, v: unknown): unknown => (typeof v === 'bigint' ? v.toString() : v))}`
		);
	}
}

const CAP = new Uint8Array(32).fill(0x42);
const GOOD_OPEN: Open = {
	capability: CAP,
	codec: 'av01.0.08M.08',
	schema: SCHEMA_DIGEST,
};
const BAD_SCHEMA_OPEN: Open = {
	capability: CAP,
	codec: 'av01.0.08M.08',
	schema: new Uint8Array(32).fill(0x99),
};

const mkFrame = (version: number, coding: 'key' | 'delta'): Frame => ({
	version,
	coding,
	pipeUs: 1200,
	av1: new Uint8Array([0x12, 0x00, version & 0xff]),
});

const mkAudio = (ptsUs: bigint): AudioPacket => ({
	ptsUs,
	samples: 480,
	channels: 'stereo',
	opus: new Uint8Array([0xfc, 0x01, 0x02]),
});

// ---------------------------------------------------------------------------
// Deterministic traces exercising every critical protocol invariant.

const TRACES: readonly SessionTraceSpec[] = [
	{
		name: 'decoder_lost_resync_discards_stale_deltas_with_took',
		initialWatch: true,
		initialAudio: 'on',
		steps: [
			{ event: { kind: 'laneConnected' }, expectedActions: [] },
			{
				event: { kind: 'down', down: { kind: 'open', open: GOOD_OPEN } },
				expectedActions: [
					{ kind: 'open', open: GOOD_OPEN },
					{
						kind: 'send',
						up: { kind: 'watch', watch: { holds: { kind: 'nothing' } } },
					},
					{ kind: 'send', up: { kind: 'audio', audio: 'on' } },
					{
						kind: 'attachLane',
						opening: { capability: CAP, holds: { kind: 'nothing' } },
					},
				],
			},
			{
				event: { kind: 'down', down: { kind: 'laneAttached' } },
				expectedActions: [],
			},
			{
				event: { kind: 'frame', frame: mkFrame(1, 'key') },
				expectedActions: [{ kind: 'decode', frame: mkFrame(1, 'key') }],
			},
			{
				event: { kind: 'decoded', version: 1 },
				expectedActions: [
					{ kind: 'send', up: { kind: 'took', took: { version: 1 } } },
				],
			},
			{
				event: { kind: 'frame', frame: mkFrame(2, 'delta') },
				expectedActions: [{ kind: 'decode', frame: mkFrame(2, 'delta') }],
			},
			// Decoder loses context on delta 2 -> Took(2) + Watch(HoldsNothing), stay on lane, enter ResyncKey!
			{
				event: { kind: 'decoderLost', version: 2 },
				expectedActions: [
					{ kind: 'send', up: { kind: 'took', took: { version: 2 } } },
					{
						kind: 'send',
						up: { kind: 'watch', watch: { holds: { kind: 'nothing' } } },
					},
				],
			},
			// Stale in-flight deltas 3 & 4 discarded without decoding, BOTH answered with Took!
			{
				event: { kind: 'frame', frame: mkFrame(3, 'delta') },
				expectedActions: [
					{ kind: 'send', up: { kind: 'took', took: { version: 3 } } },
				],
			},
			// Audio keeps playing unimpeded during video ResyncKey and sends NO Took!
			{
				event: {
					kind: 'down',
					down: { kind: 'audio', audio: mkAudio(10_000n) },
				},
				expectedActions: [{ kind: 'play', packet: mkAudio(10_000n) }],
			},
			{
				event: { kind: 'frame', frame: mkFrame(4, 'delta') },
				expectedActions: [
					{ kind: 'send', up: { kind: 'took', took: { version: 4 } } },
				],
			},
			// Recovery keyframe 5 decodes and returns Expecting to Any(5)!
			{
				event: { kind: 'frame', frame: mkFrame(5, 'key') },
				expectedActions: [{ kind: 'decode', frame: mkFrame(5, 'key') }],
			},
			{
				event: { kind: 'decoded', version: 5 },
				expectedActions: [
					{ kind: 'send', up: { kind: 'took', took: { version: 5 } } },
				],
			},
			// Next delta 6 decodes normally!
			{
				event: { kind: 'frame', frame: mkFrame(6, 'delta') },
				expectedActions: [{ kind: 'decode', frame: mkFrame(6, 'delta') }],
			},
		],
	},
	{
		name: 'delta_before_first_keyframe_is_fault',
		initialWatch: true,
		initialAudio: 'off',
		steps: [
			{ event: { kind: 'laneConnected' }, expectedActions: [] },
			{
				event: { kind: 'down', down: { kind: 'open', open: GOOD_OPEN } },
				expectedActions: [
					{ kind: 'open', open: GOOD_OPEN },
					{
						kind: 'send',
						up: { kind: 'watch', watch: { holds: { kind: 'nothing' } } },
					},
					{ kind: 'send', up: { kind: 'audio', audio: 'off' } },
					{
						kind: 'attachLane',
						opening: { capability: CAP, holds: { kind: 'nothing' } },
					},
				],
			},
			{
				event: { kind: 'frame', frame: mkFrame(1, 'delta') },
				expectedActions: [
					{ kind: 'end', end: { kind: 'deltaBeforeKeyframe' } },
				],
			},
		],
	},
	{
		name: 'schema_mismatch_is_terminal',
		initialWatch: true,
		initialAudio: 'off',
		steps: [
			{
				event: { kind: 'down', down: { kind: 'open', open: BAD_SCHEMA_OPEN } },
				expectedActions: [{ kind: 'end', end: { kind: 'mismatch' } }],
			},
			// Nothing runs after end.
			{
				event: { kind: 'say', up: { kind: 'leave' } },
				expectedActions: [],
			},
		],
	},
	{
		name: 'lane_ended_while_decoding_drains_then_reopens_with_through',
		initialWatch: true,
		initialAudio: 'off',
		steps: [
			{ event: { kind: 'laneConnected' }, expectedActions: [] },
			{
				event: { kind: 'down', down: { kind: 'open', open: GOOD_OPEN } },
				expectedActions: [
					{ kind: 'open', open: GOOD_OPEN },
					{
						kind: 'send',
						up: { kind: 'watch', watch: { holds: { kind: 'nothing' } } },
					},
					{ kind: 'send', up: { kind: 'audio', audio: 'off' } },
					{
						kind: 'attachLane',
						opening: { capability: CAP, holds: { kind: 'nothing' } },
					},
				],
			},
			{
				event: { kind: 'down', down: { kind: 'laneAttached' } },
				expectedActions: [],
			},
			{
				event: { kind: 'frame', frame: mkFrame(10, 'key') },
				expectedActions: [{ kind: 'decode', frame: mkFrame(10, 'key') }],
			},
			// Lane drops while frame 10 is still in decoder -> waits in drainingHeld.
			{
				event: { kind: 'laneEnded', detail: 'eof' },
				expectedActions: [],
			},
			// Frame 10 finishes decoding -> emits Took(10) + connectLane.
			{
				event: { kind: 'decoded', version: 10 },
				expectedActions: [
					{ kind: 'send', up: { kind: 'took', took: { version: 10 } } },
					{ kind: 'connectLane' },
				],
			},
			// Reconnected lane announces Holds::Through(10).
			{
				event: { kind: 'laneConnected' },
				expectedActions: [
					{
						kind: 'attachLane',
						opening: {
							capability: CAP,
							holds: { kind: 'through', version: 10 },
						},
					},
				],
			},
		],
	},
	{
		name: 'audio_and_mic_status_and_packets_decoupled_from_video',
		initialWatch: false,
		initialAudio: 'off',
		steps: [
			{
				event: { kind: 'down', down: { kind: 'open', open: GOOD_OPEN } },
				expectedActions: [
					{ kind: 'open', open: GOOD_OPEN },
					{ kind: 'send', up: { kind: 'unwatch' } },
					{ kind: 'send', up: { kind: 'audio', audio: 'off' } },
				],
			},
			// Audio dropped while wantsAudio == 'off'.
			{
				event: { kind: 'down', down: { kind: 'audio', audio: mkAudio(100n) } },
				expectedActions: [],
			},
			// Turning audio on sends Up.audio('on').
			{
				event: { kind: 'wantsAudio', wish: 'on' },
				expectedActions: [{ kind: 'send', up: { kind: 'audio', audio: 'on' } }],
			},
			// Now audio plays even with video unwatched and lane still opening!
			{
				event: { kind: 'down', down: { kind: 'audio', audio: mkAudio(200n) } },
				expectedActions: [{ kind: 'play', packet: mkAudio(200n) }],
			},
			{
				event: {
					kind: 'down',
					down: { kind: 'audioStatus', status: { kind: 'active' } },
				},
				expectedActions: [{ kind: 'audioStatus', status: { kind: 'active' } }],
			},
			{
				event: {
					kind: 'down',
					down: {
						kind: 'micStatus',
						status: { kind: 'unavailable', detail: 'no sink' },
					},
				},
				expectedActions: [
					{
						kind: 'micStatus',
						status: { kind: 'unavailable', detail: 'no sink' },
					},
				],
			},
			{
				event: { kind: 'say', up: { kind: 'mic', mic: 'on' } },
				expectedActions: [{ kind: 'send', up: { kind: 'mic', mic: 'on' } }],
			},
		],
	},
];

for (const trace of TRACES) replaySessionTrace(trace);

// Verify terminal classification & non-empty human descriptions for every End kind.
const SAMPLE_ENDS: readonly End[] = [
	{ kind: 'closed' },
	{ kind: 'displaced' },
	{ kind: 'refused', detail: 'bad key' },
	{ kind: 'mismatch' },
	{ kind: 'relay', ended: { kind: 'noDoor' } },
	{ kind: 'relay', ended: { kind: 'ssh', detail: 'exit 255' } },
	{ kind: 'relay', ended: { kind: 'controlEnded', detail: 'eof' } },
	{ kind: 'relay', ended: { kind: 'laneRefused', detail: 'enoent' } },
	{ kind: 'relay', ended: { kind: 'malformed', detail: 'varint' } },
	{ kind: 'controlEnded', detail: 'closed' },
	{ kind: 'wire', rule: 'UNKNOWN_FIELD', detail: 'tag 99' },
	{ kind: 'secondOpen' },
	{ kind: 'unexpectedMessage', detail: 'early' },
	{ kind: 'laneRefused', detail: 'refused' },
	{ kind: 'laneEndedBeforeAttached', detail: 'eof' },
	{ kind: 'deltaBeforeKeyframe' },
	{ kind: 'decoderFailed', detail: 'unsupported' },
];
for (const e of SAMPLE_ENDS) {
	assert(describeEnd(e).length > 0, `empty description for ${e.kind}`);
	const wantTerminal = e.kind === 'displaced' || e.kind === 'mismatch';
	assert(
		isTerminalEnd(e) === wantTerminal,
		`isTerminalEnd(${e.kind}) mismatch`
	);
}

// ---------------------------------------------------------------------------
// Seeded property-based oracle over 10,000 randomized sessions.

const RUNS = 10_000;
const STEPS = 90;

const reached = {
	openBeforeLane: 0,
	laneBeforeOpen: 0,
	schemaMismatch: 0,
	secondOpen: 0,
	decodedKey: 0,
	decodedDelta: 0,
	deltaBeforeFirstKey: 0,
	decoderLostWithWatch: 0,
	decoderLostWithoutWatch: 0,
	resyncDiscardedDelta: 0,
	resyncRecoveredKey: 0,
	laneReopenedFree: 0,
	laneReopenedDraining: 0,
	laneEndedUnconfirmed: 0,
	audioPlayed: 0,
	audioDropped: 0,
	audioStatus: 0,
	micStatus: 0,
	displaced: 0,
	relayEnded: 0,
};

for (let seed = 1; seed <= RUNS; seed++) {
	const draw = random(seed);
	let wantsVideo = draw(2) === 1;
	let wantsAudio: AudioWish = draw(2) === 1 ? 'on' : 'off';
	const { session } = Session.begin({ wantsVideo, wantsAudio });

	// Independent oracle tracking expected protocol state.
	let phase: 'unkeyed' | 'keyed' | 'ended' = 'unkeyed';
	let unkeyedLane: 'asking' | 'connected' = 'asking';
	let expecting: Expecting = { kind: 'firstKey' };
	let lane: 'opening' | 'free' | 'held' | 'drainingHeld' = 'opening';
	let standing: 'unconfirmed' | 'attached' = 'unconfirmed';
	let heldVersion = 0;
	let nextVersion = 1;

	for (let step = 0; step < STEPS; step++) {
		const r = draw(100);
		let event: SessionEvent;
		if (phase === 'unkeyed') {
			if (r < 35) {
				event = { kind: 'laneConnected' };
			} else if (r < 75) {
				event = {
					kind: 'down',
					down: {
						kind: 'open',
						open: draw(15) === 0 ? BAD_SCHEMA_OPEN : GOOD_OPEN,
					},
				};
			} else if (r < 85) {
				event = { kind: 'wantsVideo', on: draw(2) === 1 };
			} else if (r < 93) {
				event = { kind: 'wantsAudio', wish: draw(2) === 1 ? 'on' : 'off' };
			} else if (r < 97) {
				event = {
					kind: 'down',
					down: { kind: 'ended', ended: { kind: 'displaced' } },
				};
			} else {
				event = { kind: 'down', down: { kind: 'laneAttached' } };
			}
		} else if (r < 12 && lane === 'opening') {
			event = { kind: 'laneConnected' };
		} else if (
			r < 24 &&
			(lane === 'free' || lane === 'held') &&
			standing === 'unconfirmed'
		) {
			event = { kind: 'down', down: { kind: 'laneAttached' } };
		} else if (r < 42 && lane === 'free') {
			const coding: 'key' | 'delta' =
				expecting.kind === 'firstKey'
					? draw(12) === 0
						? 'delta'
						: 'key'
					: draw(3) === 0
						? 'key'
						: 'delta';
			event = { kind: 'frame', frame: mkFrame(nextVersion++, coding) };
		} else if (r < 58 && (lane === 'held' || lane === 'drainingHeld')) {
			event =
				draw(4) === 0
					? { kind: 'decoderLost', version: heldVersion }
					: { kind: 'decoded', version: heldVersion };
		} else if (r < 70) {
			event = { kind: 'laneEnded', detail: 'eof' };
		} else if (r < 79) {
			event = {
				kind: 'down',
				down: { kind: 'audio', audio: mkAudio(BigInt(step * 10_000)) },
			};
		} else if (r < 84) {
			const st: AudioStatus =
				draw(2) === 0 ? { kind: 'active' } : { kind: 'off' };
			event = {
				kind: 'down',
				down:
					draw(2) === 0
						? { kind: 'audioStatus', status: st }
						: { kind: 'micStatus', status: st },
			};
		} else if (r < 89) {
			event = { kind: 'wantsVideo', on: draw(2) === 1 };
		} else if (r < 93) {
			event = { kind: 'wantsAudio', wish: draw(2) === 1 ? 'on' : 'off' };
		} else if (r < 96) {
			event = {
				kind: 'say',
				up: draw(2) === 0 ? { kind: 'mic', mic: 'on' } : { kind: 'leave' },
			};
		} else if (r === 96) {
			event = { kind: 'down', down: { kind: 'open', open: GOOD_OPEN } };
		} else if (r === 97) {
			event = {
				kind: 'down',
				down: { kind: 'ended', ended: { kind: 'displaced' } },
			};
		} else if (r === 98) {
			event = { kind: 'relayEnded', ended: { kind: 'noDoor' } };
		} else {
			event = { kind: 'laneConnected' };
		}

		const got = session.handle(event);

		// Validate every wire action produced.
		for (const a of got) {
			if (a.kind === 'send') encodeUp(a.up);
			if (a.kind === 'attachLane') encodeLaneOpening(a.opening);
		}

		// Oracle step check.
		if (phase === 'ended') {
			assert(got.length === 0, `seed ${seed}: actions after ended`);
			continue;
		}

		switch (event.kind) {
			case 'laneConnected':
				if (phase === 'unkeyed' && unkeyedLane === 'asking') {
					unkeyedLane = 'connected';
					assert(got.length === 0, 'unkeyed laneConnected emits nothing');
				} else if (phase === 'keyed' && lane === 'opening') {
					const h = holdsOf(expecting);
					if (h.kind === 'nothing') expecting = { kind: 'firstKey' };
					lane = 'free';
					standing = 'unconfirmed';
					assert(
						sameValue(got, [
							{ kind: 'attachLane', opening: { capability: CAP, holds: h } },
						]),
						`seed ${seed}: attachLane mismatch`
					);
				} else {
					assert(got.length === 0, 'duplicate laneConnected ignored');
				}
				break;
			case 'down':
				if (phase === 'unkeyed') {
					if (event.down.kind === 'open') {
						if (event.down.open === BAD_SCHEMA_OPEN) {
							phase = 'ended';
							reached.schemaMismatch++;
							assert(
								sameValue(got, [{ kind: 'end', end: { kind: 'mismatch' } }]),
								'mismatch end expected'
							);
						} else {
							phase = 'keyed';
							expecting = { kind: 'firstKey' };
							const want: SessionAction[] = [
								{ kind: 'open', open: GOOD_OPEN },
								{
									kind: 'send',
									up: wantsVideo
										? { kind: 'watch', watch: { holds: { kind: 'nothing' } } }
										: { kind: 'unwatch' },
								},
								{ kind: 'send', up: { kind: 'audio', audio: wantsAudio } },
							];
							if (unkeyedLane === 'connected') {
								reached.laneBeforeOpen++;
								lane = 'free';
								standing = 'unconfirmed';
								want.push({
									kind: 'attachLane',
									opening: { capability: CAP, holds: { kind: 'nothing' } },
								});
							} else {
								reached.openBeforeLane++;
								lane = 'opening';
							}
							assert(sameValue(got, want), `seed ${seed}: open mismatch`);
						}
					} else if (event.down.kind === 'ended') {
						phase = 'ended';
						reached.displaced++;
						assert(got.at(-1)?.kind === 'end', 'ended expected');
					} else {
						phase = 'ended';
						assert(got.at(-1)?.kind === 'end', 'unexpected down ends session');
					}
				} else if (event.down.kind === 'open') {
					phase = 'ended';
					reached.secondOpen++;
					assert(
						sameValue(got, [{ kind: 'end', end: { kind: 'secondOpen' } }]),
						'secondOpen expected'
					);
				} else if (event.down.kind === 'laneAttached') {
					if (
						(lane === 'free' || lane === 'held') &&
						standing === 'unconfirmed'
					) {
						standing = 'attached';
						assert(got.length === 0, 'laneAttached emits nothing');
					} else {
						phase = 'ended';
						assert(got.at(-1)?.kind === 'end', 'bad laneAttached ends session');
					}
				} else if (event.down.kind === 'audio') {
					if (wantsAudio === 'on') {
						reached.audioPlayed++;
						assert(
							sameValue(got, [{ kind: 'play', packet: event.down.audio }]),
							'audio should play without Took'
						);
					} else {
						reached.audioDropped++;
						assert(got.length === 0, 'audio dropped when off');
					}
				} else if (event.down.kind === 'audioStatus') {
					reached.audioStatus++;
					assert(
						sameValue(got, [
							{ kind: 'audioStatus', status: event.down.status },
						]),
						'audioStatus forwarded'
					);
				} else if (event.down.kind === 'micStatus') {
					reached.micStatus++;
					assert(
						sameValue(got, [{ kind: 'micStatus', status: event.down.status }]),
						'micStatus forwarded'
					);
				} else if (event.down.kind === 'ended') {
					phase = 'ended';
					reached.displaced++;
					assert(
						sameValue(got, [{ kind: 'end', end: { kind: 'displaced' } }]),
						'displaced expected'
					);
				}
				break;
			case 'frame':
				if (phase !== 'keyed' || lane !== 'free') {
					phase = 'ended';
					assert(got.at(-1)?.kind === 'end', 'unexpected frame ends');
				} else if (
					expecting.kind === 'firstKey' &&
					event.frame.coding === 'delta'
				) {
					phase = 'ended';
					reached.deltaBeforeFirstKey++;
					assert(
						sameValue(got, [
							{ kind: 'end', end: { kind: 'deltaBeforeKeyframe' } },
						]),
						'deltaBeforeKeyframe expected'
					);
				} else if (
					expecting.kind === 'resyncKey' &&
					event.frame.coding === 'delta'
				) {
					reached.resyncDiscardedDelta++;
					assert(
						sameValue(got, [
							{
								kind: 'send',
								up: { kind: 'took', took: { version: event.frame.version } },
							},
						]),
						'resync delta must discard and send Took'
					);
				} else {
					if (expecting.kind === 'resyncKey') reached.resyncRecoveredKey++;
					lane = 'held';
					heldVersion = event.frame.version;
					assert(
						sameValue(got, [{ kind: 'decode', frame: event.frame }]),
						'decode expected'
					);
				}
				break;
			case 'decoded':
				if (
					phase === 'keyed' &&
					(lane === 'held' || lane === 'drainingHeld') &&
					event.version === heldVersion
				) {
					if (expecting.kind === 'any') reached.decodedDelta++;
					else reached.decodedKey++;
					expecting = { kind: 'any', through: heldVersion };
					if (lane === 'held') {
						lane = 'free';
						assert(
							sameValue(got, [
								{
									kind: 'send',
									up: { kind: 'took', took: { version: heldVersion } },
								},
							]),
							'decoded emits Took'
						);
					} else {
						lane = 'opening';
						reached.laneReopenedDraining++;
						assert(
							sameValue(got, [
								{
									kind: 'send',
									up: { kind: 'took', took: { version: heldVersion } },
								},
								{ kind: 'connectLane' },
							]),
							'draining decoded emits Took + connectLane'
						);
					}
				} else {
					assert(got.length === 0, 'stale decoded ignored');
				}
				break;
			case 'decoderLost':
				if (
					phase === 'keyed' &&
					(lane === 'held' || lane === 'drainingHeld') &&
					event.version === heldVersion
				) {
					expecting = { kind: 'resyncKey' };
					const want: SessionAction[] = [
						{
							kind: 'send',
							up: { kind: 'took', took: { version: heldVersion } },
						},
					];
					if (wantsVideo) {
						reached.decoderLostWithWatch++;
						want.push({
							kind: 'send',
							up: { kind: 'watch', watch: { holds: { kind: 'nothing' } } },
						});
					} else {
						reached.decoderLostWithoutWatch++;
					}
					if (lane === 'held') {
						lane = 'free';
					} else {
						lane = 'opening';
						want.push({ kind: 'connectLane' });
					}
					assert(sameValue(got, want), `seed ${seed}: decoderLost mismatch`);
				} else {
					assert(got.length === 0, 'stale decoderLost ignored');
				}
				break;
			case 'laneEnded':
				if (phase === 'keyed' && lane === 'free') {
					if (standing === 'unconfirmed') {
						phase = 'ended';
						reached.laneEndedUnconfirmed++;
						assert(got.at(-1)?.kind === 'end', 'unconfirmed laneEnded ends');
					} else {
						lane = 'opening';
						reached.laneReopenedFree++;
						assert(sameValue(got, [{ kind: 'connectLane' }]), 'reopen lane');
					}
				} else if (phase === 'keyed' && lane === 'held') {
					if (standing === 'unconfirmed') {
						phase = 'ended';
						reached.laneEndedUnconfirmed++;
						assert(
							got.at(-1)?.kind === 'end',
							'unconfirmed held laneEnded ends'
						);
					} else {
						lane = 'drainingHeld';
						assert(got.length === 0, 'drainingHeld waits for decoder');
					}
				} else {
					assert(got.length === 0, 'laneEnded ignored');
				}
				break;
			case 'wantsVideo':
				if (wantsVideo !== event.on) {
					wantsVideo = event.on;
					if (phase === 'keyed') {
						const up = wantsVideo
							? ({
									kind: 'watch',
									watch: { holds: holdsOf(expecting) },
								} as const)
							: ({ kind: 'unwatch' } as const);
						assert(sameValue(got, [{ kind: 'send', up }]), 'wantsVideo send');
					} else {
						assert(got.length === 0, 'unkeyed wantsVideo buffered');
					}
				} else {
					assert(got.length === 0, 'unchanged wantsVideo ignored');
				}
				break;
			case 'wantsAudio':
				if (wantsAudio !== event.wish) {
					wantsAudio = event.wish;
					if (phase === 'keyed') {
						assert(
							sameValue(got, [
								{ kind: 'send', up: { kind: 'audio', audio: wantsAudio } },
							]),
							'wantsAudio send'
						);
					} else {
						assert(got.length === 0, 'unkeyed wantsAudio buffered');
					}
				} else {
					assert(got.length === 0, 'unchanged wantsAudio ignored');
				}
				break;
			case 'say':
				assert(
					sameValue(
						got,
						phase === 'keyed' ? [{ kind: 'send', up: event.up }] : []
					),
					'say forwarded only when keyed'
				);
				break;
			case 'relayEnded':
				phase = 'ended';
				reached.relayEnded++;
				assert(
					sameValue(got, [
						{ kind: 'end', end: { kind: 'relay', ended: event.ended } },
					]),
					'relayEnded ends session'
				);
				break;
		}
	}
}

for (const [clause, n] of Object.entries(reached)) {
	assert(n > 0, `session.test: never reached clause ${clause}`);
}
console.log(
	`session: ${TRACES.length} traces + ${RUNS} seeded runs ok`,
	reached
);
