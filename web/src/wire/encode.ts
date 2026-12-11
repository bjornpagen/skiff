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
	encodeScrollMovePhase,
	encodeScrollStop,
	encodeStreamWish,
	encodeTabletButton,
	encodeTabletGesture,
	encodeTabletTool,
	encodeTold,
} from './enums.ts';
import { MAX_MESSAGE, ProtocolError } from './errors.ts';
import type {
	Answer,
	AudioPacket,
	AudioStatus,
	ButtonChange,
	ContinuousScroll,
	Cursor,
	CursorImage,
	Deliver,
	DisplayWish,
	Down,
	Ended,
	Frame,
	FromPage,
	Holds,
	Key,
	KeyboardEnter,
	LaneOpening,
	Open,
	OpenTarget,
	Opening,
	Point,
	PointerEvent,
	RelayEnded,
	Representation,
	Scroll,
	Selection,
	SurfaceAction,
	SurfaceShow,
	TabletButtonChange,
	TabletFrame,
	TabletPose,
	TabletProximityIn,
	TabletUpdate,
	TextCommit,
	TextDelete,
	ToPage,
	Took,
	Up,
	WatchState,
} from './types.ts';
import {
	assertUint32,
	validateAudioPacket,
	validateContinuousScroll,
	validateCursorImage,
	validateDeliver,
	validateDetail,
	validateDisplayWish,
	validateFrame,
	validateKeyboardEnter,
	validateLaneOpening,
	validateOpen,
	validateOpenTarget,
	validatePng,
	validatePoint,
	validatePointerEvent,
	validateRepresentation,
	validateScroll,
	validateSelection,
	validateStatsJson,
	validateSurfaceShow,
	validateTabletPose,
	validateTabletProximityIn,
	validateTabletUpdate,
	validateTextCommit,
	validateTextDelete,
	validateUrl,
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

function toUrlProto(raw: string): pb.Url {
	validateUrl(raw);
	return create(pb.UrlSchema, { raw });
}

function toSurfaceShowProto(v: SurfaceShow): pb.SurfaceShow {
	validateSurfaceShow(v);
	return create(pb.SurfaceShowSchema, {
		url: toUrlProto(v.url),
		...(v.target !== undefined ? { target: v.target } : {}),
		...(v.origin !== undefined ? { origin: v.origin } : {}),
	});
}

function toSurfaceActionProto(v: SurfaceAction): pb.SurfaceAction {
	switch (v.is) {
		case 'show':
			return create(pb.SurfaceActionSchema, {
				is: { case: 'show', value: toSurfaceShowProto(v.show) },
			});
		case 'dismiss':
			return create(pb.SurfaceActionSchema, {
				is: { case: 'dismiss', value: create(pb.SurfaceDismissSchema) },
			});
	}
}

function toOpenTargetProto(v: OpenTarget): pb.OpenTarget {
	validateOpenTarget(v);
	switch (v.kind) {
		case 'external':
			return create(pb.OpenTargetSchema, {
				kind: { case: 'external', value: toUrlProto(v.url) },
			});
		case 'surface':
			return create(pb.OpenTargetSchema, {
				kind: { case: 'surface', value: toSurfaceActionProto(v.action) },
			});
	}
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

function toAudioStatusProto(v: AudioStatus): pb.AudioStatus {
	switch (v.kind) {
		case 'off':
			return create(pb.AudioStatusSchema, {
				is: { case: 'off', value: create(pb.AudioInactiveSchema) },
			});
		case 'active':
			return create(pb.AudioStatusSchema, {
				is: { case: 'active', value: create(pb.AudioActiveSchema) },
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

function toContinuousScrollProto(v: ContinuousScroll): pb.ContinuousScroll {
	validateContinuousScroll(v);
	switch (v.is) {
		case 'move':
			return create(pb.ContinuousScrollSchema, {
				is: {
					case: 'move',
					value: create(
						pb.ScrollMoveSchema,
						v.phase !== undefined
							? {
									dx: v.dx,
									dy: v.dy,
									phase: encodeScrollMovePhase(v.phase),
								}
							: { dx: v.dx, dy: v.dy }
					),
				},
			});
		case 'stop':
			return create(pb.ContinuousScrollSchema, {
				is: { case: 'stop', value: encodeScrollStop(v.stop) },
			});
	}
}

function toScrollProto(v: Scroll): pb.Scroll {
	validateScroll(v);
	if (v.kind === 'continuous') {
		return create(pb.ScrollSchema, {
			kind: {
				case: 'continuous',
				value: toContinuousScrollProto(v.continuous),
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

function toPointerEventProto(v: PointerEvent): pb.PointerEvent {
	validatePointerEvent(v);
	switch (v.is) {
		case 'move':
			return create(pb.PointerEventSchema, {
				is: {
					case: 'move',
					value: create(pb.PointerMoveSchema, {
						at: toPointProto(v.at),
						buttons: v.buttons.map(toButtonChangeProto),
						...(v.scroll !== undefined
							? { scroll: toScrollProto(v.scroll) }
							: {}),
					}),
				},
			});
		case 'buttons':
			return create(pb.PointerEventSchema, {
				is: {
					case: 'buttons',
					value: create(pb.PointerButtonsSchema, {
						buttons: v.buttons.map(toButtonChangeProto),
						...(v.scroll !== undefined
							? { scroll: toScrollProto(v.scroll) }
							: {}),
					}),
				},
			});
		case 'scroll':
			return create(pb.PointerEventSchema, {
				is: { case: 'scroll', value: toScrollProto(v.scroll) },
			});
	}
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
	switch (v.is) {
		case 'before':
			return create(pb.TextDeleteSchema, {
				is: { case: 'before', value: v.count },
			});
		case 'after':
			return create(pb.TextDeleteSchema, {
				is: { case: 'after', value: v.count },
			});
		case 'both':
			return create(pb.TextDeleteSchema, {
				is: {
					case: 'both',
					value: create(pb.TextDeleteRangeSchema, {
						before: v.before,
						after: v.after,
					}),
				},
			});
	}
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

function toWatchStateProto(v: WatchState): pb.WatchState {
	switch (v.is) {
		case 'off':
			return create(pb.WatchStateSchema, {
				is: { case: 'off', value: create(pb.UnwatchedSchema) },
			});
		case 'watching':
			return create(pb.WatchStateSchema, {
				is: { case: 'watching', value: toHoldsProto(v.holds) },
			});
	}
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

function toTabletPoseProto(v: TabletPose): pb.TabletPose {
	validateTabletPose(v);
	switch (v.state) {
		case 'hover':
			return create(pb.TabletPoseSchema, {
				state: {
					case: 'hover',
					value: create(pb.HoverPoseSchema, {
						at: toPointProto(v.at),
						distance: v.distance,
						tiltX256: v.tiltX256,
						tiltY256: v.tiltY256,
						rotation256: v.rotation256,
						dtUs: v.dtUs,
					}),
				},
			});
		case 'contact':
			return create(pb.TabletPoseSchema, {
				state: {
					case: 'contact',
					value: create(pb.ContactPoseSchema, {
						at: toPointProto(v.at),
						pressure: v.pressure,
						tiltX256: v.tiltX256,
						tiltY256: v.tiltY256,
						rotation256: v.rotation256,
						dtUs: v.dtUs,
					}),
				},
			});
	}
}

function toTabletProximityInProto(v: TabletProximityIn): pb.TabletProximityIn {
	validateTabletProximityIn(v);
	return create(pb.TabletProximityInSchema, {
		tool: encodeTabletTool(v.tool),
		pose: toTabletPoseProto(v.pose),
	});
}

function toTabletUpdateProto(v: TabletUpdate): pb.TabletUpdate {
	validateTabletUpdate(v);
	switch (v.is) {
		case 'poses':
			return create(pb.TabletUpdateSchema, {
				is: {
					case: 'poses',
					value: create(pb.TabletPosesSchema, {
						poses: v.poses.map(toTabletPoseProto),
						buttons: v.buttons.map(toTabletButtonChangeProto),
					}),
				},
			});
		case 'buttons':
			return create(pb.TabletUpdateSchema, {
				is: {
					case: 'buttons',
					value: create(pb.TabletButtonsSchema, {
						buttons: v.buttons.map(toTabletButtonChangeProto),
					}),
				},
			});
	}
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
		case 'update':
			return create(pb.TabletFrameSchema, {
				event: {
					case: 'update',
					value: toTabletUpdateProto(v.update),
				},
			});
		case 'proximityOut':
			return create(pb.TabletFrameSchema, {
				event: {
					case: 'proximityOut',
					value: create(pb.TabletProximityOutSchema),
				},
			});
		case 'gesture':
			return create(pb.TabletFrameSchema, {
				event: {
					case: 'gesture',
					value: encodeTabletGesture(v.gesture),
				},
			});
	}
}

function toDeliverProto(v: Deliver): pb.Deliver {
	validateDeliver(v);
	const target = v.target !== undefined ? { target: v.target } : {};
	switch (v.payload.kind) {
		case 'text':
			return create(pb.DeliverSchema, {
				payload: { case: 'text', value: v.payload.text },
				submit: v.submit,
				...target,
			});
		case 'png':
			return create(pb.DeliverSchema, {
				payload: { case: 'png', value: v.payload.png },
				submit: v.submit,
				...target,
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
		case 'openTarget':
			return create(pb.DownSchema, {
				is: { case: 'openTarget', value: toOpenTargetProto(v.target) },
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
				is: { case: 'pointer', value: toPointerEventProto(v.pointer) },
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
				is: { case: 'watch', value: toWatchStateProto(v.watch) },
			});
		case 'took':
			return create(pb.UpSchema, {
				is: { case: 'took', value: toTookProto(v.took) },
			});
		case 'audio':
			return create(pb.UpSchema, {
				is: { case: 'audio', value: encodeStreamWish(v.audio) },
			});
		case 'mic':
			return create(pb.UpSchema, {
				is: { case: 'mic', value: encodeStreamWish(v.mic) },
			});
		case 'micPacket':
			return create(pb.UpSchema, {
				is: { case: 'micPacket', value: toAudioPacketProto(v.micPacket) },
			});
		case 'tablet':
			return create(pb.UpSchema, {
				is: { case: 'tablet', value: toTabletFrameProto(v.tablet) },
			});
		case 'deliver':
			return create(pb.UpSchema, {
				is: { case: 'deliver', value: toDeliverProto(v.deliver) },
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
				is: { case: 'open', value: toOpenTargetProto(v.target) },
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
