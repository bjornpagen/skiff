// Session state, events, actions, and typed terminal/retryable end causes.

import type {
	AudioPacket,
	AudioStatus,
	AudioWish,
	Cursor,
	Down,
	Frame,
	LaneOpening,
	Open,
	RefusalRule,
	RelayEnded,
	Selection,
	Up,
} from '../wire/index.ts';
import type { Expecting } from './expecting.ts';

export type Standing = 'unconfirmed' | 'attached';

export type UnkeyedLane = 'asking' | 'connected';

export type LaneState =
	| { readonly kind: 'opening' }
	| { readonly kind: 'free'; readonly standing: Standing }
	| {
			readonly kind: 'held';
			readonly standing: Standing;
			readonly version: number;
	  }
	| { readonly kind: 'drainingHeld'; readonly version: number };

export type End =
	| { readonly kind: 'closed' }
	| { readonly kind: 'displaced' }
	| { readonly kind: 'refused'; readonly detail: string }
	| { readonly kind: 'mismatch' }
	| { readonly kind: 'relay'; readonly ended: RelayEnded }
	| { readonly kind: 'controlEnded'; readonly detail: string }
	| {
			readonly kind: 'wire';
			readonly rule: RefusalRule;
			readonly detail: string;
	  }
	| { readonly kind: 'secondOpen' }
	| { readonly kind: 'unexpectedMessage'; readonly detail: string }
	| { readonly kind: 'laneRefused'; readonly detail: string }
	| { readonly kind: 'laneEndedBeforeAttached'; readonly detail: string }
	| { readonly kind: 'deltaBeforeKeyframe' }
	| { readonly kind: 'decoderFailed'; readonly detail: string };

export type SessionState =
	| { readonly kind: 'unkeyed'; readonly lane: UnkeyedLane }
	| {
			readonly kind: 'keyed';
			readonly capability: Uint8Array;
			readonly codec: string;
			readonly expecting: Expecting;
			readonly lane: LaneState;
	  }
	| { readonly kind: 'ended'; readonly end: End };

export interface SessionContext {
	readonly state: SessionState;
	readonly wantsVideo: boolean;
	readonly wantsAudio: AudioWish;
	readonly expectedSchema: Uint8Array;
}

export type SessionEvent =
	| { readonly kind: 'down'; readonly down: Down }
	| { readonly kind: 'relayEnded'; readonly ended: RelayEnded }
	| { readonly kind: 'controlEnded'; readonly detail: string }
	| {
			readonly kind: 'wireError';
			readonly rule: RefusalRule;
			readonly detail: string;
	  }
	| { readonly kind: 'laneConnected' }
	| { readonly kind: 'laneRefused'; readonly detail: string }
	| { readonly kind: 'laneUnattached'; readonly detail: string }
	| { readonly kind: 'frame'; readonly frame: Frame }
	| { readonly kind: 'laneEnded'; readonly detail: string }
	| { readonly kind: 'decoded'; readonly version: number }
	| { readonly kind: 'decoderLost'; readonly version: number }
	| { readonly kind: 'decoderFailed'; readonly detail: string }
	| { readonly kind: 'say'; readonly up: Up }
	| { readonly kind: 'wantsVideo'; readonly on: boolean }
	| { readonly kind: 'wantsAudio'; readonly wish: AudioWish }
	| { readonly kind: 'close' };

export type SessionAction =
	| { readonly kind: 'connectLane' }
	| { readonly kind: 'attachLane'; readonly opening: LaneOpening }
	| { readonly kind: 'open'; readonly open: Open }
	| { readonly kind: 'send'; readonly up: Up }
	| { readonly kind: 'decode'; readonly frame: Frame }
	| { readonly kind: 'play'; readonly packet: AudioPacket }
	| { readonly kind: 'audioStatus'; readonly status: AudioStatus }
	| { readonly kind: 'micStatus'; readonly status: AudioStatus }
	| { readonly kind: 'cursor'; readonly cursor: Cursor }
	| { readonly kind: 'selection'; readonly selection: Selection }
	| { readonly kind: 'link'; readonly url: string }
	| { readonly kind: 'end'; readonly end: End };

/** Displaced and schema-mismatch ends are terminal and must never auto-retry. */
export function isTerminalEnd(end: End): boolean {
	switch (end.kind) {
		case 'displaced':
		case 'mismatch':
			return true;
		case 'closed':
		case 'refused':
		case 'relay':
		case 'controlEnded':
		case 'wire':
		case 'secondOpen':
		case 'unexpectedMessage':
		case 'laneRefused':
		case 'laneEndedBeforeAttached':
		case 'deltaBeforeKeyframe':
		case 'decoderFailed':
			return false;
	}
}

export function describeRelayEnd(ended: RelayEnded): string {
	switch (ended.kind) {
		case 'noDoor':
			return 'ssh has no open control connection';
		case 'ssh':
			return `ssh ended: ${ended.detail}`;
		case 'controlEnded':
			return `control stream ended: ${ended.detail}`;
		case 'laneRefused':
			return `lane refused: ${ended.detail}`;
		case 'malformed':
			return `relay refused message: ${ended.detail}`;
	}
}

export function describeEnd(end: End): string {
	switch (end.kind) {
		case 'closed':
			return 'viewer closed the session';
		case 'displaced':
			return 'Another viewer took this desktop';
		case 'refused':
			return `daemon refused input: ${end.detail}`;
		case 'mismatch':
			return 'Protocol schema mismatch — reload or update the viewer';
		case 'relay':
			return describeRelayEnd(end.ended);
		case 'controlEnded':
			return end.detail;
		case 'wire':
			return `wire violation (${end.rule}): ${end.detail}`;
		case 'secondOpen':
			return 'daemon sent a second Open message';
		case 'unexpectedMessage':
			return end.detail;
		case 'laneRefused':
			return `lane refused: ${end.detail}`;
		case 'laneEndedBeforeAttached':
			return `lane ended before attachment: ${end.detail}`;
		case 'deltaBeforeKeyframe':
			return 'video delta arrived before its keyframe';
		case 'decoderFailed':
			return `video decoder failed: ${end.detail}`;
	}
}

export function bytesEqual(a: Uint8Array, b: Uint8Array): boolean {
	if (a.byteLength !== b.byteLength) return false;
	for (let i = 0; i < a.byteLength; i++) {
		if (a[i] !== b[i]) return false;
	}
	return true;
}
