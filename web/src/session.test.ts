// Exhaustive cross-language trace replay + property-based oracle for web/src/session/:
//   node web/src/session.test.ts
// Replays canonical Swift traces from apple/Fixtures/sessions.binpb (verified for zero
// unknown fields) plus Web-specific drainingHeld & OpenTarget traces and 10,000 seeded
// randomized sessions against an independent state-machine oracle.

import { readFileSync } from 'node:fs';
import { create, fromBinary, toBinary } from '@bufbuild/protobuf';
import {
	isReflectMessage,
	reflect,
	type ReflectMessage,
} from '@bufbuild/protobuf/reflect';
import * as fpb from './gen/fixtures_pb.js';
import * as pb from './gen/skiff_pb.js';
import {
	Session,
	codeOfEnd,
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
	decodeDown,
	decodeFrame,
	decodeLaneOpening,
	decodeUp,
	encodeLaneOpening,
	encodeUp,
	type AudioPacket,
	type AudioStatus,
	type Cursor,
	type Frame,
	type Open,
	type OpenTarget,
	type Selection,
	type StreamWish,
	type Up,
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

function hasUnknownsRecursive(rm: ReflectMessage): boolean {
	const unknown = rm.getUnknown();
	if (unknown !== undefined && unknown.length > 0) {
		return true;
	}
	for (const field of rm.fields) {
		if (!rm.isSet(field)) continue;
		switch (field.fieldKind) {
			case 'message':
				if (hasUnknownsRecursive(rm.get(field))) return true;
				break;
			case 'enum':
				if (!field.enum.open) {
					const val = rm.get(field);
					if (!Object.hasOwn(field.enum.value, val)) return true;
				}
				break;
			case 'list': {
				const list = rm.get(field);
				if (field.listKind === 'message') {
					for (const item of list) {
						if (isReflectMessage(item) && hasUnknownsRecursive(item)) {
							return true;
						}
					}
				} else if (field.listKind === 'enum' && !field.enum.open) {
					for (const item of list) {
						if (
							typeof item !== 'number' ||
							!Object.hasOwn(field.enum.value, item)
						) {
							return true;
						}
					}
				}
				break;
			}
			case 'scalar':
			case 'map':
				break;
		}
	}
	return false;
}

// ---------------------------------------------------------------------------
// Trace-replay engine + apple/Fixtures/sessions.binpb decoder.

export interface SessionTraceStep {
	readonly event: SessionEvent;
	readonly expectedActions: readonly SessionAction[];
}

export interface SessionTraceSpec {
	readonly name: string;
	readonly initialWatch: boolean;
	readonly initialAudio: StreamWish;
	readonly steps: readonly SessionTraceStep[];
}

export function replaySessionTrace(trace: SessionTraceSpec): void {
	const session = Session.begin({
		wantsVideo: trace.initialWatch,
		wantsAudio: trace.initialAudio,
	});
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

function decodeFixtureEnd(code: string): End {
	switch (code) {
		case 'closed':
			return { kind: 'closed' };
		case 'displaced':
			return { kind: 'displaced' };
		case 'mismatch':
			return { kind: 'mismatch' };
		case 'before_open':
			return { kind: 'beforeOpen' };
		case 'unexpected_open':
			return { kind: 'unexpectedOpen' };
		case 'unexpected_lane_attached':
			return { kind: 'unexpectedLaneAttached' };
		case 'delta_before_keyframe':
			return { kind: 'deltaBeforeKeyframe' };
	}
	if (code.startsWith('refused:')) {
		return { kind: 'refused', detail: code.slice('refused:'.length) };
	}
	if (code.startsWith('control_ended:')) {
		return {
			kind: 'controlEnded',
			detail: code.slice('control_ended:'.length),
		};
	}
	if (code.startsWith('lane_refused:')) {
		return {
			kind: 'laneRefused',
			detail: code.slice('lane_refused:'.length),
		};
	}
	if (code.startsWith('lane_unattached:')) {
		return {
			kind: 'laneUnattached',
			detail: code.slice('lane_unattached:'.length),
		};
	}
	if (code.startsWith('lane_ended:')) {
		return {
			kind: 'laneEndedBeforeAttached',
			detail: code.slice('lane_ended:'.length),
		};
	}
	if (code.startsWith('decoder:')) {
		return { kind: 'decoderFailed', detail: code.slice('decoder:'.length) };
	}
	throw new Error(`unrecognized End code in sessions.binpb: ${code}`);
}

function decodeEmbeddedAudioPacket(msg: pb.AudioPacket): AudioPacket {
	const down = decodeDown(
		toBinary(
			pb.DownSchema,
			create(pb.DownSchema, { is: { case: 'audio', value: msg } })
		)
	);
	if (down.kind !== 'audio') throw new Error('expected Down.audio');
	return down.audio;
}

function decodeEmbeddedAudioStatus(msg: pb.AudioStatus): AudioStatus {
	const down = decodeDown(
		toBinary(
			pb.DownSchema,
			create(pb.DownSchema, { is: { case: 'audioStatus', value: msg } })
		)
	);
	if (down.kind !== 'audioStatus') throw new Error('expected Down.audioStatus');
	return down.status;
}

function decodeEmbeddedCursor(msg: pb.Cursor): Cursor {
	const down = decodeDown(
		toBinary(
			pb.DownSchema,
			create(pb.DownSchema, { is: { case: 'cursor', value: msg } })
		)
	);
	if (down.kind !== 'cursor') throw new Error('expected Down.cursor');
	return down.cursor;
}

function decodeEmbeddedSelection(msg: pb.Selection): Selection {
	const down = decodeDown(
		toBinary(
			pb.DownSchema,
			create(pb.DownSchema, { is: { case: 'selection', value: msg } })
		)
	);
	if (down.kind !== 'selection') throw new Error('expected Down.selection');
	return down.selection;
}

function decodeEmbeddedOpenTarget(msg: pb.OpenTarget): OpenTarget {
	const down = decodeDown(
		toBinary(
			pb.DownSchema,
			create(pb.DownSchema, { is: { case: 'openTarget', value: msg } })
		)
	);
	if (down.kind !== 'openTarget') throw new Error('expected Down.openTarget');
	return down.target;
}

function decodeFixtureEvent(ev: fpb.SessionEvent): SessionEvent {
	switch (ev.is.case) {
		case 'down':
			return {
				kind: 'down',
				down: decodeDown(toBinary(pb.DownSchema, ev.is.value)),
			};
		case 'controlEnded':
			return { kind: 'controlEnded', detail: ev.is.value };
		case 'laneConnected':
			return { kind: 'laneConnected' };
		case 'laneRefused':
			return { kind: 'laneRefused', detail: ev.is.value };
		case 'laneUnattached':
			return { kind: 'laneUnattached', detail: ev.is.value };
		case 'frame':
			return {
				kind: 'frame',
				frame: decodeFrame(toBinary(pb.FrameSchema, ev.is.value)),
			};
		case 'laneEnded':
			return { kind: 'laneEnded', detail: ev.is.value };
		case 'decoded':
			return { kind: 'decoded', version: ev.is.value };
		case 'decoderLost':
			return { kind: 'decoderLost', version: ev.is.value };
		case 'decoderFailed':
			return { kind: 'decoderFailed', detail: ev.is.value };
		case 'say':
			return { kind: 'say', up: decodeUp(toBinary(pb.UpSchema, ev.is.value)) };
		case 'wantsVideo':
			return { kind: 'wantsVideo', on: ev.is.value };
		case 'wantsAudio':
			return { kind: 'wantsAudio', wish: ev.is.value ? 'on' : 'off' };
		case 'close':
			return { kind: 'close' };
		case undefined:
			throw new Error('sessions.binpb: SessionEvent missing oneof');
	}
}

function decodeFixtureAction(action: fpb.SessionAction): SessionAction {
	switch (action.is.case) {
		case 'connectLane':
			return { kind: 'connectLane' };
		case 'attachLane':
			return {
				kind: 'attachLane',
				opening: decodeLaneOpening(
					toBinary(pb.LaneOpeningSchema, action.is.value)
				),
			};
		case 'send':
			return {
				kind: 'send',
				up: decodeUp(toBinary(pb.UpSchema, action.is.value)),
			};
		case 'decode':
			return {
				kind: 'decode',
				frame: decodeFrame(toBinary(pb.FrameSchema, action.is.value)),
			};
		case 'play':
			return {
				kind: 'play',
				packet: decodeEmbeddedAudioPacket(action.is.value),
			};
		case 'audioStatus':
			return {
				kind: 'audioStatus',
				status: decodeEmbeddedAudioStatus(action.is.value),
			};
		case 'micStatus':
			return {
				kind: 'micStatus',
				status: decodeEmbeddedAudioStatus(action.is.value),
			};
		case 'cursor':
			return { kind: 'cursor', cursor: decodeEmbeddedCursor(action.is.value) };
		case 'selection':
			return {
				kind: 'selection',
				selection: decodeEmbeddedSelection(action.is.value),
			};
		case 'openTarget':
			return {
				kind: 'openTarget',
				target: decodeEmbeddedOpenTarget(action.is.value),
			};
		case 'end': {
			const end = decodeFixtureEnd(action.is.value);
			assert(
				codeOfEnd(end) === action.is.value,
				`End code round-trip mismatch: ${codeOfEnd(end)} !== ${action.is.value}`
			);
			return { kind: 'end', end };
		}
		case undefined:
			throw new Error('sessions.binpb: SessionAction missing oneof');
	}
}

function replaySwiftSessionsFixture(): number {
	const fixtureUrl = new URL(
		'../../apple/Fixtures/sessions.binpb',
		import.meta.url
	);
	const raw = new Uint8Array(readFileSync(fixtureUrl));
	const suite = fromBinary(fpb.SessionTracesSchema, raw, {
		readUnknownFields: true,
	});
	assert(
		!hasUnknownsRecursive(reflect(fpb.SessionTracesSchema, suite)),
		'sessions.binpb: unexpected unknown fields'
	);
	assert(
		suite.traces.length >= 20,
		`expected >= 20 Swift session traces in sessions.binpb, got ${suite.traces.length}`
	);

	const names = new Set<string>();
	for (const t of suite.traces) {
		assert(
			!names.has(t.name),
			`duplicate trace name in sessions.binpb: ${t.name}`
		);
		names.add(t.name);
		const spec: SessionTraceSpec = {
			name: `sessions.binpb:${t.name}`,
			initialWatch: t.initialWatch,
			initialAudio: t.initialAudio ? 'on' : 'off',
			steps: t.steps.map((s) => {
				if (s.event === undefined) {
					throw new Error(`${t.name}: SessionStep missing event`);
				}
				return {
					event: decodeFixtureEvent(s.event),
					expectedActions: s.actions.map(decodeFixtureAction),
				};
			}),
		};
		replaySessionTrace(spec);
	}
	return suite.traces.length;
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
// Additional Web-specific traces (drainingHeld + OpenTarget external/surface).

const WEB_TRACES: readonly SessionTraceSpec[] = [
	{
		name: 'lane_ended_while_decoding_drains_then_reopens_with_through',
		initialWatch: true,
		initialAudio: 'off',
		steps: [
			{
				event: { kind: 'down', down: { kind: 'open', open: GOOD_OPEN } },
				expectedActions: [
					{ kind: 'connectLane' },
					{
						kind: 'send',
						up: {
							kind: 'watch',
							watch: { is: 'watching', holds: { kind: 'nothing' } },
						},
					},
				],
			},
			{
				event: { kind: 'laneConnected' },
				expectedActions: [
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
		name: 'open_target_external_and_surface_actions_forwarded',
		initialWatch: false,
		initialAudio: 'off',
		steps: [
			{
				event: { kind: 'down', down: { kind: 'open', open: GOOD_OPEN } },
				expectedActions: [{ kind: 'connectLane' }],
			},
			{
				event: {
					kind: 'down',
					down: {
						kind: 'openTarget',
						target: { kind: 'external', url: 'https://example.com' },
					},
				},
				expectedActions: [
					{
						kind: 'openTarget',
						target: { kind: 'external', url: 'https://example.com' },
					},
				],
			},
			{
				event: {
					kind: 'down',
					down: {
						kind: 'openTarget',
						target: {
							kind: 'surface',
							action: {
								is: 'show',
								show: {
									url: 'https://example.com/surface',
									target: 42n,
									origin: 'Ghostty',
								},
							},
						},
					},
				},
				expectedActions: [
					{
						kind: 'openTarget',
						target: {
							kind: 'surface',
							action: {
								is: 'show',
								show: {
									url: 'https://example.com/surface',
									target: 42n,
									origin: 'Ghostty',
								},
							},
						},
					},
				],
			},
			{
				event: {
					kind: 'down',
					down: {
						kind: 'openTarget',
						target: { kind: 'surface', action: { is: 'dismiss' } },
					},
				},
				expectedActions: [
					{
						kind: 'openTarget',
						target: { kind: 'surface', action: { is: 'dismiss' } },
					},
				],
			},
		],
	},
];

for (const trace of WEB_TRACES) replaySessionTrace(trace);

// Verify terminal classification, code tags, & human descriptions for every End kind.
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
	{ kind: 'beforeOpen' },
	{ kind: 'unexpectedOpen' },
	{ kind: 'unexpectedLaneAttached' },
	{ kind: 'unexpectedMessage', detail: 'early' },
	{ kind: 'laneRefused', detail: 'refused' },
	{ kind: 'laneUnattached', detail: 'broken pipe' },
	{ kind: 'laneEndedBeforeAttached', detail: 'eof' },
	{ kind: 'deltaBeforeKeyframe' },
	{ kind: 'decoderFailed', detail: 'unsupported' },
];
for (const e of SAMPLE_ENDS) {
	assert(describeEnd(e).length > 0, `empty description for ${e.kind}`);
	assert(codeOfEnd(e).length > 0, `empty code for ${e.kind}`);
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
	opened: 0,
	ignoredPreOpenLane: 0,
	schemaMismatch: 0,
	unexpectedOpen: 0,
	beforeOpen: 0,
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
	let wantsAudio: StreamWish = draw(2) === 1 ? 'on' : 'off';
	const session = Session.begin({ wantsVideo, wantsAudio });

	// Independent oracle tracking expected protocol state.
	let phase: 'unkeyed' | 'keyed' | 'ended' = 'unkeyed';
	let expecting: Expecting = { kind: 'firstKey' };
	let lane: 'opening' | 'free' | 'held' | 'drainingHeld' = 'opening';
	let standing: 'unconfirmed' | 'attached' = 'unconfirmed';
	let heldVersion = 0;
	let nextVersion = 1;

	for (let step = 0; step < STEPS; step++) {
		const r = draw(100);
		let event: SessionEvent;
		if (phase === 'unkeyed') {
			if (r < 25) {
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
		} else if (r < 18 && lane === 'opening') {
			event = { kind: 'laneConnected' };
		} else if (
			r < 30 &&
			(lane === 'free' || lane === 'held') &&
			standing === 'unconfirmed'
		) {
			event = { kind: 'down', down: { kind: 'laneAttached' } };
		} else if (r < 46 && lane === 'free') {
			const coding: 'key' | 'delta' =
				expecting.kind === 'firstKey'
					? draw(12) === 0
						? 'delta'
						: 'key'
					: draw(3) === 0
						? 'key'
						: 'delta';
			event = { kind: 'frame', frame: mkFrame(nextVersion++, coding) };
		} else if (r < 60 && (lane === 'held' || lane === 'drainingHeld')) {
			event =
				draw(4) === 0
					? { kind: 'decoderLost', version: heldVersion }
					: { kind: 'decoded', version: heldVersion };
		} else if (r < 72) {
			event = { kind: 'laneEnded', detail: 'eof' };
		} else if (r < 80) {
			event = {
				kind: 'down',
				down: { kind: 'audio', audio: mkAudio(BigInt(step * 10_000)) },
			};
		} else if (r < 85) {
			const st: AudioStatus =
				draw(2) === 0 ? { kind: 'active' } : { kind: 'off' };
			event = {
				kind: 'down',
				down:
					draw(2) === 0
						? { kind: 'audioStatus', status: st }
						: { kind: 'micStatus', status: st },
			};
		} else if (r < 90) {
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
				if (phase === 'unkeyed') {
					reached.ignoredPreOpenLane++;
					assert(got.length === 0, 'unkeyed laneConnected ignored');
				} else if (lane === 'opening') {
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
							reached.opened++;
							expecting = { kind: 'firstKey' };
							lane = 'opening';
							const want: SessionAction[] = [{ kind: 'connectLane' }];
							if (wantsVideo) {
								want.push({
									kind: 'send',
									up: {
										kind: 'watch',
										watch: { is: 'watching', holds: { kind: 'nothing' } },
									},
								});
							}
							if (wantsAudio === 'on') {
								want.push({ kind: 'send', up: { kind: 'audio', audio: 'on' } });
							}
							assert(sameValue(got, want), `seed ${seed}: open mismatch`);
						}
					} else {
						phase = 'ended';
						reached.beforeOpen++;
						assert(
							sameValue(got, [{ kind: 'end', end: { kind: 'beforeOpen' } }]),
							'beforeOpen expected'
						);
					}
				} else if (event.down.kind === 'open') {
					phase = 'ended';
					reached.unexpectedOpen++;
					assert(
						sameValue(got, [{ kind: 'end', end: { kind: 'unexpectedOpen' } }]),
						'unexpectedOpen expected'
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
						assert(
							sameValue(got, [
								{ kind: 'end', end: { kind: 'unexpectedLaneAttached' } },
							]),
							'unexpectedLaneAttached expected'
						);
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
							up: {
								kind: 'watch',
								watch: { is: 'watching', holds: { kind: 'nothing' } },
							},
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
						const up: Up = {
							kind: 'watch',
							watch: wantsVideo
								? { is: 'watching', holds: holdsOf(expecting) }
								: { is: 'off' },
						};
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

const swiftTraceCount = replaySwiftSessionsFixture();

console.log(
	`session: ${swiftTraceCount} Swift sessions.binpb traces + ${WEB_TRACES.length} web traces + ${RUNS} seeded runs ok`,
	reached
);
