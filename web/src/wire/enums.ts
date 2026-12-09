// Closed-enum decoders and encoders between generated protobuf enums and domain vocabularies.

import * as pb from '../gen/voxl_pb.js';
import { ProtocolError } from './errors.ts';
import { hidOfKey, keyFromHid, type KeyUsage } from './keys.ts';
import type {
	AudioChannels,
	Button,
	ButtonState,
	Coding,
	KeyState,
	Lock,
	ScrollPhase,
	Told,
} from './types.ts';

export function decodeKeyUsage(raw: pb.KeyUsage): KeyUsage {
	const usage = keyFromHid(raw);
	if (usage === undefined) {
		throw new ProtocolError('UNKNOWN_FIELD', `unknown KeyUsage ${String(raw)}`);
	}
	return usage;
}

export function encodeKeyUsage(usage: KeyUsage): pb.KeyUsage {
	return hidOfKey(usage);
}

export function decodeTold(raw: pb.Told): Told {
	switch (raw) {
		case pb.Told.VIEWER:
			return 'viewer';
		case pb.Told.NOBODY:
			return 'nobody';
		default:
			throw new ProtocolError('UNKNOWN_FIELD', `unknown Told ${String(raw)}`);
	}
}

export function encodeTold(v: Told): pb.Told {
	switch (v) {
		case 'viewer':
			return pb.Told.VIEWER;
		case 'nobody':
			return pb.Told.NOBODY;
	}
}

export function decodeAudioChannels(raw: pb.AudioChannels): AudioChannels {
	switch (raw) {
		case pb.AudioChannels.MONO:
			return 'mono';
		case pb.AudioChannels.STEREO:
			return 'stereo';
		default:
			throw new ProtocolError(
				'UNKNOWN_FIELD',
				`unknown AudioChannels ${String(raw)}`
			);
	}
}

export function encodeAudioChannels(v: AudioChannels): pb.AudioChannels {
	switch (v) {
		case 'mono':
			return pb.AudioChannels.MONO;
		case 'stereo':
			return pb.AudioChannels.STEREO;
	}
}

export function decodeButton(raw: pb.Button): Button {
	switch (raw) {
		case pb.Button.PRIMARY:
			return 'primary';
		case pb.Button.SECONDARY:
			return 'secondary';
		case pb.Button.TERTIARY:
			return 'tertiary';
		case pb.Button.BACK:
			return 'back';
		case pb.Button.FORWARD:
			return 'forward';
		default:
			throw new ProtocolError('UNKNOWN_FIELD', `unknown Button ${String(raw)}`);
	}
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

export function decodeButtonState(raw: pb.ButtonState): ButtonState {
	switch (raw) {
		case pb.ButtonState.RELEASED:
			return 'released';
		case pb.ButtonState.PRESSED:
			return 'pressed';
		default:
			throw new ProtocolError(
				'UNKNOWN_FIELD',
				`unknown ButtonState ${String(raw)}`
			);
	}
}

export function encodeButtonState(v: ButtonState): pb.ButtonState {
	switch (v) {
		case 'released':
			return pb.ButtonState.RELEASED;
		case 'pressed':
			return pb.ButtonState.PRESSED;
	}
}

export function decodeScrollPhase(raw: pb.ScrollPhase): ScrollPhase {
	switch (raw) {
		case pb.ScrollPhase.BEGAN:
			return 'began';
		case pb.ScrollPhase.CHANGED:
			return 'changed';
		case pb.ScrollPhase.ENDED:
			return 'ended';
		case pb.ScrollPhase.CANCELLED:
			return 'cancelled';
		default:
			throw new ProtocolError(
				'UNKNOWN_FIELD',
				`unknown ScrollPhase ${String(raw)}`
			);
	}
}

export function encodeScrollPhase(v: ScrollPhase): pb.ScrollPhase {
	switch (v) {
		case 'began':
			return pb.ScrollPhase.BEGAN;
		case 'changed':
			return pb.ScrollPhase.CHANGED;
		case 'ended':
			return pb.ScrollPhase.ENDED;
		case 'cancelled':
			return pb.ScrollPhase.CANCELLED;
	}
}

export function decodeLock(raw: pb.Lock): Lock {
	switch (raw) {
		case pb.Lock.CAPS:
			return 'caps';
		case pb.Lock.NUM:
			return 'num';
		default:
			throw new ProtocolError('UNKNOWN_FIELD', `unknown Lock ${String(raw)}`);
	}
}

export function encodeLock(v: Lock): pb.Lock {
	switch (v) {
		case 'caps':
			return pb.Lock.CAPS;
		case 'num':
			return pb.Lock.NUM;
	}
}

export function decodeKeyState(raw: pb.KeyState): KeyState {
	switch (raw) {
		case pb.KeyState.RELEASED:
			return 'released';
		case pb.KeyState.PRESSED:
			return 'pressed';
		case pb.KeyState.REPEATED:
			return 'repeated';
		default:
			throw new ProtocolError(
				'UNKNOWN_FIELD',
				`unknown KeyState ${String(raw)}`
			);
	}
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

export function decodeCoding(raw: pb.Coding): Coding {
	switch (raw) {
		case pb.Coding.KEY:
			return 'key';
		case pb.Coding.DELTA:
			return 'delta';
		default:
			throw new ProtocolError('UNKNOWN_FIELD', `unknown Coding ${String(raw)}`);
	}
}

export function encodeCoding(v: Coding): pb.Coding {
	switch (v) {
		case 'key':
			return pb.Coding.KEY;
		case 'delta':
			return pb.Coding.DELTA;
	}
}
