// Worker adapter for the Rust policy in src/viewer/core.rs. The policy only
// sees tags. Frame buffers, capabilities and diagnostic payloads stay here.
import {
	FIRST_KEY,
	RESYNC_KEY,
	expectationOf,
	holdsOf,
	type Expecting,
} from './expecting.ts';
import { Command, Effect, Expectation, Phase, Signal, step } from './policy.ts';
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

function phaseOf(state: SessionState): number {
	if (state.kind === 'unkeyed') return Phase.waiting;
	if (state.kind === 'ended') return Phase.ended;
	const lane = state.lane;
	switch (lane.kind) {
		case 'opening':
			return Phase.opening;
		case 'free':
			return lane.standing === 'attached' ? Phase.ready : Phase.unconfirmed;
		case 'held':
			return lane.standing === 'attached' ? Phase.busy : Phase.unconfirmedBusy;
		case 'drainingHeld':
			return Phase.draining;
	}
}

function laneOf(phase: number, version: number | undefined): LaneState {
	function requiredVersion(): number {
		if (version === undefined)
			throw new Error('missing held version in Skiff session policy');
		return version;
	}
	switch (phase) {
		case Phase.opening:
			return { kind: 'opening' };
		case Phase.unconfirmed:
			return { kind: 'free', standing: 'unconfirmed' };
		case Phase.ready:
			return { kind: 'free', standing: 'attached' };
		case Phase.unconfirmedBusy:
			return {
				kind: 'held',
				standing: 'unconfirmed',
				version: requiredVersion(),
			};
		case Phase.busy:
			return { kind: 'held', standing: 'attached', version: requiredVersion() };
		case Phase.draining:
			return { kind: 'drainingHeld', version: requiredVersion() };
		default:
			throw new Error('invalid lane in Skiff session policy');
	}
}

function signalOf(
	ctx: SessionContext,
	event: SessionEvent,
	held: number | undefined
): number {
	switch (event.kind) {
		case 'down': {
			const down = event.down;
			switch (down.kind) {
				case 'open':
					return bytesEqual(down.open.schema, ctx.expectedSchema)
						? Signal.open
						: Signal.wrongSchema;
				case 'ended':
					return Signal.endedByPeer;
				case 'laneAttached':
					return Signal.confirm;
				case 'cursor':
				case 'selection':
				case 'openTarget':
				case 'audio':
				case 'audioStatus':
				case 'micStatus':
					return Signal.down;
			}
		}
		case 'laneConnected':
			return Signal.connected;
		case 'laneEnded':
			return Signal.laneEnded;
		case 'laneUnattached':
			return Signal.unattached;
		case 'laneRefused':
			return Signal.refused;
		case 'frame':
			return event.frame.coding === 'key' ? Signal.key : Signal.delta;
		case 'decoded':
			return held === event.version ? Signal.decoded : Signal.stale;
		case 'decoderLost':
			return held === event.version ? Signal.lost : Signal.stale;
		case 'say':
			return Signal.say;
		case 'wantsVideo':
			return ctx.wantsVideo === event.on ? Signal.stale : Signal.videoChanged;
		case 'wantsAudio':
			return ctx.wantsAudio === event.wish ? Signal.stale : Signal.audioChanged;
		case 'relayEnded':
		case 'controlEnded':
		case 'wireError':
		case 'decoderFailed':
		case 'close':
			return Signal.stop;
	}
}

function endOf(effect: number, event: SessionEvent): End {
	switch (effect) {
		case Effect.mismatch:
			return { kind: 'mismatch' };
		case Effect.beforeOpen:
			return { kind: 'beforeOpen' };
		case Effect.duplicateOpen:
			return { kind: 'unexpectedOpen' };
		case Effect.badConfirmation:
			return { kind: 'unexpectedLaneAttached' };
		case Effect.earlyDelta:
			return { kind: 'deltaBeforeKeyframe' };
		case Effect.beforeLane:
			return { kind: 'unexpectedMessage', detail: 'frame arrived before Open' };
		case Effect.noLane:
			return {
				kind: 'unexpectedMessage',
				detail: 'frame arrived while no lane is open',
			};
		case Effect.overlap:
			return {
				kind: 'unexpectedMessage',
				detail: 'frame arrived while previous frame is still decoding',
			};
	}
	switch (event.kind) {
		case 'down':
			if (event.down.kind === 'ended')
				return event.down.ended.kind === 'displaced'
					? { kind: 'displaced' }
					: { kind: 'refused', detail: event.down.ended.detail };
			break;
		case 'close':
			return { kind: 'closed' };
		case 'relayEnded':
			return { kind: 'relay', ended: event.ended };
		case 'wireError':
			return { kind: 'wire', rule: event.rule, detail: event.detail };
		case 'laneEnded':
			return { kind: 'laneEndedBeforeAttached', detail: event.detail };
		case 'controlEnded':
		case 'laneRefused':
		case 'laneUnattached':
		case 'decoderFailed':
			return event;
		default:
			break;
	}
	throw new Error('invalid end in Skiff session policy');
}

function forward(
	event: SessionEvent,
	ctx: SessionContext
): readonly SessionAction[] {
	if (event.kind === 'say') return [{ kind: 'send', up: event.up }];
	if (event.kind === 'down') {
		const d = event.down;
		switch (d.kind) {
			case 'cursor':
			case 'selection':
			case 'openTarget':
			case 'audioStatus':
			case 'micStatus':
				return [d];
			case 'audio':
				return ctx.wantsAudio === 'on'
					? [{ kind: 'play', packet: d.audio }]
					: [];
			case 'open':
			case 'laneAttached':
			case 'ended':
				break;
		}
	}
	throw new Error('invalid payload in Skiff session policy');
}

export function stepSession(
	ctx: SessionContext,
	event: SessionEvent
): StepResult {
	const { state } = ctx;
	if (state.kind === 'ended') return { next: ctx, actions: [] };
	const prev = state.kind === 'keyed' ? state.expecting : FIRST_KEY;
	const lane = state.kind === 'keyed' ? state.lane : undefined;
	const held =
		lane?.kind === 'held' || lane?.kind === 'drainingHeld'
			? lane.version
			: undefined;
	const phase = phaseOf(state);
	const result = step(phase, expectationOf(prev), signalOf(ctx, event, held));
	const nextPhase = result & 15;
	const nextExpectation = (result >>> 4) & 15;
	const effect = (result >>> 8) & 255;
	if (nextPhase === Phase.ended) {
		const end = endOf(effect, event);
		return {
			next: { ...ctx, state: { kind: 'ended', end } },
			actions: [{ kind: 'end', end }],
		};
	}
	if (result >>> 16 === Command.forward)
		return { next: ctx, actions: forward(event, ctx) };
	if (effect === Effect.ignore && nextPhase === phase)
		return { next: ctx, actions: [] };

	let next = ctx;
	if (event.kind === 'wantsVideo') next = { ...ctx, wantsVideo: event.on };
	if (event.kind === 'wantsAudio') next = { ...ctx, wantsAudio: event.wish };
	const version = event.kind === 'frame' ? event.frame.version : held;
	let expecting: Expecting;
	if (nextExpectation === Expectation.through) {
		if (event.kind === 'decoded')
			expecting = { kind: 'any', through: event.version };
		else if (prev.kind === 'any') expecting = prev;
		else throw new Error('missing held version in Skiff session policy');
	} else
		expecting = nextExpectation === Expectation.first ? FIRST_KEY : RESYNC_KEY;
	if (
		nextPhase !== Phase.waiting &&
		(phase !== nextPhase || expecting !== prev)
	) {
		const open =
			state.kind === 'keyed'
				? state
				: event.kind === 'down' && event.down.kind === 'open'
					? event.down.open
					: undefined;
		if (!open) throw new Error('missing open in Skiff session policy');
		next = {
			...next,
			state: {
				kind: 'keyed',
				capability: open.capability,
				codec: open.codec,
				expecting,
				lane: laneOf(nextPhase, version),
			},
		};
	}
	const actions: SessionAction[] = [];
	for (let commands = result >>> 16; commands; commands >>>= 4) {
		const command = commands & 15;
		switch (command) {
			case Command.connect:
				actions.push({ kind: 'connectLane' });
				break;
			case Command.attach:
				if (state.kind !== 'keyed') throw new Error('missing lane opening');
				actions.push({
					kind: 'attachLane',
					opening: { capability: state.capability, holds: holdsOf(prev) },
				});
				break;
			case Command.decode:
				if (event.kind !== 'frame') throw new Error('missing frame');
				actions.push({ kind: 'decode', frame: event.frame });
				break;
			case Command.take:
				if (version === undefined)
					throw new Error('missing acknowledged version');
				actions.push({ kind: 'send', up: { kind: 'took', took: { version } } });
				break;
			case Command.watch:
			case Command.ifWatching:
				if (command === Command.ifWatching && !next.wantsVideo) break;
				actions.push({
					kind: 'send',
					up: {
						kind: 'watch',
						watch: next.wantsVideo
							? { is: 'watching', holds: holdsOf(expecting) }
							: { is: 'off' },
					},
				});
				break;
			case Command.audio:
			case Command.ifListening:
				if (command === Command.ifListening && next.wantsAudio !== 'on') break;
				actions.push({
					kind: 'send',
					up: { kind: 'audio', audio: next.wantsAudio },
				});
				break;
			case Command.opened:
				// Only native viewers have an opened callback.
				break;
			default:
				throw new Error('invalid command in Skiff session policy');
		}
	}
	return { next, actions };
}
