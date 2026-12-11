// Shared invariant validation for both wire decoding and encoding.
// Every boundary rule from proto/skiff.proto lives here once.

import {
	CAPABILITY_LEN,
	MAX_SELECTION_BYTES,
	ProtocolError,
	SCHEMA_DIGEST_LEN,
} from './errors.ts';
import type {
	AudioPacket,
	AudioSamples,
	ButtonChange,
	ContinuousScroll,
	CursorImage,
	Deliver,
	DisplayWish,
	Frame,
	KeyboardEnter,
	LaneOpening,
	Open,
	OpenTarget,
	Point,
	PointerEvent,
	Representation,
	Scroll,
	Selection,
	SurfaceShow,
	TabletButtonChange,
	TabletPose,
	TabletProximityIn,
	TabletUpdate,
	TextCommit,
	TextDelete,
} from './types.ts';
import { validateUrl } from './uri.ts';

const AV1_CODEC_RE = /^av01\.[0-2]\.[0-9]{2}[MH]\.(08|10|12)$/;
const MIME_RE = /^[a-z0-9][a-z0-9!#$&^_.+-]*\/[a-z0-9][a-z0-9!#$&^_.+-]*$/;
const CONTROL_CHAR_RE = /\p{Cc}/u;

const MAX_U32 = 0xffff_ffff;
const MAX_U64 = 0xffff_ffff_ffff_ffffn;
const MAX_SURFACE_ORIGIN_BYTES = 128;
const MAX_DETAIL_BYTES = 1024;
const MAX_MIME_BYTES = 255;
const MAX_CURSOR_SIDE = 512;
const MAX_SELECTION_ITEMS = 32;
const MAX_AUDIO_OPUS_BYTES = 4096;
const MAX_POINT_COORD = 16_777_216;
const MAX_CONTINUOUS_DELTA = 16_777_216;
const MAX_DISCRETE_DELTA = 120_000;
const MAX_POINTER_BUTTONS = 5;
const MAX_PRESSED_KEYS = 16;
const MAX_LOCKED_KEYS = 2;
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
const MAX_TABLET_POSES = 64;
const MAX_TABLET_BUTTONS = 3;

export { validateUrl };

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

export function assertNonZeroUint64(value: bigint, field: string): bigint {
	if (value < 1n || value > MAX_U64) {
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
	const len = utf8ByteLength(detail);
	if (len === 0 || len > MAX_DETAIL_BYTES) {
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

export function validateSurfaceOrigin(origin: string): string {
	const byteLen = utf8ByteLength(origin);
	if (
		byteLen === 0 ||
		byteLen > MAX_SURFACE_ORIGIN_BYTES ||
		CONTROL_CHAR_RE.test(origin)
	) {
		throw new ProtocolError('INVALID_LENGTH', 'surface_show.origin');
	}
	return origin;
}

export function validateSurfaceShow(show: SurfaceShow): SurfaceShow {
	validateUrl(show.url);
	if (show.target !== undefined) {
		assertNonZeroUint64(show.target, 'surface_show.target');
	}
	if (show.origin !== undefined) {
		validateSurfaceOrigin(show.origin);
	}
	return show;
}

export function validateOpenTarget(target: OpenTarget): OpenTarget {
	switch (target.kind) {
		case 'external':
			validateUrl(target.url);
			break;
		case 'surface':
			if (target.action.is === 'show') {
				validateSurfaceShow(target.action.show);
			}
			break;
	}
	return target;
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
	if (utf8ByteLength(mime) > MAX_MIME_BYTES) {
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

export function validateContinuousScroll(
	cs: ContinuousScroll
): ContinuousScroll {
	if (cs.is === 'move') {
		if (
			!Number.isInteger(cs.dx) ||
			cs.dx < -MAX_CONTINUOUS_DELTA ||
			cs.dx > MAX_CONTINUOUS_DELTA
		) {
			throw new ProtocolError('OUT_OF_RANGE', 'scroll_move.dx');
		}
		if (
			!Number.isInteger(cs.dy) ||
			cs.dy < -MAX_CONTINUOUS_DELTA ||
			cs.dy > MAX_CONTINUOUS_DELTA
		) {
			throw new ProtocolError('OUT_OF_RANGE', 'scroll_move.dy');
		}
		if (cs.dx === 0 && cs.dy === 0) {
			throw new ProtocolError('SCROLL_MOVE_EMPTY', 'scroll_move');
		}
	}
	return cs;
}

export function validateScroll(scroll: Scroll): Scroll {
	if (scroll.kind === 'continuous') {
		validateContinuousScroll(scroll.continuous);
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

function validatePointerButtons(
	buttons: readonly ButtonChange[],
	min: number,
	field: string
): void {
	if (buttons.length < min || buttons.length > MAX_POINTER_BUTTONS) {
		throw new ProtocolError('INVALID_LENGTH', field);
	}
	const seen = new Set<string>();
	for (const change of buttons) {
		if (seen.has(change.button)) {
			throw new ProtocolError('POINTER_BUTTONS_UNIQUE', field);
		}
		seen.add(change.button);
	}
}

export function validatePointerEvent(pe: PointerEvent): PointerEvent {
	switch (pe.is) {
		case 'move':
			validatePoint(pe.at);
			validatePointerButtons(pe.buttons, 0, 'pointer_move.buttons');
			if (pe.scroll !== undefined) validateScroll(pe.scroll);
			break;
		case 'buttons':
			validatePointerButtons(pe.buttons, 1, 'pointer_buttons.buttons');
			if (pe.scroll !== undefined) validateScroll(pe.scroll);
			break;
		case 'scroll':
			validateScroll(pe.scroll);
			break;
	}
	return pe;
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
	if (ke.locked.length > MAX_LOCKED_KEYS) {
		throw new ProtocolError('INVALID_LENGTH', 'keyboard_enter.locked');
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
	switch (td.is) {
		case 'before':
			if (
				!Number.isInteger(td.count) ||
				td.count < 1 ||
				td.count > MAX_TEXT_DELETE_SIDE
			) {
				throw new ProtocolError('OUT_OF_RANGE', 'text_delete.before');
			}
			break;
		case 'after':
			if (
				!Number.isInteger(td.count) ||
				td.count < 1 ||
				td.count > MAX_TEXT_DELETE_SIDE
			) {
				throw new ProtocolError('OUT_OF_RANGE', 'text_delete.after');
			}
			break;
		case 'both':
			if (
				!Number.isInteger(td.before) ||
				td.before < 1 ||
				td.before > MAX_TEXT_DELETE_SIDE
			) {
				throw new ProtocolError('OUT_OF_RANGE', 'text_delete_range.before');
			}
			if (
				!Number.isInteger(td.after) ||
				td.after < 1 ||
				td.after > MAX_TEXT_DELETE_SIDE
			) {
				throw new ProtocolError('OUT_OF_RANGE', 'text_delete_range.after');
			}
			break;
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

export function validateTabletPose(pose: TabletPose): TabletPose {
	validatePoint(pose.at);
	const prefix = pose.state === 'hover' ? 'hover_pose' : 'contact_pose';
	if (pose.state === 'hover') {
		if (
			!Number.isInteger(pose.distance) ||
			pose.distance < 0 ||
			pose.distance > MAX_TABLET_DISTANCE
		) {
			throw new ProtocolError('OUT_OF_RANGE', 'hover_pose.distance');
		}
	} else if (
		!Number.isInteger(pose.pressure) ||
		pose.pressure < 0 ||
		pose.pressure > MAX_TABLET_PRESSURE
	) {
		throw new ProtocolError('OUT_OF_RANGE', 'contact_pose.pressure');
	}
	if (
		!Number.isInteger(pose.tiltX256) ||
		pose.tiltX256 < -MAX_TABLET_TILT_256 ||
		pose.tiltX256 > MAX_TABLET_TILT_256
	) {
		throw new ProtocolError('OUT_OF_RANGE', `${prefix}.tilt_x_256`);
	}
	if (
		!Number.isInteger(pose.tiltY256) ||
		pose.tiltY256 < -MAX_TABLET_TILT_256 ||
		pose.tiltY256 > MAX_TABLET_TILT_256
	) {
		throw new ProtocolError('OUT_OF_RANGE', `${prefix}.tilt_y_256`);
	}
	if (
		!Number.isInteger(pose.rotation256) ||
		pose.rotation256 < 0 ||
		pose.rotation256 > MAX_TABLET_ROTATION_256
	) {
		throw new ProtocolError('OUT_OF_RANGE', `${prefix}.rotation_256`);
	}
	if (
		!Number.isInteger(pose.dtUs) ||
		pose.dtUs < 0 ||
		pose.dtUs > MAX_TABLET_DT_US
	) {
		throw new ProtocolError('OUT_OF_RANGE', `${prefix}.dt_us`);
	}
	return pose;
}

export function validateTabletProximityIn(
	prox: TabletProximityIn
): TabletProximityIn {
	validateTabletPose(prox.pose);
	return prox;
}

function validateTabletButtons(
	buttons: readonly TabletButtonChange[],
	min: number,
	field: string
): void {
	if (buttons.length < min || buttons.length > MAX_TABLET_BUTTONS) {
		throw new ProtocolError('INVALID_LENGTH', field);
	}
	const seen = new Set<string>();
	for (const change of buttons) {
		if (seen.has(change.button)) {
			throw new ProtocolError('TABLET_BUTTONS_UNIQUE', field);
		}
		seen.add(change.button);
	}
}

export function validateTabletUpdate(update: TabletUpdate): TabletUpdate {
	switch (update.is) {
		case 'poses':
			if (update.poses.length < 1 || update.poses.length > MAX_TABLET_POSES) {
				throw new ProtocolError('INVALID_LENGTH', 'tablet_poses.poses');
			}
			for (const pose of update.poses) {
				validateTabletPose(pose);
			}
			validateTabletButtons(update.buttons, 0, 'tablet_poses.buttons');
			break;
		case 'buttons':
			validateTabletButtons(update.buttons, 1, 'tablet_buttons.buttons');
			break;
	}
	return update;
}

export function validateDeliver(deliver: Deliver): Deliver {
	switch (deliver.payload.kind) {
		case 'text': {
			const byteLen = utf8ByteLength(deliver.payload.text);
			if (byteLen === 0 || byteLen > MAX_SELECTION_BYTES) {
				throw new ProtocolError('INVALID_LENGTH', 'deliver.text');
			}
			if (deliver.payload.text.includes('\0')) {
				throw new ProtocolError('DELIVER_TEXT_NUL', 'deliver.text');
			}
			break;
		}
		case 'png': {
			const byteLen = deliver.payload.png.byteLength;
			if (byteLen === 0 || byteLen > MAX_SELECTION_BYTES) {
				throw new ProtocolError('INVALID_LENGTH', 'deliver.png');
			}
			break;
		}
	}
	if (deliver.target !== undefined) {
		assertNonZeroUint64(deliver.target, 'deliver.target');
	}
	return deliver;
}
