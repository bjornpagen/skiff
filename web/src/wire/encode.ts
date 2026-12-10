// Strict domain-to-protobuf encoding for all 8 top-level messages in proto/skiff.proto.

import { create, toBinary } from '@bufbuild/protobuf';
import * as pb from '../gen/skiff_pb.js';
import {
	encodeAudioChannels,
	encodeButton,
	encodeButtonState,
	encodeCoding,
	encodeKeyState,
	encodeKeyUsage,
	encodeLock,
	encodeScrollPhase,
	encodeTabletButton,
	encodeTabletTip,
	encodeTabletTool,
	encodeTold,
} from './enums.ts';
import { MAX_MESSAGE, ProtocolError } from './errors.ts';
import type {
	Answer,
	AudioPacket,
	AudioStatus,
	AudioWish,
	ButtonChange,
	Cursor,
	CursorImage,
	DisplayWish,
	Down,
	Ended,
	Frame,
	FromPage,
	Holds,
	Key,
	KeyboardEnter,
	LaneOpening,
	MicWish,
	Open,
	Opening,
	Point,
	PointerFrame,
	RelayEnded,
	Representation,
	Scroll,
	Selection,
	TabletButtonChange,
	TabletFrame,
	TabletMotion,
	TabletProximityIn,
	TabletSample,
	TextCommit,
	TextDelete,
	ToPage,
	Took,
	Up,
	Watch,
} from './types.ts';
import {
	assertUint32,
	validateAudioPacket,
	validateCursorImage,
	validateDetail,
	validateDisplayWish,
	validateFrame,
	validateKeyboardEnter,
	validateLaneOpening,
	validateLinkUrl,
	validateOpen,
	validatePng,
	validatePoint,
	validatePointerFrame,
	validateRepresentation,
	validateScroll,
	validateSelection,
	validateStatsJson,
	validateTabletMotion,
	validateTabletProximityIn,
	validateTabletSample,
	validateTextCommit,
	validateTextDelete,
} from './validate.ts';

function checkMaxEncoded(
	bytes: Uint8Array<ArrayBuffer>
): Uint8Array<ArrayBuffer> {
	if (bytes.byteLength > MAX_MESSAGE) {
		throw new ProtocolError(
			'OVER_MAX_MESSAGE',
			`encoded message length ${bytes.byteLength} exceeds max ${MAX_MESSAGE}`
		);
	}
	return bytes;
}

function toLinkProto(url: string): pb.Link {
	validateLinkUrl(url);
	return create(pb.LinkSchema, { url });
}

function toFailureProto(detail: string): pb.Failure {
	validateDetail(detail, 'failure.detail');
	return create(pb.FailureSchema, { detail });
}

function toOpenProto(v: Open): pb.Open {
	validateOpen(v);
	return create(pb.OpenSchema, {
		capability: v.capability,
		codec: v.codec,
		schema: v.schema,
	});
}

function toCursorImageProto(v: CursorImage): pb.CursorImage {
	validateCursorImage(v);
	return create(pb.CursorImageSchema, {
		width: v.width,
		height: v.height,
		hotX: v.hotX,
		hotY: v.hotY,
		bgra: v.bgra,
	});
}

function toCursorProto(v: Cursor): pb.Cursor {
	switch (v.kind) {
		case 'hidden':
			return create(pb.CursorSchema, {
				is: { case: 'hidden', value: create(pb.CursorHiddenSchema) },
			});
		case 'image':
			return create(pb.CursorSchema, {
				is: { case: 'image', value: toCursorImageProto(v.image) },
			});
	}
}

function toRepresentationProto(v: Representation): pb.Representation {
	validateRepresentation(v);
	if (v.kind === 'text') {
		return create(pb.RepresentationSchema, {
			mime: v.mime,
			content: { case: 'text', value: v.text },
		});
	}
	return create(pb.RepresentationSchema, {
		mime: v.mime,
		content: { case: 'data', value: v.data },
	});
}

function toSelectionProto(v: Selection): pb.Selection {
	validateSelection(v);
	return create(pb.SelectionSchema, {
		representations: v.representations.map(toRepresentationProto),
	});
}

function toEndedProto(v: Ended): pb.Ended {
	switch (v.kind) {
		case 'displaced':
			return create(pb.EndedSchema, {
				why: { case: 'displaced', value: create(pb.DisplacedSchema) },
			});
		case 'refused':
			validateDetail(v.detail, 'refused.detail');
			return create(pb.EndedSchema, {
				why: {
					case: 'refused',
					value: create(pb.RefusedSchema, { detail: v.detail }),
				},
			});
	}
}

function toAudioPacketProto(v: AudioPacket): pb.AudioPacket {
	validateAudioPacket(v);
	return create(pb.AudioPacketSchema, {
		ptsUs: v.ptsUs,
		samples: v.samples,
		channels: encodeAudioChannels(v.channels),
		opus: v.opus,
	});
}

function toAudioWishProto(v: AudioWish): pb.AudioWish {
	switch (v) {
		case 'off':
			return create(pb.AudioWishSchema, {
				is: { case: 'off', value: create(pb.AudioOffSchema) },
			});
		case 'on':
			return create(pb.AudioWishSchema, {
				is: { case: 'on', value: create(pb.AudioOnSchema) },
			});
	}
}

function toMicWishProto(v: MicWish): pb.MicWish {
	switch (v) {
		case 'off':
			return create(pb.MicWishSchema, {
				is: { case: 'off', value: create(pb.AudioOffSchema) },
			});
		case 'on':
			return create(pb.MicWishSchema, {
				is: { case: 'on', value: create(pb.AudioOnSchema) },
			});
	}
}

function toAudioStatusProto(v: AudioStatus): pb.AudioStatus {
	switch (v.kind) {
		case 'off':
			return create(pb.AudioStatusSchema, {
				is: { case: 'off', value: create(pb.AudioOffSchema) },
			});
		case 'active':
			return create(pb.AudioStatusSchema, {
				is: { case: 'active', value: create(pb.AudioOnSchema) },
			});
		case 'unavailable':
			return create(pb.AudioStatusSchema, {
				is: { case: 'unavailable', value: toFailureProto(v.detail) },
			});
	}
}

function toPointProto(v: Point): pb.Point {
	validatePoint(v);
	return create(pb.PointSchema, { x: v.x, y: v.y });
}

function toButtonChangeProto(v: ButtonChange): pb.ButtonChange {
	return create(pb.ButtonChangeSchema, {
		button: encodeButton(v.button),
		state: encodeButtonState(v.state),
	});
}

function toScrollProto(v: Scroll): pb.Scroll {
	validateScroll(v);
	if (v.kind === 'continuous') {
		return create(pb.ScrollSchema, {
			kind: {
				case: 'continuous',
				value: create(
					pb.ContinuousScrollSchema,
					v.phase !== undefined
						? { dx: v.dx, dy: v.dy, phase: encodeScrollPhase(v.phase) }
						: { dx: v.dx, dy: v.dy }
				),
			},
		});
	}
	return create(pb.ScrollSchema, {
		kind: {
			case: 'discrete',
			value: create(pb.DiscreteScrollSchema, {
				dx120: v.dx120,
				dy120: v.dy120,
			}),
		},
	});
}

function toPointerFrameProto(v: PointerFrame): pb.PointerFrame {
	validatePointerFrame(v);
	return create(pb.PointerFrameSchema, {
		...(v.at !== undefined ? { at: toPointProto(v.at) } : {}),
		buttons: v.buttons.map(toButtonChangeProto),
		...(v.scroll !== undefined ? { scroll: toScrollProto(v.scroll) } : {}),
	});
}

function toKeyboardEnterProto(v: KeyboardEnter): pb.KeyboardEnter {
	validateKeyboardEnter(v);
	return create(pb.KeyboardEnterSchema, {
		pressed: v.pressed.map(encodeKeyUsage),
		locked: v.locked.map(encodeLock),
	});
}

function toKeyProto(v: Key): pb.Key {
	return create(pb.KeySchema, {
		usage: encodeKeyUsage(v.usage),
		state: encodeKeyState(v.state),
	});
}

function toTextCommitProto(v: TextCommit): pb.TextCommit {
	validateTextCommit(v);
	return create(pb.TextCommitSchema, { text: v.text });
}

function toTextDeleteProto(v: TextDelete): pb.TextDelete {
	validateTextDelete(v);
	return create(pb.TextDeleteSchema, { before: v.before, after: v.after });
}

function toDisplayWishProto(v: DisplayWish): pb.DisplayWish {
	validateDisplayWish(v);
	return create(pb.DisplayWishSchema, {
		width: v.width,
		height: v.height,
		scale120: v.scale120,
	});
}

function toHoldsProto(v: Holds): pb.Holds {
	switch (v.kind) {
		case 'nothing':
			return create(pb.HoldsSchema, {
				is: { case: 'nothing', value: create(pb.HoldsNothingSchema) },
			});
		case 'through':
			assertUint32(v.version, 'holds.through');
			return create(pb.HoldsSchema, {
				is: { case: 'through', value: v.version },
			});
	}
}

function toWatchProto(v: Watch): pb.Watch {
	return create(pb.WatchSchema, { holds: toHoldsProto(v.holds) });
}

function toTookProto(v: Took): pb.Took {
	assertUint32(v.version, 'took.version');
	return create(pb.TookSchema, { version: v.version });
}

function toTabletButtonChangeProto(
	v: TabletButtonChange
): pb.TabletButtonChange {
	return create(pb.TabletButtonChangeSchema, {
		button: encodeTabletButton(v.button),
		state: encodeButtonState(v.state),
	});
}

function toTabletSampleProto(v: TabletSample): pb.TabletSample {
	validateTabletSample(v);
	return create(pb.TabletSampleSchema, {
		at: toPointProto(v.at),
		pressure: v.pressure,
		distance: v.distance,
		tiltX256: v.tiltX256,
		tiltY256: v.tiltY256,
		rotation256: v.rotation256,
		dtUs: v.dtUs,
	});
}

function toTabletProximityInProto(v: TabletProximityIn): pb.TabletProximityIn {
	validateTabletProximityIn(v);
	return create(pb.TabletProximityInSchema, {
		tool: encodeTabletTool(v.tool),
		pose: toTabletSampleProto(v.pose),
	});
}

function toTabletMotionProto(v: TabletMotion): pb.TabletMotion {
	validateTabletMotion(v);
	return create(pb.TabletMotionSchema, {
		samples: v.samples.map(toTabletSampleProto),
		...(v.tip !== undefined ? { tip: encodeTabletTip(v.tip) } : {}),
		buttons: v.buttons.map(toTabletButtonChangeProto),
	});
}

function toTabletFrameProto(v: TabletFrame): pb.TabletFrame {
	switch (v.kind) {
		case 'proximityIn':
			return create(pb.TabletFrameSchema, {
				event: {
					case: 'proximityIn',
					value: toTabletProximityInProto(v.proximityIn),
				},
			});
		case 'motion':
			return create(pb.TabletFrameSchema, {
				event: {
					case: 'motion',
					value: toTabletMotionProto(v.motion),
				},
			});
		case 'proximityOut':
			return create(pb.TabletFrameSchema, {
				event: {
					case: 'proximityOut',
					value: create(pb.TabletProximityOutSchema),
				},
			});
	}
}

function toRelayEndedProto(v: RelayEnded): pb.RelayEnded {
	switch (v.kind) {
		case 'noDoor':
			return create(pb.RelayEndedSchema, {
				why: { case: 'noDoor', value: create(pb.NoDoorSchema) },
			});
		case 'ssh':
			return create(pb.RelayEndedSchema, {
				why: { case: 'ssh', value: toFailureProto(v.detail) },
			});
		case 'controlEnded':
			return create(pb.RelayEndedSchema, {
				why: { case: 'controlEnded', value: toFailureProto(v.detail) },
			});
		case 'laneRefused':
			return create(pb.RelayEndedSchema, {
				why: { case: 'laneRefused', value: toFailureProto(v.detail) },
			});
		case 'malformed':
			return create(pb.RelayEndedSchema, {
				why: { case: 'malformed', value: toFailureProto(v.detail) },
			});
	}
}

function toDownProto(v: Down): pb.Down {
	switch (v.kind) {
		case 'open':
			return create(pb.DownSchema, {
				is: { case: 'open', value: toOpenProto(v.open) },
			});
		case 'laneAttached':
			return create(pb.DownSchema, {
				is: { case: 'laneAttached', value: create(pb.LaneAttachedSchema) },
			});
		case 'cursor':
			return create(pb.DownSchema, {
				is: { case: 'cursor', value: toCursorProto(v.cursor) },
			});
		case 'selection':
			return create(pb.DownSchema, {
				is: { case: 'selection', value: toSelectionProto(v.selection) },
			});
		case 'link':
			return create(pb.DownSchema, {
				is: { case: 'link', value: toLinkProto(v.url) },
			});
		case 'ended':
			return create(pb.DownSchema, {
				is: { case: 'ended', value: toEndedProto(v.ended) },
			});
		case 'audio':
			return create(pb.DownSchema, {
				is: { case: 'audio', value: toAudioPacketProto(v.audio) },
			});
		case 'audioStatus':
			return create(pb.DownSchema, {
				is: { case: 'audioStatus', value: toAudioStatusProto(v.status) },
			});
		case 'micStatus':
			return create(pb.DownSchema, {
				is: { case: 'micStatus', value: toAudioStatusProto(v.status) },
			});
	}
}

function toUpProto(v: Up): pb.Up {
	switch (v.kind) {
		case 'pointer':
			return create(pb.UpSchema, {
				is: { case: 'pointer', value: toPointerFrameProto(v.pointer) },
			});
		case 'keyboardEnter':
			return create(pb.UpSchema, {
				is: {
					case: 'keyboardEnter',
					value: toKeyboardEnterProto(v.keyboardEnter),
				},
			});
		case 'key':
			return create(pb.UpSchema, {
				is: { case: 'key', value: toKeyProto(v.key) },
			});
		case 'leave':
			return create(pb.UpSchema, {
				is: { case: 'leave', value: create(pb.LeaveSchema) },
			});
		case 'textCommit':
			return create(pb.UpSchema, {
				is: { case: 'textCommit', value: toTextCommitProto(v.textCommit) },
			});
		case 'textDelete':
			return create(pb.UpSchema, {
				is: { case: 'textDelete', value: toTextDeleteProto(v.textDelete) },
			});
		case 'selection':
			return create(pb.UpSchema, {
				is: { case: 'selection', value: toSelectionProto(v.selection) },
			});
		case 'display':
			return create(pb.UpSchema, {
				is: { case: 'display', value: toDisplayWishProto(v.display) },
			});
		case 'watch':
			return create(pb.UpSchema, {
				is: { case: 'watch', value: toWatchProto(v.watch) },
			});
		case 'unwatch':
			return create(pb.UpSchema, {
				is: { case: 'unwatch', value: create(pb.UnwatchSchema) },
			});
		case 'took':
			return create(pb.UpSchema, {
				is: { case: 'took', value: toTookProto(v.took) },
			});
		case 'audio':
			return create(pb.UpSchema, {
				is: { case: 'audio', value: toAudioWishProto(v.audio) },
			});
		case 'mic':
			return create(pb.UpSchema, {
				is: { case: 'mic', value: toMicWishProto(v.mic) },
			});
		case 'micPacket':
			return create(pb.UpSchema, {
				is: { case: 'micPacket', value: toAudioPacketProto(v.micPacket) },
			});
		case 'tablet':
			return create(pb.UpSchema, {
				is: { case: 'tablet', value: toTabletFrameProto(v.tablet) },
			});
	}
}

function toLaneOpeningProto(v: LaneOpening): pb.LaneOpening {
	validateLaneOpening(v);
	return create(pb.LaneOpeningSchema, {
		capability: v.capability,
		holds: toHoldsProto(v.holds),
	});
}

function toFrameProto(v: Frame): pb.Frame {
	validateFrame(v);
	return create(pb.FrameSchema, {
		version: v.version,
		coding: encodeCoding(v.coding),
		pipeUs: v.pipeUs,
		av1: v.av1,
	});
}

export function encodeOpening(v: Opening): Uint8Array<ArrayBuffer> {
	let proto: pb.Opening;
	switch (v.kind) {
		case 'join':
			proto = create(pb.OpeningSchema, {
				is: { case: 'join', value: create(pb.JoinSchema) },
			});
			break;
		case 'stats':
			proto = create(pb.OpeningSchema, {
				is: { case: 'stats', value: create(pb.StatsQuerySchema) },
			});
			break;
		case 'screenshot':
			proto = create(pb.OpeningSchema, {
				is: { case: 'screenshot', value: create(pb.ScreenshotQuerySchema) },
			});
			break;
		case 'open':
			proto = create(pb.OpeningSchema, {
				is: { case: 'open', value: toLinkProto(v.url) },
			});
			break;
	}
	return checkMaxEncoded(toBinary(pb.OpeningSchema, proto));
}

export function encodeAnswer(v: Answer): Uint8Array<ArrayBuffer> {
	let proto: pb.Answer;
	switch (v.kind) {
		case 'statsJson':
			validateStatsJson(v.statsJson);
			proto = create(pb.AnswerSchema, {
				is: { case: 'statsJson', value: v.statsJson },
			});
			break;
		case 'png':
			validatePng(v.png);
			proto = create(pb.AnswerSchema, { is: { case: 'png', value: v.png } });
			break;
		case 'told':
			proto = create(pb.AnswerSchema, {
				is: { case: 'told', value: encodeTold(v.told) },
			});
			break;
		case 'failed':
			proto = create(pb.AnswerSchema, {
				is: { case: 'failed', value: toFailureProto(v.detail) },
			});
			break;
	}
	return checkMaxEncoded(toBinary(pb.AnswerSchema, proto));
}

export function encodeDown(msg: Down): Uint8Array<ArrayBuffer> {
	return checkMaxEncoded(toBinary(pb.DownSchema, toDownProto(msg)));
}

export function encodeUp(msg: Up): Uint8Array<ArrayBuffer> {
	return checkMaxEncoded(toBinary(pb.UpSchema, toUpProto(msg)));
}

export function encodeLaneOpening(msg: LaneOpening): Uint8Array<ArrayBuffer> {
	return checkMaxEncoded(
		toBinary(pb.LaneOpeningSchema, toLaneOpeningProto(msg))
	);
}

export function encodeFrame(msg: Frame): Uint8Array<ArrayBuffer> {
	return checkMaxEncoded(toBinary(pb.FrameSchema, toFrameProto(msg)));
}

export function encodeFromPage(msg: FromPage): Uint8Array<ArrayBuffer> {
	let proto: pb.FromPage;
	switch (msg.kind) {
		case 'up':
			proto = create(pb.FromPageSchema, {
				is: { case: 'up', value: toUpProto(msg.up) },
			});
			break;
		case 'openLane':
			proto = create(pb.FromPageSchema, {
				is: { case: 'openLane', value: toLaneOpeningProto(msg.openLane) },
			});
			break;
	}
	return checkMaxEncoded(toBinary(pb.FromPageSchema, proto));
}

export function encodeToPage(msg: ToPage): Uint8Array<ArrayBuffer> {
	let proto: pb.ToPage;
	switch (msg.kind) {
		case 'down':
			proto = create(pb.ToPageSchema, {
				is: { case: 'down', value: toDownProto(msg.down) },
			});
			break;
		case 'frame':
			proto = create(pb.ToPageSchema, {
				is: { case: 'frame', value: toFrameProto(msg.frame) },
			});
			break;
		case 'laneEnded':
			proto = create(pb.ToPageSchema, {
				is: { case: 'laneEnded', value: create(pb.LaneEndedSchema) },
			});
			break;
		case 'ended':
			proto = create(pb.ToPageSchema, {
				is: { case: 'ended', value: toRelayEndedProto(msg.ended) },
			});
			break;
	}
	return checkMaxEncoded(toBinary(pb.ToPageSchema, proto));
}
