// Representation-first TypeScript domain types for proto/skiff.proto.
// Every type here is independent of generated protobuf types and enforces
// discriminated-union variants with closed vocabularies.

import type { KeyUsage } from './keys.ts';

// ---------------------------------------------------------------------------
// Closed vocabularies.

export const TOLD_VALUES = ['viewer', 'nobody'] as const;
export type Told = (typeof TOLD_VALUES)[number];

export const AUDIO_CHANNELS = ['mono', 'stereo'] as const;
export type AudioChannels = (typeof AUDIO_CHANNELS)[number];

export const AUDIO_SAMPLES = [120, 240, 480, 960, 1920, 2880] as const;
export type AudioSamples = (typeof AUDIO_SAMPLES)[number];

export const BUTTONS = [
	'primary',
	'secondary',
	'tertiary',
	'back',
	'forward',
] as const;
export type Button = (typeof BUTTONS)[number];

export const BUTTON_STATES = ['released', 'pressed'] as const;
export type ButtonState = (typeof BUTTON_STATES)[number];

export const SCROLL_PHASES = [
	'began',
	'changed',
	'ended',
	'cancelled',
] as const;
export type ScrollPhase = (typeof SCROLL_PHASES)[number];

export const LOCKS = ['caps', 'num'] as const;
export type Lock = (typeof LOCKS)[number];

export const KEY_STATES = ['released', 'pressed', 'repeated'] as const;
export type KeyState = (typeof KEY_STATES)[number];

export const CODINGS = ['key', 'delta'] as const;
export type Coding = (typeof CODINGS)[number];

export const TABLET_TOOLS = ['pen', 'eraser'] as const;
export type TabletTool = (typeof TABLET_TOOLS)[number];

export const TABLET_BUTTONS = ['stylus', 'stylus2', 'stylus3'] as const;
export type TabletButton = (typeof TABLET_BUTTONS)[number];

export const TABLET_TIPS = ['up', 'down'] as const;
export type TabletTip = (typeof TABLET_TIPS)[number];

// ---------------------------------------------------------------------------
// Local control socket: Opening & Answer.

export type Opening =
	| { readonly kind: 'join' }
	| { readonly kind: 'stats' }
	| { readonly kind: 'screenshot' }
	| { readonly kind: 'open'; readonly url: string };

export type Answer =
	| { readonly kind: 'statsJson'; readonly statsJson: string }
	| { readonly kind: 'png'; readonly png: Uint8Array }
	| { readonly kind: 'told'; readonly told: Told }
	| { readonly kind: 'failed'; readonly detail: string };

// ---------------------------------------------------------------------------
// Control stream: Down (daemon -> viewer) and shared inner types.

export interface Open {
	readonly capability: Uint8Array;
	readonly codec: string;
	readonly schema: Uint8Array;
}

export interface CursorImage {
	readonly width: number;
	readonly height: number;
	readonly hotX: number;
	readonly hotY: number;
	readonly bgra: Uint8Array;
}

export type Cursor =
	| { readonly kind: 'hidden' }
	| { readonly kind: 'image'; readonly image: CursorImage };

export type Representation =
	| { readonly kind: 'text'; readonly mime: string; readonly text: string }
	| {
			readonly kind: 'bytes';
			readonly mime: string;
			readonly data: Uint8Array;
	  };

export interface Selection {
	readonly representations: readonly Representation[];
}

export type Ended =
	| { readonly kind: 'displaced' }
	| { readonly kind: 'refused'; readonly detail: string };

export interface AudioPacket {
	readonly ptsUs: bigint;
	readonly samples: AudioSamples;
	readonly channels: AudioChannels;
	readonly opus: Uint8Array;
}

export const AUDIO_WISHES = ['off', 'on'] as const;
export type AudioWish = (typeof AUDIO_WISHES)[number];

export const MIC_WISHES = ['off', 'on'] as const;
export type MicWish = (typeof MIC_WISHES)[number];

export type AudioStatus =
	| { readonly kind: 'off' }
	| { readonly kind: 'active' }
	| { readonly kind: 'unavailable'; readonly detail: string };

export type Down =
	| { readonly kind: 'open'; readonly open: Open }
	| { readonly kind: 'laneAttached' }
	| { readonly kind: 'cursor'; readonly cursor: Cursor }
	| { readonly kind: 'selection'; readonly selection: Selection }
	| { readonly kind: 'link'; readonly url: string }
	| { readonly kind: 'ended'; readonly ended: Ended }
	| { readonly kind: 'audio'; readonly audio: AudioPacket }
	| { readonly kind: 'audioStatus'; readonly status: AudioStatus }
	| { readonly kind: 'micStatus'; readonly status: AudioStatus };

// ---------------------------------------------------------------------------
// Control stream: Up (viewer -> daemon).

export interface Point {
	readonly x: number;
	readonly y: number;
}

export interface ButtonChange {
	readonly button: Button;
	readonly state: ButtonState;
}

export type Scroll =
	| {
			readonly kind: 'continuous';
			readonly dx: number;
			readonly dy: number;
			readonly phase?: ScrollPhase;
	  }
	| {
			readonly kind: 'discrete';
			readonly dx120: number;
			readonly dy120: number;
	  };

export interface PointerFrame {
	readonly at?: Point;
	readonly buttons: readonly ButtonChange[];
	readonly scroll?: Scroll;
}

export interface KeyboardEnter {
	readonly pressed: readonly KeyUsage[];
	readonly locked: readonly Lock[];
}

export interface Key {
	readonly usage: KeyUsage;
	readonly state: KeyState;
}

export interface TextCommit {
	readonly text: string;
}

export interface TextDelete {
	readonly before: number;
	readonly after: number;
}

export interface DisplayWish {
	readonly width: number;
	readonly height: number;
	readonly scale120: number;
}

export type Holds =
	| { readonly kind: 'nothing' }
	| { readonly kind: 'through'; readonly version: number };

export interface Watch {
	readonly holds: Holds;
}

export interface Took {
	readonly version: number;
}

export interface TabletButtonChange {
	readonly button: TabletButton;
	readonly state: ButtonState;
}

export interface TabletSample {
	readonly at: Point;
	readonly pressure: number;
	readonly distance: number;
	readonly tiltX256: number;
	readonly tiltY256: number;
	readonly rotation256: number;
	readonly dtUs: number;
}

export interface TabletProximityIn {
	readonly tool: TabletTool;
	readonly pose: TabletSample;
}

export interface TabletMotion {
	readonly samples: readonly TabletSample[];
	readonly tip?: TabletTip;
	readonly buttons: readonly TabletButtonChange[];
}

export type TabletFrame =
	| {
			readonly kind: 'proximityIn';
			readonly proximityIn: TabletProximityIn;
	  }
	| { readonly kind: 'motion'; readonly motion: TabletMotion }
	| { readonly kind: 'proximityOut' };

export type Up =
	| { readonly kind: 'pointer'; readonly pointer: PointerFrame }
	| { readonly kind: 'keyboardEnter'; readonly keyboardEnter: KeyboardEnter }
	| { readonly kind: 'key'; readonly key: Key }
	| { readonly kind: 'leave' }
	| { readonly kind: 'textCommit'; readonly textCommit: TextCommit }
	| { readonly kind: 'textDelete'; readonly textDelete: TextDelete }
	| { readonly kind: 'selection'; readonly selection: Selection }
	| { readonly kind: 'display'; readonly display: DisplayWish }
	| { readonly kind: 'watch'; readonly watch: Watch }
	| { readonly kind: 'unwatch' }
	| { readonly kind: 'took'; readonly took: Took }
	| { readonly kind: 'audio'; readonly audio: AudioWish }
	| { readonly kind: 'mic'; readonly mic: MicWish }
	| { readonly kind: 'micPacket'; readonly micPacket: AudioPacket }
	| { readonly kind: 'tablet'; readonly tablet: TabletFrame };

// ---------------------------------------------------------------------------
// Lane & Page WebSocket messages.

export interface LaneOpening {
	readonly capability: Uint8Array;
	readonly holds: Holds;
}

export interface Frame {
	readonly version: number;
	readonly coding: Coding;
	readonly pipeUs: number;
	readonly av1: Uint8Array;
}

export type FromPage =
	| { readonly kind: 'up'; readonly up: Up }
	| { readonly kind: 'openLane'; readonly openLane: LaneOpening };

export type RelayEnded =
	| { readonly kind: 'noDoor' }
	| { readonly kind: 'ssh'; readonly detail: string }
	| { readonly kind: 'controlEnded'; readonly detail: string }
	| { readonly kind: 'laneRefused'; readonly detail: string }
	| { readonly kind: 'malformed'; readonly detail: string };

export type ToPage =
	| { readonly kind: 'down'; readonly down: Down }
	| { readonly kind: 'frame'; readonly frame: Frame }
	| { readonly kind: 'laneEnded' }
	| { readonly kind: 'ended'; readonly ended: RelayEnded };
