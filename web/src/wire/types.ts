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

export const STREAM_WISHES = ['off', 'on'] as const;
export type StreamWish = (typeof STREAM_WISHES)[number];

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

export const SCROLL_MOVE_PHASES = ['began', 'changed'] as const;
export type ScrollMovePhase = (typeof SCROLL_MOVE_PHASES)[number];

export const SCROLL_STOPS = ['ended', 'cancelled'] as const;
export type ScrollStop = (typeof SCROLL_STOPS)[number];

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

export const TABLET_GESTURES = ['double_tap'] as const;
export type TabletGesture = (typeof TABLET_GESTURES)[number];

// ---------------------------------------------------------------------------
// Local control socket: Opening & Answer.

export interface SurfaceShow {
	readonly url: string;
	readonly target?: bigint;
	readonly origin?: string;
}

export type SurfaceAction =
	| { readonly is: 'show'; readonly show: SurfaceShow }
	| { readonly is: 'dismiss' };

export type OpenTarget =
	| { readonly kind: 'external'; readonly url: string }
	| { readonly kind: 'surface'; readonly action: SurfaceAction };

export type Opening =
	| { readonly kind: 'join' }
	| { readonly kind: 'stats' }
	| { readonly kind: 'screenshot' }
	| { readonly kind: 'open'; readonly target: OpenTarget };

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

export type AudioStatus =
	| { readonly kind: 'off' }
	| { readonly kind: 'active' }
	| { readonly kind: 'unavailable'; readonly detail: string };

export type Down =
	| { readonly kind: 'open'; readonly open: Open }
	| { readonly kind: 'laneAttached' }
	| { readonly kind: 'cursor'; readonly cursor: Cursor }
	| { readonly kind: 'selection'; readonly selection: Selection }
	| { readonly kind: 'openTarget'; readonly target: OpenTarget }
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

export type ContinuousScroll =
	| {
			readonly is: 'move';
			readonly dx: number;
			readonly dy: number;
			readonly phase?: ScrollMovePhase;
	  }
	| {
			readonly is: 'stop';
			readonly stop: ScrollStop;
	  };

export type Scroll =
	| {
			readonly kind: 'continuous';
			readonly continuous: ContinuousScroll;
	  }
	| {
			readonly kind: 'discrete';
			readonly dx120: number;
			readonly dy120: number;
	  };

export type PointerEvent =
	| {
			readonly is: 'move';
			readonly at: Point;
			readonly buttons: readonly ButtonChange[];
			readonly scroll?: Scroll;
	  }
	| {
			readonly is: 'buttons';
			readonly buttons: readonly ButtonChange[];
			readonly scroll?: Scroll;
	  }
	| {
			readonly is: 'scroll';
			readonly scroll: Scroll;
	  };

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

export type TextDelete =
	| { readonly is: 'before'; readonly count: number }
	| { readonly is: 'after'; readonly count: number }
	| { readonly is: 'both'; readonly before: number; readonly after: number };

export interface DisplayWish {
	readonly width: number;
	readonly height: number;
	readonly scale120: number;
}

export type Holds =
	| { readonly kind: 'nothing' }
	| { readonly kind: 'through'; readonly version: number };

export type WatchState =
	| { readonly is: 'off' }
	| { readonly is: 'watching'; readonly holds: Holds };

export interface Took {
	readonly version: number;
}

export interface TabletButtonChange {
	readonly button: TabletButton;
	readonly state: ButtonState;
}

export type TabletPose =
	| {
			readonly state: 'hover';
			readonly at: Point;
			readonly distance: number;
			readonly tiltX256: number;
			readonly tiltY256: number;
			readonly rotation256: number;
			readonly dtUs: number;
	  }
	| {
			readonly state: 'contact';
			readonly at: Point;
			readonly pressure: number;
			readonly tiltX256: number;
			readonly tiltY256: number;
			readonly rotation256: number;
			readonly dtUs: number;
	  };

export interface TabletProximityIn {
	readonly tool: TabletTool;
	readonly pose: TabletPose;
}

export type TabletUpdate =
	| {
			readonly is: 'poses';
			readonly poses: readonly TabletPose[];
			readonly buttons: readonly TabletButtonChange[];
	  }
	| {
			readonly is: 'buttons';
			readonly buttons: readonly TabletButtonChange[];
	  };

export type TabletFrame =
	| {
			readonly kind: 'proximityIn';
			readonly proximityIn: TabletProximityIn;
	  }
	| { readonly kind: 'update'; readonly update: TabletUpdate }
	| { readonly kind: 'proximityOut' }
	| { readonly kind: 'gesture'; readonly gesture: TabletGesture };

export type DeliverPayload =
	| { readonly kind: 'text'; readonly text: string }
	| { readonly kind: 'png'; readonly png: Uint8Array };

export interface Deliver {
	readonly payload: DeliverPayload;
	readonly submit: boolean;
	readonly target?: bigint;
}

export type Up =
	| { readonly kind: 'pointer'; readonly pointer: PointerEvent }
	| { readonly kind: 'keyboardEnter'; readonly keyboardEnter: KeyboardEnter }
	| { readonly kind: 'key'; readonly key: Key }
	| { readonly kind: 'leave' }
	| { readonly kind: 'textCommit'; readonly textCommit: TextCommit }
	| { readonly kind: 'textDelete'; readonly textDelete: TextDelete }
	| { readonly kind: 'selection'; readonly selection: Selection }
	| { readonly kind: 'display'; readonly display: DisplayWish }
	| { readonly kind: 'watch'; readonly watch: WatchState }
	| { readonly kind: 'took'; readonly took: Took }
	| { readonly kind: 'audio'; readonly audio: StreamWish }
	| { readonly kind: 'mic'; readonly mic: StreamWish }
	| { readonly kind: 'micPacket'; readonly micPacket: AudioPacket }
	| { readonly kind: 'tablet'; readonly tablet: TabletFrame }
	| { readonly kind: 'deliver'; readonly deliver: Deliver };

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
