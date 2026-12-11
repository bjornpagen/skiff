// Closed-enum decoders and encoders between generated protobuf enums and domain vocabularies.

import * as pb from '../gen/skiff_pb.js';
import { ProtocolError } from './errors.ts';
import { keyFromHid, type KeyUsage } from './keys.ts';
import type {
	AudioChannels,
	Button,
	ButtonState,
	Coding,
	KeyState,
	Lock,
	ScrollMovePhase,
	ScrollStop,
	StreamWish,
	TabletButton,
	TabletGesture,
	TabletTool,
	Told,
} from './types.ts';

const KEY_USAGE_TO_PB: Readonly<Record<KeyUsage, pb.KeyUsage>> = {
	KeyA: pb.KeyUsage.KEY_A,
	KeyB: pb.KeyUsage.KEY_B,
	KeyC: pb.KeyUsage.KEY_C,
	KeyD: pb.KeyUsage.KEY_D,
	KeyE: pb.KeyUsage.KEY_E,
	KeyF: pb.KeyUsage.KEY_F,
	KeyG: pb.KeyUsage.KEY_G,
	KeyH: pb.KeyUsage.KEY_H,
	KeyI: pb.KeyUsage.KEY_I,
	KeyJ: pb.KeyUsage.KEY_J,
	KeyK: pb.KeyUsage.KEY_K,
	KeyL: pb.KeyUsage.KEY_L,
	KeyM: pb.KeyUsage.KEY_M,
	KeyN: pb.KeyUsage.KEY_N,
	KeyO: pb.KeyUsage.KEY_O,
	KeyP: pb.KeyUsage.KEY_P,
	KeyQ: pb.KeyUsage.KEY_Q,
	KeyR: pb.KeyUsage.KEY_R,
	KeyS: pb.KeyUsage.KEY_S,
	KeyT: pb.KeyUsage.KEY_T,
	KeyU: pb.KeyUsage.KEY_U,
	KeyV: pb.KeyUsage.KEY_V,
	KeyW: pb.KeyUsage.KEY_W,
	KeyX: pb.KeyUsage.KEY_X,
	KeyY: pb.KeyUsage.KEY_Y,
	KeyZ: pb.KeyUsage.KEY_Z,
	Digit1: pb.KeyUsage.DIGIT1,
	Digit2: pb.KeyUsage.DIGIT2,
	Digit3: pb.KeyUsage.DIGIT3,
	Digit4: pb.KeyUsage.DIGIT4,
	Digit5: pb.KeyUsage.DIGIT5,
	Digit6: pb.KeyUsage.DIGIT6,
	Digit7: pb.KeyUsage.DIGIT7,
	Digit8: pb.KeyUsage.DIGIT8,
	Digit9: pb.KeyUsage.DIGIT9,
	Digit0: pb.KeyUsage.DIGIT0,
	Enter: pb.KeyUsage.ENTER,
	Escape: pb.KeyUsage.ESCAPE,
	Backspace: pb.KeyUsage.BACKSPACE,
	Tab: pb.KeyUsage.TAB,
	Space: pb.KeyUsage.SPACE,
	Minus: pb.KeyUsage.MINUS,
	Equal: pb.KeyUsage.EQUAL,
	BracketLeft: pb.KeyUsage.BRACKET_LEFT,
	BracketRight: pb.KeyUsage.BRACKET_RIGHT,
	Backslash: pb.KeyUsage.BACKSLASH,
	Semicolon: pb.KeyUsage.SEMICOLON,
	Quote: pb.KeyUsage.QUOTE,
	Backquote: pb.KeyUsage.BACKQUOTE,
	Comma: pb.KeyUsage.COMMA,
	Period: pb.KeyUsage.PERIOD,
	Slash: pb.KeyUsage.SLASH,
	CapsLock: pb.KeyUsage.CAPS_LOCK,
	F1: pb.KeyUsage.F1,
	F2: pb.KeyUsage.F2,
	F3: pb.KeyUsage.F3,
	F4: pb.KeyUsage.F4,
	F5: pb.KeyUsage.F5,
	F6: pb.KeyUsage.F6,
	F7: pb.KeyUsage.F7,
	F8: pb.KeyUsage.F8,
	F9: pb.KeyUsage.F9,
	F10: pb.KeyUsage.F10,
	F11: pb.KeyUsage.F11,
	F12: pb.KeyUsage.F12,
	PrintScreen: pb.KeyUsage.PRINT_SCREEN,
	ScrollLock: pb.KeyUsage.SCROLL_LOCK,
	Pause: pb.KeyUsage.PAUSE,
	Insert: pb.KeyUsage.INSERT,
	Home: pb.KeyUsage.HOME,
	PageUp: pb.KeyUsage.PAGE_UP,
	Delete: pb.KeyUsage.DELETE,
	End: pb.KeyUsage.END,
	PageDown: pb.KeyUsage.PAGE_DOWN,
	ArrowRight: pb.KeyUsage.ARROW_RIGHT,
	ArrowLeft: pb.KeyUsage.ARROW_LEFT,
	ArrowDown: pb.KeyUsage.ARROW_DOWN,
	ArrowUp: pb.KeyUsage.ARROW_UP,
	NumLock: pb.KeyUsage.NUM_LOCK,
	NumpadDivide: pb.KeyUsage.NUMPAD_DIVIDE,
	NumpadMultiply: pb.KeyUsage.NUMPAD_MULTIPLY,
	NumpadSubtract: pb.KeyUsage.NUMPAD_SUBTRACT,
	NumpadAdd: pb.KeyUsage.NUMPAD_ADD,
	NumpadEnter: pb.KeyUsage.NUMPAD_ENTER,
	Numpad1: pb.KeyUsage.NUMPAD1,
	Numpad2: pb.KeyUsage.NUMPAD2,
	Numpad3: pb.KeyUsage.NUMPAD3,
	Numpad4: pb.KeyUsage.NUMPAD4,
	Numpad5: pb.KeyUsage.NUMPAD5,
	Numpad6: pb.KeyUsage.NUMPAD6,
	Numpad7: pb.KeyUsage.NUMPAD7,
	Numpad8: pb.KeyUsage.NUMPAD8,
	Numpad9: pb.KeyUsage.NUMPAD9,
	Numpad0: pb.KeyUsage.NUMPAD0,
	NumpadDecimal: pb.KeyUsage.NUMPAD_DECIMAL,
	IntlBackslash: pb.KeyUsage.INTL_BACKSLASH,
	ContextMenu: pb.KeyUsage.CONTEXT_MENU,
	Power: pb.KeyUsage.POWER,
	NumpadEqual: pb.KeyUsage.NUMPAD_EQUAL,
	F13: pb.KeyUsage.F13,
	F14: pb.KeyUsage.F14,
	F15: pb.KeyUsage.F15,
	F16: pb.KeyUsage.F16,
	F17: pb.KeyUsage.F17,
	F18: pb.KeyUsage.F18,
	F19: pb.KeyUsage.F19,
	F20: pb.KeyUsage.F20,
	F21: pb.KeyUsage.F21,
	F22: pb.KeyUsage.F22,
	F23: pb.KeyUsage.F23,
	F24: pb.KeyUsage.F24,
	Open: pb.KeyUsage.OPEN,
	Help: pb.KeyUsage.HELP,
	Select: pb.KeyUsage.SELECT,
	Again: pb.KeyUsage.AGAIN,
	Undo: pb.KeyUsage.UNDO,
	Cut: pb.KeyUsage.CUT,
	Copy: pb.KeyUsage.COPY,
	Paste: pb.KeyUsage.PASTE,
	Find: pb.KeyUsage.FIND,
	AudioVolumeMute: pb.KeyUsage.AUDIO_VOLUME_MUTE,
	AudioVolumeUp: pb.KeyUsage.AUDIO_VOLUME_UP,
	AudioVolumeDown: pb.KeyUsage.AUDIO_VOLUME_DOWN,
	NumpadComma: pb.KeyUsage.NUMPAD_COMMA,
	IntlRo: pb.KeyUsage.INTL_RO,
	KanaMode: pb.KeyUsage.KANA_MODE,
	IntlYen: pb.KeyUsage.INTL_YEN,
	Convert: pb.KeyUsage.CONVERT,
	NonConvert: pb.KeyUsage.NON_CONVERT,
	Lang1: pb.KeyUsage.LANG1,
	Lang2: pb.KeyUsage.LANG2,
	Lang3: pb.KeyUsage.LANG3,
	Lang4: pb.KeyUsage.LANG4,
	Lang5: pb.KeyUsage.LANG5,
	NumpadParenLeft: pb.KeyUsage.NUMPAD_PAREN_LEFT,
	NumpadParenRight: pb.KeyUsage.NUMPAD_PAREN_RIGHT,
	ControlLeft: pb.KeyUsage.CONTROL_LEFT,
	ShiftLeft: pb.KeyUsage.SHIFT_LEFT,
	AltLeft: pb.KeyUsage.ALT_LEFT,
	MetaLeft: pb.KeyUsage.META_LEFT,
	ControlRight: pb.KeyUsage.CONTROL_RIGHT,
	ShiftRight: pb.KeyUsage.SHIFT_RIGHT,
	AltRight: pb.KeyUsage.ALT_RIGHT,
	MetaRight: pb.KeyUsage.META_RIGHT,
};

export function decodeKeyUsage(raw: pb.KeyUsage): KeyUsage {
	const usage = keyFromHid(raw);
	if (usage === undefined) {
		throw new ProtocolError('UNKNOWN_FIELD', `unknown KeyUsage ${String(raw)}`);
	}
	return usage;
}

export function encodeKeyUsage(usage: KeyUsage): pb.KeyUsage {
	return KEY_USAGE_TO_PB[usage];
}

const TOLD_FROM_PB: Readonly<Record<pb.Told, Told>> = {
	[pb.Told.VIEWER]: 'viewer',
	[pb.Told.NOBODY]: 'nobody',
};

export function decodeTold(raw: pb.Told): Told {
	if (!Object.hasOwn(TOLD_FROM_PB, raw)) {
		throw new ProtocolError('UNKNOWN_FIELD', `unknown Told ${String(raw)}`);
	}
	return TOLD_FROM_PB[raw];
}

export function encodeTold(v: Told): pb.Told {
	switch (v) {
		case 'viewer':
			return pb.Told.VIEWER;
		case 'nobody':
			return pb.Told.NOBODY;
	}
}

const AUDIO_CHANNELS_FROM_PB: Readonly<
	Record<pb.AudioChannels, AudioChannels>
> = {
	[pb.AudioChannels.MONO]: 'mono',
	[pb.AudioChannels.STEREO]: 'stereo',
};

export function decodeAudioChannels(raw: pb.AudioChannels): AudioChannels {
	if (!Object.hasOwn(AUDIO_CHANNELS_FROM_PB, raw)) {
		throw new ProtocolError(
			'UNKNOWN_FIELD',
			`unknown AudioChannels ${String(raw)}`
		);
	}
	return AUDIO_CHANNELS_FROM_PB[raw];
}

export function encodeAudioChannels(v: AudioChannels): pb.AudioChannels {
	switch (v) {
		case 'mono':
			return pb.AudioChannels.MONO;
		case 'stereo':
			return pb.AudioChannels.STEREO;
	}
}

const STREAM_WISH_FROM_PB: Readonly<Record<pb.StreamWish, StreamWish>> = {
	[pb.StreamWish.OFF]: 'off',
	[pb.StreamWish.ON]: 'on',
};

export function decodeStreamWish(raw: pb.StreamWish): StreamWish {
	if (!Object.hasOwn(STREAM_WISH_FROM_PB, raw)) {
		throw new ProtocolError(
			'UNKNOWN_FIELD',
			`unknown StreamWish ${String(raw)}`
		);
	}
	return STREAM_WISH_FROM_PB[raw];
}

export function encodeStreamWish(v: StreamWish): pb.StreamWish {
	switch (v) {
		case 'off':
			return pb.StreamWish.OFF;
		case 'on':
			return pb.StreamWish.ON;
	}
}

const BUTTON_FROM_PB: Readonly<Record<pb.Button, Button>> = {
	[pb.Button.PRIMARY]: 'primary',
	[pb.Button.SECONDARY]: 'secondary',
	[pb.Button.TERTIARY]: 'tertiary',
	[pb.Button.BACK]: 'back',
	[pb.Button.FORWARD]: 'forward',
};

export function decodeButton(raw: pb.Button): Button {
	if (!Object.hasOwn(BUTTON_FROM_PB, raw)) {
		throw new ProtocolError('UNKNOWN_FIELD', `unknown Button ${String(raw)}`);
	}
	return BUTTON_FROM_PB[raw];
}

export function encodeButton(v: Button): pb.Button {
	switch (v) {
		case 'primary':
			return pb.Button.PRIMARY;
		case 'secondary':
			return pb.Button.SECONDARY;
		case 'tertiary':
			return pb.Button.TERTIARY;
		case 'back':
			return pb.Button.BACK;
		case 'forward':
			return pb.Button.FORWARD;
	}
}

const BUTTON_STATE_FROM_PB: Readonly<Record<pb.ButtonState, ButtonState>> = {
	[pb.ButtonState.RELEASED]: 'released',
	[pb.ButtonState.PRESSED]: 'pressed',
};

export function decodeButtonState(raw: pb.ButtonState): ButtonState {
	if (!Object.hasOwn(BUTTON_STATE_FROM_PB, raw)) {
		throw new ProtocolError(
			'UNKNOWN_FIELD',
			`unknown ButtonState ${String(raw)}`
		);
	}
	return BUTTON_STATE_FROM_PB[raw];
}

export function encodeButtonState(v: ButtonState): pb.ButtonState {
	switch (v) {
		case 'released':
			return pb.ButtonState.RELEASED;
		case 'pressed':
			return pb.ButtonState.PRESSED;
	}
}

const SCROLL_MOVE_PHASE_FROM_PB: Readonly<
	Record<pb.ScrollMovePhase, ScrollMovePhase>
> = {
	[pb.ScrollMovePhase.BEGAN]: 'began',
	[pb.ScrollMovePhase.CHANGED]: 'changed',
};

export function decodeScrollMovePhase(
	raw: pb.ScrollMovePhase
): ScrollMovePhase {
	if (!Object.hasOwn(SCROLL_MOVE_PHASE_FROM_PB, raw)) {
		throw new ProtocolError(
			'UNKNOWN_FIELD',
			`unknown ScrollMovePhase ${String(raw)}`
		);
	}
	return SCROLL_MOVE_PHASE_FROM_PB[raw];
}

export function encodeScrollMovePhase(v: ScrollMovePhase): pb.ScrollMovePhase {
	switch (v) {
		case 'began':
			return pb.ScrollMovePhase.BEGAN;
		case 'changed':
			return pb.ScrollMovePhase.CHANGED;
	}
}

const SCROLL_STOP_FROM_PB: Readonly<Record<pb.ScrollStop, ScrollStop>> = {
	[pb.ScrollStop.ENDED]: 'ended',
	[pb.ScrollStop.CANCELLED]: 'cancelled',
};

export function decodeScrollStop(raw: pb.ScrollStop): ScrollStop {
	if (!Object.hasOwn(SCROLL_STOP_FROM_PB, raw)) {
		throw new ProtocolError(
			'UNKNOWN_FIELD',
			`unknown ScrollStop ${String(raw)}`
		);
	}
	return SCROLL_STOP_FROM_PB[raw];
}

export function encodeScrollStop(v: ScrollStop): pb.ScrollStop {
	switch (v) {
		case 'ended':
			return pb.ScrollStop.ENDED;
		case 'cancelled':
			return pb.ScrollStop.CANCELLED;
	}
}

const LOCK_FROM_PB: Readonly<Record<pb.Lock, Lock>> = {
	[pb.Lock.CAPS]: 'caps',
	[pb.Lock.NUM]: 'num',
};

export function decodeLock(raw: pb.Lock): Lock {
	if (!Object.hasOwn(LOCK_FROM_PB, raw)) {
		throw new ProtocolError('UNKNOWN_FIELD', `unknown Lock ${String(raw)}`);
	}
	return LOCK_FROM_PB[raw];
}

export function encodeLock(v: Lock): pb.Lock {
	switch (v) {
		case 'caps':
			return pb.Lock.CAPS;
		case 'num':
			return pb.Lock.NUM;
	}
}

const KEY_STATE_FROM_PB: Readonly<Record<pb.KeyState, KeyState>> = {
	[pb.KeyState.RELEASED]: 'released',
	[pb.KeyState.PRESSED]: 'pressed',
	[pb.KeyState.REPEATED]: 'repeated',
};

export function decodeKeyState(raw: pb.KeyState): KeyState {
	if (!Object.hasOwn(KEY_STATE_FROM_PB, raw)) {
		throw new ProtocolError('UNKNOWN_FIELD', `unknown KeyState ${String(raw)}`);
	}
	return KEY_STATE_FROM_PB[raw];
}

export function encodeKeyState(v: KeyState): pb.KeyState {
	switch (v) {
		case 'released':
			return pb.KeyState.RELEASED;
		case 'pressed':
			return pb.KeyState.PRESSED;
		case 'repeated':
			return pb.KeyState.REPEATED;
	}
}

const CODING_FROM_PB: Readonly<Record<pb.Coding, Coding>> = {
	[pb.Coding.KEY]: 'key',
	[pb.Coding.DELTA]: 'delta',
};

export function decodeCoding(raw: pb.Coding): Coding {
	if (!Object.hasOwn(CODING_FROM_PB, raw)) {
		throw new ProtocolError('UNKNOWN_FIELD', `unknown Coding ${String(raw)}`);
	}
	return CODING_FROM_PB[raw];
}

export function encodeCoding(v: Coding): pb.Coding {
	switch (v) {
		case 'key':
			return pb.Coding.KEY;
		case 'delta':
			return pb.Coding.DELTA;
	}
}

const TABLET_TOOL_FROM_PB: Readonly<Record<pb.TabletTool, TabletTool>> = {
	[pb.TabletTool.PEN]: 'pen',
	[pb.TabletTool.ERASER]: 'eraser',
};

export function decodeTabletTool(raw: pb.TabletTool): TabletTool {
	if (!Object.hasOwn(TABLET_TOOL_FROM_PB, raw)) {
		throw new ProtocolError(
			'UNKNOWN_FIELD',
			`unknown TabletTool ${String(raw)}`
		);
	}
	return TABLET_TOOL_FROM_PB[raw];
}

export function encodeTabletTool(v: TabletTool): pb.TabletTool {
	switch (v) {
		case 'pen':
			return pb.TabletTool.PEN;
		case 'eraser':
			return pb.TabletTool.ERASER;
	}
}

const TABLET_BUTTON_FROM_PB: Readonly<Record<pb.TabletButton, TabletButton>> = {
	[pb.TabletButton.STYLUS]: 'stylus',
	[pb.TabletButton.STYLUS2]: 'stylus2',
	[pb.TabletButton.STYLUS3]: 'stylus3',
};

export function decodeTabletButton(raw: pb.TabletButton): TabletButton {
	if (!Object.hasOwn(TABLET_BUTTON_FROM_PB, raw)) {
		throw new ProtocolError(
			'UNKNOWN_FIELD',
			`unknown TabletButton ${String(raw)}`
		);
	}
	return TABLET_BUTTON_FROM_PB[raw];
}

export function encodeTabletButton(v: TabletButton): pb.TabletButton {
	switch (v) {
		case 'stylus':
			return pb.TabletButton.STYLUS;
		case 'stylus2':
			return pb.TabletButton.STYLUS2;
		case 'stylus3':
			return pb.TabletButton.STYLUS3;
	}
}

const TABLET_GESTURE_FROM_PB: Readonly<
	Record<pb.TabletGesture, TabletGesture>
> = {
	[pb.TabletGesture.DOUBLE_TAP]: 'double_tap',
};

export function decodeTabletGesture(raw: pb.TabletGesture): TabletGesture {
	if (!Object.hasOwn(TABLET_GESTURE_FROM_PB, raw)) {
		throw new ProtocolError(
			'UNKNOWN_FIELD',
			`unknown TabletGesture ${String(raw)}`
		);
	}
	return TABLET_GESTURE_FROM_PB[raw];
}

const TABLET_GESTURE_TO_PB: Readonly<Record<TabletGesture, pb.TabletGesture>> =
	{
		double_tap: pb.TabletGesture.DOUBLE_TAP,
	};

export function encodeTabletGesture(v: TabletGesture): pb.TabletGesture {
	return TABLET_GESTURE_TO_PB[v];
}
