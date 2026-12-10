// Shared invariant validation for both wire decoding and encoding.
// Every boundary rule from proto/skiff.proto and src/protocol/types.rs lives here once.

import {
	CAPABILITY_LEN,
	MAX_SELECTION_BYTES,
	ProtocolError,
	SCHEMA_DIGEST_LEN,
} from './errors.ts';
import type {
	AudioPacket,
	AudioSamples,
	CursorImage,
	DisplayWish,
	Frame,
	KeyboardEnter,
	LaneOpening,
	Open,
	Point,
	PointerFrame,
	Representation,
	Scroll,
	Selection,
	TabletMotion,
	TabletProximityIn,
	TabletSample,
	TextCommit,
	TextDelete,
} from './types.ts';
import { validateLinkUrl } from './uri.ts';

const AV1_CODEC_RE = /^av01\.[0-2]\.[0-9]{2}[MH]\.(08|10|12)$/;
const MIME_RE = /^[a-z0-9][a-z0-9!#$&^_.+-]*\/[a-z0-9][a-z0-9!#$&^_.+-]*$/;

const MAX_U32 = 0xffff_ffff;
const MAX_U64 = 0xffff_ffff_ffff_ffffn;
const MAX_DETAIL_LEN = 1024;
const MAX_MIME_LEN = 255;
const MAX_CURSOR_SIDE = 512;
const MAX_SELECTION_ITEMS = 32;
const MAX_AUDIO_OPUS_BYTES = 4096;
const MAX_POINT_COORD = 16_777_216;
const MAX_CONTINUOUS_DELTA = 16_777_216;
const MAX_DISCRETE_DELTA = 120_000;
const MAX_POINTER_BUTTONS = 5;
const MAX_PRESSED_KEYS = 16;
const MAX_TEXT_COMMIT_BYTES = 4096;
const MAX_TEXT_DELETE_SIDE = 1024;
const MAX_DISPLAY_SIDE = 16_384;
const MIN_DISPLAY_SCALE = 30;
const MAX_DISPLAY_SCALE = 1200;
const MAX_TABLET_PRESSURE = 65_535;
const MAX_TABLET_DISTANCE = 65_535;
const MAX_TABLET_TILT_256 = 23_040;
const MAX_TABLET_ROTATION_256 = 92_159;
const MAX_TABLET_DT_US = 100_000;
const MAX_TABLET_SAMPLES = 64;
const MAX_TABLET_BUTTONS = 3;

export { validateLinkUrl };

/** Counts Unicode scalar values (code points), matching protovalidate string.*_len. */
export function codePointLength(s: string): number {
	let count = 0;
	for (let i = 0; i < s.length; i++) {
		const c = s.charCodeAt(i);
		if (c >= 0xd800 && c <= 0xdbff && i + 1 < s.length) {
			const next = s.charCodeAt(i + 1);
			if (next >= 0xdc00 && next <= 0xdfff) {
				i++;
			}
		}
		count++;
	}
	return count;
}

/** Computes UTF-8 byte length without allocating an encoded buffer. */
export function utf8ByteLength(s: string): number {
	let bytes = 0;
	for (let i = 0; i < s.length; i++) {
		const c = s.charCodeAt(i);
		if (c < 0x80) {
			bytes += 1;
		} else if (c < 0x800) {
			bytes += 2;
		} else if (c >= 0xd800 && c <= 0xdbff && i + 1 < s.length) {
			const next = s.charCodeAt(i + 1);
			if (next >= 0xdc00 && next <= 0xdfff) {
				bytes += 4;
				i++;
			} else {
				bytes += 3;
			}
		} else {
			bytes += 3;
		}
	}
	return bytes;
}

export function assertUint32(value: number, field: string): number {
	if (!Number.isInteger(value) || value < 0 || value > MAX_U32) {
		throw new ProtocolError('OUT_OF_RANGE', field);
	}
	return value;
}

export function assertUint64(value: bigint, field: string): bigint {
	if (value < 0n || value > MAX_U64) {
		throw new ProtocolError('OUT_OF_RANGE', field);
	}
	return value;
}

export function validateCapability(
	bytes: Uint8Array,
	field: string
): Uint8Array {
	if (bytes.byteLength !== CAPABILITY_LEN) {
		throw new ProtocolError('INVALID_LENGTH', field);
	}
	return bytes;
}

export function validateSchemaDigest(bytes: Uint8Array): Uint8Array {
	if (bytes.byteLength !== SCHEMA_DIGEST_LEN) {
		throw new ProtocolError('INVALID_LENGTH', 'open.schema');
	}
	return bytes;
}

export function validateCodec(codec: string): string {
	if (!AV1_CODEC_RE.test(codec)) {
		throw new ProtocolError('INVALID_PATTERN', 'open.codec');
	}
	return codec;
}

export function validateDetail(detail: string, field: string): string {
	const len = codePointLength(detail);
	if (len === 0 || len > MAX_DETAIL_LEN) {
		throw new ProtocolError('INVALID_LENGTH', field);
	}
	return detail;
}

export function validateStatsJson(json: string): string {
	if (json.length === 0) {
		throw new ProtocolError('INVALID_LENGTH', 'answer.stats_json');
	}
	return json;
}

export function validatePng(bytes: Uint8Array): Uint8Array {
	if (bytes.byteLength === 0) {
		throw new ProtocolError('INVALID_LENGTH', 'answer.png');
	}
	return bytes;
}

export function validateOpen(open: Open): Open {
	validateCapability(open.capability, 'open.capability');
	validateCodec(open.codec);
	validateSchemaDigest(open.schema);
	return open;
}

export function validateCursorImage(img: CursorImage): CursorImage {
	if (
		!Number.isInteger(img.width) ||
		img.width < 1 ||
		img.width > MAX_CURSOR_SIDE
	) {
		throw new ProtocolError('OUT_OF_RANGE', 'cursor_image.width');
	}
	if (
		!Number.isInteger(img.height) ||
		img.height < 1 ||
		img.height > MAX_CURSOR_SIDE
	) {
		throw new ProtocolError('OUT_OF_RANGE', 'cursor_image.height');
	}
	assertUint32(img.hotX, 'cursor_image.hot_x');
	assertUint32(img.hotY, 'cursor_image.hot_y');
	const expectedBytes = img.width * img.height * 4;
	if (img.bgra.byteLength !== expectedBytes) {
		throw new ProtocolError('CURSOR_PIXELS', 'cursor_image.bgra');
	}
	if (img.hotX >= img.width || img.hotY >= img.height) {
		throw new ProtocolError('CURSOR_HOT', 'cursor_image.hot');
	}
	return img;
}

export function validateMime(mime: string): string {
	if (codePointLength(mime) > MAX_MIME_LEN) {
		throw new ProtocolError('INVALID_LENGTH', 'representation.mime');
	}
	if (!MIME_RE.test(mime)) {
		throw new ProtocolError('INVALID_PATTERN', 'representation.mime');
	}
	return mime;
}

export function validateRepresentation(rep: Representation): Representation {
	validateMime(rep.mime);
	const isTextMime = rep.mime.startsWith('text/');
	if (rep.kind === 'text') {
		const byteLen = utf8ByteLength(rep.text);
		if (byteLen === 0 || byteLen > MAX_SELECTION_BYTES) {
			throw new ProtocolError('INVALID_LENGTH', 'representation.text');
		}
		if (!isTextMime) {
			throw new ProtocolError('REPRESENTATION_TEXT', 'representation.text');
		}
	} else {
		if (
			rep.data.byteLength === 0 ||
			rep.data.byteLength > MAX_SELECTION_BYTES
		) {
			throw new ProtocolError('INVALID_LENGTH', 'representation.data');
		}
		if (isTextMime) {
			throw new ProtocolError('REPRESENTATION_TEXT', 'representation.data');
		}
	}
	return rep;
}

export function validateSelection(selection: Selection): Selection {
	const count = selection.representations.length;
	if (count < 1 || count > MAX_SELECTION_ITEMS) {
		throw new ProtocolError('INVALID_LENGTH', 'selection.representations');
	}
	const seen = new Set<string>();
	let total = 0;
	for (const rep of selection.representations) {
		validateRepresentation(rep);
		if (seen.has(rep.mime)) {
			throw new ProtocolError('SELECTION_UNIQUE', 'selection.representations');
		}
		seen.add(rep.mime);
		total +=
			rep.kind === 'text' ? utf8ByteLength(rep.text) : rep.data.byteLength;
		if (total > MAX_SELECTION_BYTES) {
			throw new ProtocolError(
				'SELECTION_TOO_LARGE',
				'selection.representations'
			);
		}
	}
	return selection;
}

export function validateAudioSamples(samples: number): AudioSamples {
	switch (samples) {
		case 120:
		case 240:
		case 480:
		case 960:
		case 1920:
		case 2880:
			return samples;
		default:
			throw new ProtocolError(
				'AUDIO_SAMPLES',
				`unsupported samples: ${samples}`
			);
	}
}

export function validateAudioPacket(pkt: AudioPacket): AudioPacket {
	assertUint64(pkt.ptsUs, 'audio_packet.pts_us');
	validateAudioSamples(pkt.samples);
	if (pkt.opus.byteLength === 0 || pkt.opus.byteLength > MAX_AUDIO_OPUS_BYTES) {
		throw new ProtocolError('INVALID_LENGTH', 'audio_packet.opus');
	}
	return pkt;
}

export function validatePoint(pt: Point): Point {
	if (!Number.isInteger(pt.x) || pt.x < 0 || pt.x > MAX_POINT_COORD) {
		throw new ProtocolError('OUT_OF_RANGE', 'point.x');
	}
	if (!Number.isInteger(pt.y) || pt.y < 0 || pt.y > MAX_POINT_COORD) {
		throw new ProtocolError('OUT_OF_RANGE', 'point.y');
	}
	return pt;
}

export function validateScroll(scroll: Scroll): Scroll {
	if (scroll.kind === 'continuous') {
		if (
			!Number.isInteger(scroll.dx) ||
			scroll.dx < -MAX_CONTINUOUS_DELTA ||
			scroll.dx > MAX_CONTINUOUS_DELTA
		) {
			throw new ProtocolError('OUT_OF_RANGE', 'continuous_scroll.dx');
		}
		if (
			!Number.isInteger(scroll.dy) ||
			scroll.dy < -MAX_CONTINUOUS_DELTA ||
			scroll.dy > MAX_CONTINUOUS_DELTA
		) {
			throw new ProtocolError('OUT_OF_RANGE', 'continuous_scroll.dy');
		}
		const terminal = scroll.phase === 'ended' || scroll.phase === 'cancelled';
		if (scroll.dx === 0 && scroll.dy === 0 && !terminal) {
			throw new ProtocolError('CONTINUOUS_SCROLL_EMPTY', 'continuous_scroll');
		}
	} else {
		if (
			!Number.isInteger(scroll.dx120) ||
			scroll.dx120 < -MAX_DISCRETE_DELTA ||
			scroll.dx120 > MAX_DISCRETE_DELTA
		) {
			throw new ProtocolError('OUT_OF_RANGE', 'discrete_scroll.dx_120');
		}
		if (
			!Number.isInteger(scroll.dy120) ||
			scroll.dy120 < -MAX_DISCRETE_DELTA ||
			scroll.dy120 > MAX_DISCRETE_DELTA
		) {
			throw new ProtocolError('OUT_OF_RANGE', 'discrete_scroll.dy_120');
		}
		if (scroll.dx120 === 0 && scroll.dy120 === 0) {
			throw new ProtocolError('DISCRETE_SCROLL_EMPTY', 'discrete_scroll');
		}
	}
	return scroll;
}

export function validatePointerFrame(pf: PointerFrame): PointerFrame {
	if (pf.buttons.length > MAX_POINTER_BUTTONS) {
		throw new ProtocolError('INVALID_LENGTH', 'pointer_frame.buttons');
	}
	if (pf.at !== undefined) {
		validatePoint(pf.at);
	}
	if (pf.scroll !== undefined) {
		validateScroll(pf.scroll);
	}
	if (
		pf.at === undefined &&
		pf.buttons.length === 0 &&
		pf.scroll === undefined
	) {
		throw new ProtocolError('POINTER_EMPTY', 'pointer_frame');
	}
	const seen = new Set<string>();
	for (const change of pf.buttons) {
		if (seen.has(change.button)) {
			throw new ProtocolError(
				'POINTER_BUTTONS_UNIQUE',
				'pointer_frame.buttons'
			);
		}
		seen.add(change.button);
	}
	return pf;
}

export function validateKeyboardEnter(ke: KeyboardEnter): KeyboardEnter {
	if (ke.pressed.length > MAX_PRESSED_KEYS) {
		throw new ProtocolError('INVALID_LENGTH', 'keyboard_enter.pressed');
	}
	const seenPressed = new Set<string>();
	for (const usage of ke.pressed) {
		if (seenPressed.has(usage)) {
			throw new ProtocolError('DUPLICATE_ITEM', 'keyboard_enter.pressed');
		}
		seenPressed.add(usage);
	}
	const seenLocked = new Set<string>();
	for (const lock of ke.locked) {
		if (seenLocked.has(lock)) {
			throw new ProtocolError('DUPLICATE_ITEM', 'keyboard_enter.locked');
		}
		seenLocked.add(lock);
	}
	return ke;
}

export function validateTextCommit(tc: TextCommit): TextCommit {
	const byteLen = utf8ByteLength(tc.text);
	if (byteLen === 0 || byteLen > MAX_TEXT_COMMIT_BYTES) {
		throw new ProtocolError('INVALID_LENGTH', 'text_commit.text');
	}
	if (tc.text.includes('\0')) {
		throw new ProtocolError('TEXT_COMMIT_NUL', 'text_commit.text');
	}
	return tc;
}

export function validateTextDelete(td: TextDelete): TextDelete {
	if (
		!Number.isInteger(td.before) ||
		td.before < 0 ||
		td.before > MAX_TEXT_DELETE_SIDE
	) {
		throw new ProtocolError('OUT_OF_RANGE', 'text_delete.before');
	}
	if (
		!Number.isInteger(td.after) ||
		td.after < 0 ||
		td.after > MAX_TEXT_DELETE_SIDE
	) {
		throw new ProtocolError('OUT_OF_RANGE', 'text_delete.after');
	}
	if (td.before === 0 && td.after === 0) {
		throw new ProtocolError('TEXT_DELETE_EMPTY', 'text_delete');
	}
	return td;
}

export function validateDisplayWish(dw: DisplayWish): DisplayWish {
	if (
		!Number.isInteger(dw.width) ||
		dw.width < 1 ||
		dw.width > MAX_DISPLAY_SIDE
	) {
		throw new ProtocolError('OUT_OF_RANGE', 'display_wish.width');
	}
	if (
		!Number.isInteger(dw.height) ||
		dw.height < 1 ||
		dw.height > MAX_DISPLAY_SIDE
	) {
		throw new ProtocolError('OUT_OF_RANGE', 'display_wish.height');
	}
	if (
		!Number.isInteger(dw.scale120) ||
		dw.scale120 < MIN_DISPLAY_SCALE ||
		dw.scale120 > MAX_DISPLAY_SCALE
	) {
		throw new ProtocolError('OUT_OF_RANGE', 'display_wish.scale_120');
	}
	return dw;
}

export function validateLaneOpening(lo: LaneOpening): LaneOpening {
	validateCapability(lo.capability, 'lane_opening.capability');
	if (lo.holds.kind === 'through') {
		assertUint32(lo.holds.version, 'holds.through');
	}
	return lo;
}

export function validateFrame(frame: Frame): Frame {
	assertUint32(frame.version, 'frame.version');
	assertUint32(frame.pipeUs, 'frame.pipe_us');
	if (frame.av1.byteLength === 0) {
		throw new ProtocolError('INVALID_LENGTH', 'frame.av1');
	}
	return frame;
}

export function validateTabletSample(sample: TabletSample): TabletSample {
	validatePoint(sample.at);
	if (
		!Number.isInteger(sample.pressure) ||
		sample.pressure < 0 ||
		sample.pressure > MAX_TABLET_PRESSURE
	) {
		throw new ProtocolError('OUT_OF_RANGE', 'tablet_sample.pressure');
	}
	if (
		!Number.isInteger(sample.distance) ||
		sample.distance < 0 ||
		sample.distance > MAX_TABLET_DISTANCE
	) {
		throw new ProtocolError('OUT_OF_RANGE', 'tablet_sample.distance');
	}
	if (
		!Number.isInteger(sample.tiltX256) ||
		sample.tiltX256 < -MAX_TABLET_TILT_256 ||
		sample.tiltX256 > MAX_TABLET_TILT_256
	) {
		throw new ProtocolError('OUT_OF_RANGE', 'tablet_sample.tilt_x_256');
	}
	if (
		!Number.isInteger(sample.tiltY256) ||
		sample.tiltY256 < -MAX_TABLET_TILT_256 ||
		sample.tiltY256 > MAX_TABLET_TILT_256
	) {
		throw new ProtocolError('OUT_OF_RANGE', 'tablet_sample.tilt_y_256');
	}
	if (
		!Number.isInteger(sample.rotation256) ||
		sample.rotation256 < 0 ||
		sample.rotation256 > MAX_TABLET_ROTATION_256
	) {
		throw new ProtocolError('OUT_OF_RANGE', 'tablet_sample.rotation_256');
	}
	if (
		!Number.isInteger(sample.dtUs) ||
		sample.dtUs < 0 ||
		sample.dtUs > MAX_TABLET_DT_US
	) {
		throw new ProtocolError('OUT_OF_RANGE', 'tablet_sample.dt_us');
	}
	return sample;
}

export function validateTabletProximityIn(
	prox: TabletProximityIn
): TabletProximityIn {
	validateTabletSample(prox.pose);
	return prox;
}

export function validateTabletMotion(motion: TabletMotion): TabletMotion {
	if (motion.samples.length > MAX_TABLET_SAMPLES) {
		throw new ProtocolError('INVALID_LENGTH', 'tablet_motion.samples');
	}
	if (motion.buttons.length > MAX_TABLET_BUTTONS) {
		throw new ProtocolError('INVALID_LENGTH', 'tablet_motion.buttons');
	}
	for (const sample of motion.samples) {
		validateTabletSample(sample);
	}
	if (
		motion.samples.length === 0 &&
		motion.tip === undefined &&
		motion.buttons.length === 0
	) {
		throw new ProtocolError('TABLET_MOTION_EMPTY', 'tablet_motion');
	}
	const seen = new Set<string>();
	for (const change of motion.buttons) {
		if (seen.has(change.button)) {
			throw new ProtocolError('TABLET_BUTTONS_UNIQUE', 'tablet_motion.buttons');
		}
		seen.add(change.button);
	}
	return motion;
}
