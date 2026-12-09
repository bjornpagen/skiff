// Pure state transitions for the viewer Session state machine.
// Zero I/O, zero clocks, zero timers: events in, next context + ordered actions out.

import type { AudioWish, Down, Frame, Up } from '../wire/index.ts';
import {
	FIRST_KEY,
	afterDecoded,
	afterDecoderLost,
	afterFreshLane,
	decideFrame,
	holdsOf,
} from './expecting.ts';
import {
	bytesEqual,
	type End,
	type LaneState,
	type SessionAction,
	type SessionContext,
	type SessionEvent,
	type SessionState,
} from './state.ts';

export interface StepResult {
	readonly next: SessionContext;
	readonly actions: readonly SessionAction[];
}

type KeyedState = Extract<SessionState, { readonly kind: 'keyed' }>;

function endWith(
	ctx: SessionContext,
	end: End,
	prior: readonly SessionAction[] = []
): StepResult {
	return {
		next: { ...ctx, state: { kind: 'ended', end } },
		actions: [...prior, { kind: 'end', end }],
	};
}

function keep(
	ctx: SessionContext,
	actions: readonly SessionAction[] = []
): StepResult {
	return { next: ctx, actions };
}

function initialWatchUp(wantsVideo: boolean): Up {
	return wantsVideo
		? { kind: 'watch', watch: { holds: { kind: 'nothing' } } }
		: { kind: 'unwatch' };
}

function handleDownUnkeyed(
	ctx: SessionContext,
	lane: 'asking' | 'connected',
	down: Down
): StepResult {
	switch (down.kind) {
		case 'open': {
			if (!bytesEqual(down.open.schema, ctx.expectedSchema)) {
				return endWith(ctx, { kind: 'mismatch' });
			}
			const actions: SessionAction[] = [
				{ kind: 'open', open: down.open },
				{ kind: 'send', up: initialWatchUp(ctx.wantsVideo) },
				{ kind: 'send', up: { kind: 'audio', audio: ctx.wantsAudio } },
			];
			let nextLane: LaneState;
			if (lane === 'connected') {
				nextLane = { kind: 'free', standing: 'unconfirmed' };
				actions.push({
					kind: 'attachLane',
					opening: {
						capability: down.open.capability,
						holds: { kind: 'nothing' },
					},
				});
			} else {
				nextLane = { kind: 'opening' };
			}
			return {
				next: {
					...ctx,
					state: {
						kind: 'keyed',
						capability: down.open.capability,
						codec: down.open.codec,
						expecting: FIRST_KEY,
						lane: nextLane,
					},
				},
				actions,
			};
		}
		case 'ended':
			return endWith(
				ctx,
				down.ended.kind === 'displaced'
					? { kind: 'displaced' }
					: { kind: 'refused', detail: down.ended.detail }
			);
		case 'laneAttached':
		case 'cursor':
		case 'selection':
		case 'link':
		case 'audio':
		case 'audioStatus':
		case 'micStatus':
			return endWith(ctx, {
				kind: 'unexpectedMessage',
				detail: `received Down.${down.kind} before Open`,
			});
	}
}

function confirmLane(lane: LaneState): LaneState | undefined {
	switch (lane.kind) {
		case 'free':
			return lane.standing === 'unconfirmed'
				? { kind: 'free', standing: 'attached' }
				: undefined;
		case 'held':
			return lane.standing === 'unconfirmed'
				? { kind: 'held', standing: 'attached', version: lane.version }
				: undefined;
		case 'opening':
		case 'drainingHeld':
			return undefined;
	}
}

function handleDownKeyed(
	ctx: SessionContext,
	state: KeyedState,
	down: Down
): StepResult {
	switch (down.kind) {
		case 'open':
			return endWith(ctx, { kind: 'secondOpen' });
		case 'laneAttached': {
			const confirmed = confirmLane(state.lane);
			if (confirmed === undefined) {
				return endWith(ctx, {
					kind: 'unexpectedMessage',
					detail: 'received unexpected LaneAttached',
				});
			}
			return keep({ ...ctx, state: { ...state, lane: confirmed } });
		}
		case 'cursor':
			return keep(ctx, [{ kind: 'cursor', cursor: down.cursor }]);
		case 'selection':
			return keep(ctx, [{ kind: 'selection', selection: down.selection }]);
		case 'link':
			return keep(ctx, [{ kind: 'link', url: down.url }]);
		case 'ended':
			return endWith(
				ctx,
				down.ended.kind === 'displaced'
					? { kind: 'displaced' }
					: { kind: 'refused', detail: down.ended.detail }
			);
		case 'audio':
			return ctx.wantsAudio === 'on'
				? keep(ctx, [{ kind: 'play', packet: down.audio }])
				: keep(ctx);
		case 'audioStatus':
			return keep(ctx, [{ kind: 'audioStatus', status: down.status }]);
		case 'micStatus':
			return keep(ctx, [{ kind: 'micStatus', status: down.status }]);
	}
}

function handleFrame(
	ctx: SessionContext,
	state: KeyedState,
	frame: Frame
): StepResult {
	switch (state.lane.kind) {
		case 'opening':
		case 'drainingHeld':
			return endWith(ctx, {
				kind: 'unexpectedMessage',
				detail: 'frame arrived while no lane is open',
			});
		case 'held':
			return endWith(ctx, {
				kind: 'unexpectedMessage',
				detail: 'frame arrived while previous frame is still decoding',
			});
		case 'free': {
			const decision = decideFrame(state.expecting, frame);
			switch (decision) {
				case 'deltaBeforeKeyframe':
					return endWith(ctx, { kind: 'deltaBeforeKeyframe' });
				case 'discardAndTake':
					return keep(ctx, [
						{
							kind: 'send',
							up: { kind: 'took', took: { version: frame.version } },
						},
					]);
				case 'decode':
					return {
						next: {
							...ctx,
							state: {
								...state,
								lane: {
									kind: 'held',
									standing: state.lane.standing,
									version: frame.version,
								},
							},
						},
						actions: [{ kind: 'decode', frame }],
					};
			}
		}
	}
}

function handleLaneConnected(ctx: SessionContext): StepResult {
	switch (ctx.state.kind) {
		case 'unkeyed':
			return ctx.state.lane === 'asking'
				? keep({ ...ctx, state: { kind: 'unkeyed', lane: 'connected' } })
				: keep(ctx);
		case 'keyed': {
			if (ctx.state.lane.kind !== 'opening') return keep(ctx);
			const holds = holdsOf(ctx.state.expecting);
			const nextExpecting = afterFreshLane(ctx.state.expecting);
			return {
				next: {
					...ctx,
					state: {
						...ctx.state,
						expecting: nextExpecting,
						lane: { kind: 'free', standing: 'unconfirmed' },
					},
				},
				actions: [
					{
						kind: 'attachLane',
						opening: { capability: ctx.state.capability, holds },
					},
				],
			};
		}
		case 'ended':
			return keep(ctx);
	}
}

function handleLaneEnded(
	ctx: SessionContext,
	state: KeyedState,
	detail: string
): StepResult {
	switch (state.lane.kind) {
		case 'free':
			if (state.lane.standing === 'unconfirmed') {
				return endWith(ctx, { kind: 'laneEndedBeforeAttached', detail });
			}
			return {
				next: { ...ctx, state: { ...state, lane: { kind: 'opening' } } },
				actions: [{ kind: 'connectLane' }],
			};
		case 'held':
			if (state.lane.standing === 'unconfirmed') {
				return endWith(ctx, { kind: 'laneEndedBeforeAttached', detail });
			}
			return keep({
				...ctx,
				state: {
					...state,
					lane: { kind: 'drainingHeld', version: state.lane.version },
				},
			});
		case 'opening':
		case 'drainingHeld':
			return keep(ctx);
	}
}

function handleDecoded(
	ctx: SessionContext,
	state: KeyedState,
	version: number
): StepResult {
	if (
		(state.lane.kind !== 'held' && state.lane.kind !== 'drainingHeld') ||
		state.lane.version !== version
	) {
		return keep(ctx);
	}
	const took: SessionAction = {
		kind: 'send',
		up: { kind: 'took', took: { version } },
	};
	const expecting = afterDecoded(version);
	if (state.lane.kind === 'held') {
		return {
			next: {
				...ctx,
				state: {
					...state,
					expecting,
					lane: { kind: 'free', standing: state.lane.standing },
				},
			},
			actions: [took],
		};
	}
	return {
		next: {
			...ctx,
			state: { ...state, expecting, lane: { kind: 'opening' } },
		},
		actions: [took, { kind: 'connectLane' }],
	};
}

function handleDecoderLost(
	ctx: SessionContext,
	state: KeyedState,
	version: number
): StepResult {
	if (
		(state.lane.kind !== 'held' && state.lane.kind !== 'drainingHeld') ||
		state.lane.version !== version
	) {
		return keep(ctx);
	}
	const actions: SessionAction[] = [
		{ kind: 'send', up: { kind: 'took', took: { version } } },
	];
	if (ctx.wantsVideo) {
		actions.push({
			kind: 'send',
			up: { kind: 'watch', watch: { holds: { kind: 'nothing' } } },
		});
	}
	const expecting = afterDecoderLost();
	if (state.lane.kind === 'held') {
		return {
			next: {
				...ctx,
				state: {
					...state,
					expecting,
					lane: { kind: 'free', standing: state.lane.standing },
				},
			},
			actions,
		};
	}
	actions.push({ kind: 'connectLane' });
	return {
		next: {
			...ctx,
			state: { ...state, expecting, lane: { kind: 'opening' } },
		},
		actions,
	};
}

function handleWantsVideo(ctx: SessionContext, on: boolean): StepResult {
	if (ctx.wantsVideo === on) return keep(ctx);
	const next = { ...ctx, wantsVideo: on };
	if (ctx.state.kind !== 'keyed') return keep(next);
	const up: Up = on
		? { kind: 'watch', watch: { holds: holdsOf(ctx.state.expecting) } }
		: { kind: 'unwatch' };
	return keep(next, [{ kind: 'send', up }]);
}

function handleWantsAudio(ctx: SessionContext, wish: AudioWish): StepResult {
	if (ctx.wantsAudio === wish) return keep(ctx);
	const next = { ...ctx, wantsAudio: wish };
	if (ctx.state.kind !== 'keyed') return keep(next);
	return keep(next, [{ kind: 'send', up: { kind: 'audio', audio: wish } }]);
}

export function stepSession(
	ctx: SessionContext,
	event: SessionEvent
): StepResult {
	if (ctx.state.kind === 'ended') return keep(ctx);

	switch (event.kind) {
		case 'down':
			return ctx.state.kind === 'unkeyed'
				? handleDownUnkeyed(ctx, ctx.state.lane, event.down)
				: handleDownKeyed(ctx, ctx.state, event.down);
		case 'relayEnded':
			return endWith(ctx, { kind: 'relay', ended: event.ended });
		case 'controlEnded':
			return endWith(ctx, { kind: 'controlEnded', detail: event.detail });
		case 'wireError':
			return endWith(ctx, {
				kind: 'wire',
				rule: event.rule,
				detail: event.detail,
			});
		case 'laneConnected':
			return handleLaneConnected(ctx);
		case 'laneRefused':
			if (
				(ctx.state.kind === 'unkeyed' && ctx.state.lane === 'asking') ||
				(ctx.state.kind === 'keyed' && ctx.state.lane.kind === 'opening')
			) {
				return endWith(ctx, { kind: 'laneRefused', detail: event.detail });
			}
			return keep(ctx);
		case 'laneUnattached':
			if (
				ctx.state.kind === 'keyed' &&
				(ctx.state.lane.kind === 'free' || ctx.state.lane.kind === 'held')
			) {
				return endWith(ctx, {
					kind: 'laneEndedBeforeAttached',
					detail: event.detail,
				});
			}
			return keep(ctx);
		case 'frame':
			return ctx.state.kind === 'keyed'
				? handleFrame(ctx, ctx.state, event.frame)
				: endWith(ctx, {
						kind: 'unexpectedMessage',
						detail: 'frame arrived before Open',
					});
		case 'laneEnded':
			return ctx.state.kind === 'keyed'
				? handleLaneEnded(ctx, ctx.state, event.detail)
				: keep(ctx);
		case 'decoded':
			return ctx.state.kind === 'keyed'
				? handleDecoded(ctx, ctx.state, event.version)
				: keep(ctx);
		case 'decoderLost':
			return ctx.state.kind === 'keyed'
				? handleDecoderLost(ctx, ctx.state, event.version)
				: keep(ctx);
		case 'decoderFailed':
			return endWith(ctx, { kind: 'decoderFailed', detail: event.detail });
		case 'say':
			return ctx.state.kind === 'keyed'
				? keep(ctx, [{ kind: 'send', up: event.up }])
				: keep(ctx);
		case 'wantsVideo':
			return handleWantsVideo(ctx, event.on);
		case 'wantsAudio':
			return handleWantsAudio(ctx, event.wish);
		case 'close':
			return endWith(ctx, { kind: 'closed' });
	}
}
