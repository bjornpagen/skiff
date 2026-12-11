// Strict protobuf-to-domain decoding for all 8 top-level messages in proto/skiff.proto.

import * as pb from '../gen/skiff_pb.js';
import {
	decodeAudioChannels,
	decodeButton,
	decodeButtonState,
	decodeCoding,
	decodeKeyState,
	decodeKeyUsage,
	decodeLock,
	decodeScrollMovePhase,
	decodeScrollStop,
	decodeStreamWish,
	decodeTabletButton,
	decodeTabletGesture,
	decodeTabletTool,
	decodeTold,
} from './enums.ts';
import { ProtocolError } from './errors.ts';
import {
	checkUnknown,
	decodeProto,
	hasField,
	requireField,
} from './strict-wire.ts';
import type {
	Answer,
	AudioPacket,
	AudioStatus,
	ButtonChange,
	ContinuousScroll,
	Cursor,
	CursorImage,
	Deliver,
	DeliverPayload,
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
	validateAudioPacket,
	validateAudioSamples,
	validateCapability,
	validateCodec,
	validateContinuousScroll,
	validateCursorImage,
	validateDeliver,
	validateDetail,
	validateDisplayWish,
	validateFrame,
	validateKeyboardEnter,
	validateLaneOpening,
	validateMime,
	validateOpen,
	validatePng,
	validatePoint,
	validatePointerEvent,
	validateRepresentation,
	validateSchemaDigest,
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

function decodeUrlMsg(m: pb.Url): string {
	checkUnknown(m);
	requireField(pb.UrlSchema, m, 'raw', 'url.raw');
	return validateUrl(m.raw);
}

function decodeSurfaceShowMsg(m: pb.SurfaceShow): SurfaceShow {
	checkUnknown(m);
	if (m.url === undefined) {
		throw new ProtocolError('MISSING_REQUIRED', 'surface_show.url');
	}
	const url = decodeUrlMsg(m.url);
	const target = hasField(pb.SurfaceShowSchema, m, 'target')
		? m.target
		: undefined;
	const origin = hasField(pb.SurfaceShowSchema, m, 'origin')
		? m.origin
		: undefined;
	return validateSurfaceShow({
		url,
		...(target !== undefined ? { target } : {}),
		...(origin !== undefined ? { origin } : {}),
	});
}

function decodeSurfaceActionMsg(m: pb.SurfaceAction): SurfaceAction {
	checkUnknown(m);
	switch (m.is.case) {
		case 'show':
			return { is: 'show', show: decodeSurfaceShowMsg(m.is.value) };
		case 'dismiss':
			checkUnknown(m.is.value);
			return { is: 'dismiss' };
		case undefined:
			throw new ProtocolError('MISSING_ONEOF', 'surface_action.is');
	}
}

function decodeOpenTargetMsg(m: pb.OpenTarget): OpenTarget {
	checkUnknown(m);
	switch (m.kind.case) {
		case 'external':
			return { kind: 'external', url: decodeUrlMsg(m.kind.value) };
		case 'surface':
			return {
				kind: 'surface',
				action: decodeSurfaceActionMsg(m.kind.value),
			};
		case undefined:
			throw new ProtocolError('MISSING_ONEOF', 'open_target.kind');
	}
}

function decodeFailureMsg(m: pb.Failure): string {
	checkUnknown(m);
	requireField(pb.FailureSchema, m, 'detail', 'failure.detail');
	return validateDetail(m.detail, 'failure.detail');
}

function decodeOpenMsg(m: pb.Open): Open {
	checkUnknown(m);
	requireField(pb.OpenSchema, m, 'capability', 'open.capability');
	requireField(pb.OpenSchema, m, 'codec', 'open.codec');
	requireField(pb.OpenSchema, m, 'schema', 'open.schema');
	return validateOpen({
		capability: validateCapability(m.capability, 'open.capability'),
		codec: validateCodec(m.codec),
		schema: validateSchemaDigest(m.schema),
	});
}

function decodeCursorImageMsg(m: pb.CursorImage): CursorImage {
	checkUnknown(m);
	requireField(pb.CursorImageSchema, m, 'width', 'cursor_image.width');
	requireField(pb.CursorImageSchema, m, 'height', 'cursor_image.height');
	requireField(pb.CursorImageSchema, m, 'hotX', 'cursor_image.hot_x');
	requireField(pb.CursorImageSchema, m, 'hotY', 'cursor_image.hot_y');
	requireField(pb.CursorImageSchema, m, 'bgra', 'cursor_image.bgra');
	return validateCursorImage({
		width: m.width,
		height: m.height,
		hotX: m.hotX,
		hotY: m.hotY,
		bgra: m.bgra,
	});
}

function decodeCursorMsg(m: pb.Cursor): Cursor {
	checkUnknown(m);
	switch (m.is.case) {
		case 'hidden':
			checkUnknown(m.is.value);
			return { kind: 'hidden' };
		case 'image':
			return { kind: 'image', image: decodeCursorImageMsg(m.is.value) };
		case undefined:
			throw new ProtocolError('MISSING_ONEOF', 'cursor.is');
	}
}

function decodeRepresentationMsg(m: pb.Representation): Representation {
	checkUnknown(m);
	requireField(pb.RepresentationSchema, m, 'mime', 'representation.mime');
	const mime = validateMime(m.mime);
	switch (m.content.case) {
		case 'text':
			return validateRepresentation({
				kind: 'text',
				mime,
				text: m.content.value,
			});
		case 'data':
			return validateRepresentation({
				kind: 'bytes',
				mime,
				data: m.content.value,
			});
		case undefined:
			throw new ProtocolError('MISSING_ONEOF', 'representation.content');
	}
}

function decodeSelectionMsg(m: pb.Selection): Selection {
	checkUnknown(m);
	if (m.representations.length < 1 || m.representations.length > 32) {
		throw new ProtocolError('INVALID_LENGTH', 'selection.representations');
	}
	return validateSelection({
		representations: m.representations.map(decodeRepresentationMsg),
	});
}

function decodeEndedMsg(m: pb.Ended): Ended {
	checkUnknown(m);
	switch (m.why.case) {
		case 'displaced':
			checkUnknown(m.why.value);
			return { kind: 'displaced' };
		case 'refused':
			checkUnknown(m.why.value);
			requireField(pb.RefusedSchema, m.why.value, 'detail', 'refused.detail');
			return {
				kind: 'refused',
				detail: validateDetail(m.why.value.detail, 'refused.detail'),
			};
		case undefined:
			throw new ProtocolError('MISSING_ONEOF', 'ended.why');
	}
}

function decodeAudioPacketMsg(m: pb.AudioPacket): AudioPacket {
	checkUnknown(m);
	requireField(pb.AudioPacketSchema, m, 'ptsUs', 'audio_packet.pts_us');
	requireField(pb.AudioPacketSchema, m, 'samples', 'audio_packet.samples');
	requireField(pb.AudioPacketSchema, m, 'channels', 'audio_packet.channels');
	requireField(pb.AudioPacketSchema, m, 'opus', 'audio_packet.opus');
	return validateAudioPacket({
		ptsUs: m.ptsUs,
		samples: validateAudioSamples(m.samples),
		channels: decodeAudioChannels(m.channels),
		opus: m.opus,
	});
}

function decodeAudioStatusMsg(m: pb.AudioStatus): AudioStatus {
	checkUnknown(m);
	switch (m.is.case) {
		case 'off':
			checkUnknown(m.is.value);
			return { kind: 'off' };
		case 'active':
			checkUnknown(m.is.value);
			return { kind: 'active' };
		case 'unavailable':
			return { kind: 'unavailable', detail: decodeFailureMsg(m.is.value) };
		case undefined:
			throw new ProtocolError('MISSING_ONEOF', 'audio_status.is');
	}
}

function decodePointMsg(m: pb.Point): Point {
	checkUnknown(m);
	requireField(pb.PointSchema, m, 'x', 'point.x');
	requireField(pb.PointSchema, m, 'y', 'point.y');
	return validatePoint({ x: m.x, y: m.y });
}

function decodeButtonChangeMsg(m: pb.ButtonChange): ButtonChange {
	checkUnknown(m);
	requireField(pb.ButtonChangeSchema, m, 'button', 'button_change.button');
	requireField(pb.ButtonChangeSchema, m, 'state', 'button_change.state');
	return {
		button: decodeButton(m.button),
		state: decodeButtonState(m.state),
	};
}

function decodeContinuousScrollMsg(m: pb.ContinuousScroll): ContinuousScroll {
	checkUnknown(m);
	switch (m.is.case) {
		case 'move': {
			const mv = m.is.value;
			checkUnknown(mv);
			requireField(pb.ScrollMoveSchema, mv, 'dx', 'scroll_move.dx');
			requireField(pb.ScrollMoveSchema, mv, 'dy', 'scroll_move.dy');
			const phase = hasField(pb.ScrollMoveSchema, mv, 'phase')
				? decodeScrollMovePhase(mv.phase)
				: undefined;
			return validateContinuousScroll(
				phase !== undefined
					? { is: 'move', dx: mv.dx, dy: mv.dy, phase }
					: { is: 'move', dx: mv.dx, dy: mv.dy }
			);
		}
		case 'stop':
			return { is: 'stop', stop: decodeScrollStop(m.is.value) };
		case undefined:
			throw new ProtocolError('MISSING_ONEOF', 'continuous_scroll.is');
	}
}

function decodeScrollMsg(m: pb.Scroll): Scroll {
	checkUnknown(m);
	switch (m.kind.case) {
		case 'continuous':
			return {
				kind: 'continuous',
				continuous: decodeContinuousScrollMsg(m.kind.value),
			};
		case 'discrete': {
			const d = m.kind.value;
			checkUnknown(d);
			requireField(
				pb.DiscreteScrollSchema,
				d,
				'dx120',
				'discrete_scroll.dx_120'
			);
			requireField(
				pb.DiscreteScrollSchema,
				d,
				'dy120',
				'discrete_scroll.dy_120'
			);
			return validateScroll({
				kind: 'discrete',
				dx120: d.dx120,
				dy120: d.dy120,
			});
		}
		case undefined:
			throw new ProtocolError('MISSING_ONEOF', 'scroll.kind');
	}
}

function decodePointerEventMsg(m: pb.PointerEvent): PointerEvent {
	checkUnknown(m);
	switch (m.is.case) {
		case 'move': {
			const mv = m.is.value;
			checkUnknown(mv);
			if (mv.at === undefined) {
				throw new ProtocolError('MISSING_REQUIRED', 'pointer_move.at');
			}
			if (mv.buttons.length > 5) {
				throw new ProtocolError('INVALID_LENGTH', 'pointer_move.buttons');
			}
			const at = decodePointMsg(mv.at);
			const buttons = mv.buttons.map(decodeButtonChangeMsg);
			const scroll =
				mv.scroll !== undefined ? decodeScrollMsg(mv.scroll) : undefined;
			return validatePointerEvent({
				is: 'move',
				at,
				buttons,
				...(scroll !== undefined ? { scroll } : {}),
			});
		}
		case 'buttons': {
			const bs = m.is.value;
			checkUnknown(bs);
			if (bs.buttons.length < 1 || bs.buttons.length > 5) {
				throw new ProtocolError('INVALID_LENGTH', 'pointer_buttons.buttons');
			}
			const buttons = bs.buttons.map(decodeButtonChangeMsg);
			const scroll =
				bs.scroll !== undefined ? decodeScrollMsg(bs.scroll) : undefined;
			return validatePointerEvent({
				is: 'buttons',
				buttons,
				...(scroll !== undefined ? { scroll } : {}),
			});
		}
		case 'scroll':
			return { is: 'scroll', scroll: decodeScrollMsg(m.is.value) };
		case undefined:
			throw new ProtocolError('MISSING_ONEOF', 'pointer_event.is');
	}
}

function decodeKeyboardEnterMsg(m: pb.KeyboardEnter): KeyboardEnter {
	checkUnknown(m);
	return validateKeyboardEnter({
		pressed: m.pressed.map(decodeKeyUsage),
		locked: m.locked.map(decodeLock),
	});
}

function decodeKeyMsg(m: pb.Key): Key {
	checkUnknown(m);
	requireField(pb.KeySchema, m, 'usage', 'key.usage');
	requireField(pb.KeySchema, m, 'state', 'key.state');
	return { usage: decodeKeyUsage(m.usage), state: decodeKeyState(m.state) };
}

function decodeTextCommitMsg(m: pb.TextCommit): TextCommit {
	checkUnknown(m);
	requireField(pb.TextCommitSchema, m, 'text', 'text_commit.text');
	return validateTextCommit({ text: m.text });
}

function decodeTextDeleteMsg(m: pb.TextDelete): TextDelete {
	checkUnknown(m);
	switch (m.is.case) {
		case 'before':
			return validateTextDelete({ is: 'before', count: m.is.value });
		case 'after':
			return validateTextDelete({ is: 'after', count: m.is.value });
		case 'both': {
			const b = m.is.value;
			checkUnknown(b);
			requireField(
				pb.TextDeleteRangeSchema,
				b,
				'before',
				'text_delete_range.before'
			);
			requireField(
				pb.TextDeleteRangeSchema,
				b,
				'after',
				'text_delete_range.after'
			);
			return validateTextDelete({
				is: 'both',
				before: b.before,
				after: b.after,
			});
		}
		case undefined:
			throw new ProtocolError('MISSING_ONEOF', 'text_delete.is');
	}
}

function decodeDisplayWishMsg(m: pb.DisplayWish): DisplayWish {
	checkUnknown(m);
	requireField(pb.DisplayWishSchema, m, 'width', 'display_wish.width');
	requireField(pb.DisplayWishSchema, m, 'height', 'display_wish.height');
	requireField(pb.DisplayWishSchema, m, 'scale120', 'display_wish.scale_120');
	return validateDisplayWish({
		width: m.width,
		height: m.height,
		scale120: m.scale120,
	});
}

function decodeHoldsMsg(m: pb.Holds): Holds {
	checkUnknown(m);
	switch (m.is.case) {
		case 'nothing':
			checkUnknown(m.is.value);
			return { kind: 'nothing' };
		case 'through':
			return { kind: 'through', version: m.is.value };
		case undefined:
			throw new ProtocolError('MISSING_ONEOF', 'holds.is');
	}
}

function decodeWatchStateMsg(m: pb.WatchState): WatchState {
	checkUnknown(m);
	switch (m.is.case) {
		case 'off':
			checkUnknown(m.is.value);
			return { is: 'off' };
		case 'watching':
			return { is: 'watching', holds: decodeHoldsMsg(m.is.value) };
		case undefined:
			throw new ProtocolError('MISSING_ONEOF', 'watch_state.is');
	}
}

function decodeTookMsg(m: pb.Took): Took {
	checkUnknown(m);
	requireField(pb.TookSchema, m, 'version', 'took.version');
	return { version: m.version };
}

function decodeTabletButtonChangeMsg(
	m: pb.TabletButtonChange
): TabletButtonChange {
	checkUnknown(m);
	requireField(
		pb.TabletButtonChangeSchema,
		m,
		'button',
		'tablet_button_change.button'
	);
	requireField(
		pb.TabletButtonChangeSchema,
		m,
		'state',
		'tablet_button_change.state'
	);
	return {
		button: decodeTabletButton(m.button),
		state: decodeButtonState(m.state),
	};
}

function decodeTabletPoseMsg(m: pb.TabletPose): TabletPose {
	checkUnknown(m);
	switch (m.state.case) {
		case 'hover': {
			const h = m.state.value;
			checkUnknown(h);
			if (h.at === undefined) {
				throw new ProtocolError('MISSING_REQUIRED', 'hover_pose.at');
			}
			requireField(pb.HoverPoseSchema, h, 'distance', 'hover_pose.distance');
			requireField(pb.HoverPoseSchema, h, 'tiltX256', 'hover_pose.tilt_x_256');
			requireField(pb.HoverPoseSchema, h, 'tiltY256', 'hover_pose.tilt_y_256');
			requireField(
				pb.HoverPoseSchema,
				h,
				'rotation256',
				'hover_pose.rotation_256'
			);
			requireField(pb.HoverPoseSchema, h, 'dtUs', 'hover_pose.dt_us');
			return validateTabletPose({
				state: 'hover',
				at: decodePointMsg(h.at),
				distance: h.distance,
				tiltX256: h.tiltX256,
				tiltY256: h.tiltY256,
				rotation256: h.rotation256,
				dtUs: h.dtUs,
			});
		}
		case 'contact': {
			const c = m.state.value;
			checkUnknown(c);
			if (c.at === undefined) {
				throw new ProtocolError('MISSING_REQUIRED', 'contact_pose.at');
			}
			requireField(
				pb.ContactPoseSchema,
				c,
				'pressure',
				'contact_pose.pressure'
			);
			requireField(
				pb.ContactPoseSchema,
				c,
				'tiltX256',
				'contact_pose.tilt_x_256'
			);
			requireField(
				pb.ContactPoseSchema,
				c,
				'tiltY256',
				'contact_pose.tilt_y_256'
			);
			requireField(
				pb.ContactPoseSchema,
				c,
				'rotation256',
				'contact_pose.rotation_256'
			);
			requireField(pb.ContactPoseSchema, c, 'dtUs', 'contact_pose.dt_us');
			return validateTabletPose({
				state: 'contact',
				at: decodePointMsg(c.at),
				pressure: c.pressure,
				tiltX256: c.tiltX256,
				tiltY256: c.tiltY256,
				rotation256: c.rotation256,
				dtUs: c.dtUs,
			});
		}
		case undefined:
			throw new ProtocolError('MISSING_ONEOF', 'tablet_pose.state');
	}
}

function decodeTabletProximityInMsg(
	m: pb.TabletProximityIn
): TabletProximityIn {
	checkUnknown(m);
	requireField(
		pb.TabletProximityInSchema,
		m,
		'tool',
		'tablet_proximity_in.tool'
	);
	if (m.pose === undefined) {
		throw new ProtocolError('MISSING_REQUIRED', 'tablet_proximity_in.pose');
	}
	return validateTabletProximityIn({
		tool: decodeTabletTool(m.tool),
		pose: decodeTabletPoseMsg(m.pose),
	});
}

function decodeTabletUpdateMsg(m: pb.TabletUpdate): TabletUpdate {
	checkUnknown(m);
	switch (m.is.case) {
		case 'poses': {
			const p = m.is.value;
			checkUnknown(p);
			if (p.poses.length < 1 || p.poses.length > 64) {
				throw new ProtocolError('INVALID_LENGTH', 'tablet_poses.poses');
			}
			if (p.buttons.length > 3) {
				throw new ProtocolError('INVALID_LENGTH', 'tablet_poses.buttons');
			}
			return validateTabletUpdate({
				is: 'poses',
				poses: p.poses.map(decodeTabletPoseMsg),
				buttons: p.buttons.map(decodeTabletButtonChangeMsg),
			});
		}
		case 'buttons': {
			const b = m.is.value;
			checkUnknown(b);
			if (b.buttons.length < 1 || b.buttons.length > 3) {
				throw new ProtocolError('INVALID_LENGTH', 'tablet_buttons.buttons');
			}
			return validateTabletUpdate({
				is: 'buttons',
				buttons: b.buttons.map(decodeTabletButtonChangeMsg),
			});
		}
		case undefined:
			throw new ProtocolError('MISSING_ONEOF', 'tablet_update.is');
	}
}

function decodeTabletFrameMsg(m: pb.TabletFrame): TabletFrame {
	checkUnknown(m);
	switch (m.event.case) {
		case 'proximityIn':
			return {
				kind: 'proximityIn',
				proximityIn: decodeTabletProximityInMsg(m.event.value),
			};
		case 'update':
			return {
				kind: 'update',
				update: decodeTabletUpdateMsg(m.event.value),
			};
		case 'proximityOut':
			checkUnknown(m.event.value);
			return { kind: 'proximityOut' };
		case 'gesture':
			return {
				kind: 'gesture',
				gesture: decodeTabletGesture(m.event.value),
			};
		case undefined:
			throw new ProtocolError('MISSING_ONEOF', 'tablet_frame.event');
	}
}

function decodeDeliverMsg(m: pb.Deliver): Deliver {
	checkUnknown(m);
	let payload: DeliverPayload;
	switch (m.payload.case) {
		case 'text':
			payload = { kind: 'text', text: m.payload.value };
			break;
		case 'png':
			payload = { kind: 'png', png: m.payload.value };
			break;
		case undefined:
			throw new ProtocolError('MISSING_ONEOF', 'deliver.payload');
	}
	requireField(pb.DeliverSchema, m, 'submit', 'deliver.submit');
	const target = hasField(pb.DeliverSchema, m, 'target') ? m.target : undefined;
	return validateDeliver({
		payload,
		submit: m.submit,
		...(target !== undefined ? { target } : {}),
	});
}

function decodeRelayEndedMsg(m: pb.RelayEnded): RelayEnded {
	checkUnknown(m);
	switch (m.why.case) {
		case 'noDoor':
			checkUnknown(m.why.value);
			return { kind: 'noDoor' };
		case 'ssh':
			return { kind: 'ssh', detail: decodeFailureMsg(m.why.value) };
		case 'controlEnded':
			return { kind: 'controlEnded', detail: decodeFailureMsg(m.why.value) };
		case 'laneRefused':
			return { kind: 'laneRefused', detail: decodeFailureMsg(m.why.value) };
		case 'malformed':
			return { kind: 'malformed', detail: decodeFailureMsg(m.why.value) };
		case undefined:
			throw new ProtocolError('MISSING_ONEOF', 'relay_ended.why');
	}
}

function decodeOpeningMsg(m: pb.Opening): Opening {
	checkUnknown(m);
	switch (m.is.case) {
		case 'join':
			checkUnknown(m.is.value);
			return { kind: 'join' };
		case 'stats':
			checkUnknown(m.is.value);
			return { kind: 'stats' };
		case 'screenshot':
			checkUnknown(m.is.value);
			return { kind: 'screenshot' };
		case 'open':
			return { kind: 'open', target: decodeOpenTargetMsg(m.is.value) };
		case undefined:
			throw new ProtocolError('MISSING_ONEOF', 'opening.is');
	}
}

function decodeAnswerMsg(m: pb.Answer): Answer {
	checkUnknown(m);
	switch (m.is.case) {
		case 'statsJson':
			return { kind: 'statsJson', statsJson: validateStatsJson(m.is.value) };
		case 'png':
			return { kind: 'png', png: validatePng(m.is.value) };
		case 'told':
			return { kind: 'told', told: decodeTold(m.is.value) };
		case 'failed':
			return { kind: 'failed', detail: decodeFailureMsg(m.is.value) };
		case undefined:
			throw new ProtocolError('MISSING_ONEOF', 'answer.is');
	}
}

function decodeDownMsg(m: pb.Down): Down {
	checkUnknown(m);
	switch (m.is.case) {
		case 'open':
			return { kind: 'open', open: decodeOpenMsg(m.is.value) };
		case 'laneAttached':
			checkUnknown(m.is.value);
			return { kind: 'laneAttached' };
		case 'cursor':
			return { kind: 'cursor', cursor: decodeCursorMsg(m.is.value) };
		case 'selection':
			return { kind: 'selection', selection: decodeSelectionMsg(m.is.value) };
		case 'openTarget':
			return { kind: 'openTarget', target: decodeOpenTargetMsg(m.is.value) };
		case 'ended':
			return { kind: 'ended', ended: decodeEndedMsg(m.is.value) };
		case 'audio':
			return { kind: 'audio', audio: decodeAudioPacketMsg(m.is.value) };
		case 'audioStatus':
			return { kind: 'audioStatus', status: decodeAudioStatusMsg(m.is.value) };
		case 'micStatus':
			return { kind: 'micStatus', status: decodeAudioStatusMsg(m.is.value) };
		case undefined:
			throw new ProtocolError('MISSING_ONEOF', 'down.is');
	}
}

function decodeUpMsg(m: pb.Up): Up {
	checkUnknown(m);
	switch (m.is.case) {
		case 'pointer':
			return { kind: 'pointer', pointer: decodePointerEventMsg(m.is.value) };
		case 'keyboardEnter':
			return {
				kind: 'keyboardEnter',
				keyboardEnter: decodeKeyboardEnterMsg(m.is.value),
			};
		case 'key':
			return { kind: 'key', key: decodeKeyMsg(m.is.value) };
		case 'leave':
			checkUnknown(m.is.value);
			return { kind: 'leave' };
		case 'textCommit':
			return {
				kind: 'textCommit',
				textCommit: decodeTextCommitMsg(m.is.value),
			};
		case 'textDelete':
			return {
				kind: 'textDelete',
				textDelete: decodeTextDeleteMsg(m.is.value),
			};
		case 'selection':
			return { kind: 'selection', selection: decodeSelectionMsg(m.is.value) };
		case 'display':
			return { kind: 'display', display: decodeDisplayWishMsg(m.is.value) };
		case 'watch':
			return { kind: 'watch', watch: decodeWatchStateMsg(m.is.value) };
		case 'took':
			return { kind: 'took', took: decodeTookMsg(m.is.value) };
		case 'audio':
			return { kind: 'audio', audio: decodeStreamWish(m.is.value) };
		case 'mic':
			return { kind: 'mic', mic: decodeStreamWish(m.is.value) };
		case 'micPacket':
			return {
				kind: 'micPacket',
				micPacket: decodeAudioPacketMsg(m.is.value),
			};
		case 'tablet':
			return {
				kind: 'tablet',
				tablet: decodeTabletFrameMsg(m.is.value),
			};
		case 'deliver':
			return {
				kind: 'deliver',
				deliver: decodeDeliverMsg(m.is.value),
			};
		case undefined:
			throw new ProtocolError('MISSING_ONEOF', 'up.is');
	}
}

function decodeLaneOpeningMsg(m: pb.LaneOpening): LaneOpening {
	checkUnknown(m);
	requireField(
		pb.LaneOpeningSchema,
		m,
		'capability',
		'lane_opening.capability'
	);
	if (m.holds === undefined) {
		throw new ProtocolError('MISSING_REQUIRED', 'lane_opening.holds');
	}
	return validateLaneOpening({
		capability: validateCapability(m.capability, 'lane_opening.capability'),
		holds: decodeHoldsMsg(m.holds),
	});
}

function decodeFrameMsg(m: pb.Frame): Frame {
	checkUnknown(m);
	requireField(pb.FrameSchema, m, 'version', 'frame.version');
	requireField(pb.FrameSchema, m, 'coding', 'frame.coding');
	requireField(pb.FrameSchema, m, 'pipeUs', 'frame.pipe_us');
	requireField(pb.FrameSchema, m, 'av1', 'frame.av1');
	return validateFrame({
		version: m.version,
		coding: decodeCoding(m.coding),
		pipeUs: m.pipeUs,
		av1: m.av1,
	});
}

export function decodeOpening(bytes: Uint8Array): Opening {
	return decodeOpeningMsg(decodeProto(pb.OpeningSchema, bytes));
}

export function decodeAnswer(bytes: Uint8Array): Answer {
	return decodeAnswerMsg(decodeProto(pb.AnswerSchema, bytes));
}

export function decodeDown(bytes: Uint8Array): Down {
	return decodeDownMsg(decodeProto(pb.DownSchema, bytes));
}

export function decodeUp(bytes: Uint8Array): Up {
	return decodeUpMsg(decodeProto(pb.UpSchema, bytes));
}

export function decodeLaneOpening(bytes: Uint8Array): LaneOpening {
	return decodeLaneOpeningMsg(decodeProto(pb.LaneOpeningSchema, bytes));
}

export function decodeFrame(bytes: Uint8Array): Frame {
	return decodeFrameMsg(decodeProto(pb.FrameSchema, bytes));
}

export function decodeFromPage(bytes: Uint8Array): FromPage {
	const m = decodeProto(pb.FromPageSchema, bytes);
	checkUnknown(m);
	switch (m.is.case) {
		case 'up':
			return { kind: 'up', up: decodeUpMsg(m.is.value) };
		case 'openLane':
			return { kind: 'openLane', openLane: decodeLaneOpeningMsg(m.is.value) };
		case undefined:
			throw new ProtocolError('MISSING_ONEOF', 'from_page.is');
	}
}

export function decodeToPage(bytes: Uint8Array): ToPage {
	const m = decodeProto(pb.ToPageSchema, bytes);
	checkUnknown(m);
	switch (m.is.case) {
		case 'down':
			return { kind: 'down', down: decodeDownMsg(m.is.value) };
		case 'frame':
			return { kind: 'frame', frame: decodeFrameMsg(m.is.value) };
		case 'laneEnded':
			checkUnknown(m.is.value);
			return { kind: 'laneEnded' };
		case 'ended':
			return { kind: 'ended', ended: decodeRelayEndedMsg(m.is.value) };
		case undefined:
			throw new ProtocolError('MISSING_ONEOF', 'to_page.is');
	}
}
