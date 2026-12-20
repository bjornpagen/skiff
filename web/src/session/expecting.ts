// Video stream decoder expectation state: FirstKey | ResyncKey | Any(through).
// Separates initial lane startup (where a delta is a protocol fault) from mid-lane
// recovery after decoder loss (where in-flight deltas are discarded and acknowledged
// with Up.took so neither relay nor daemon deadlocks until the recovery keyframe arrives).

import { Effect, Expectation, Phase, Signal, step } from './policy.ts';
import type { Frame, Holds } from '../wire/types.ts';

export type Expecting =
	| { readonly kind: 'firstKey' }
	| { readonly kind: 'resyncKey' }
	| { readonly kind: 'any'; readonly through: number };

export const FIRST_KEY: Expecting = { kind: 'firstKey' };
export const RESYNC_KEY: Expecting = { kind: 'resyncKey' };

export function holdsOf(expecting: Expecting): Holds {
	switch (expecting.kind) {
		case 'firstKey':
		case 'resyncKey':
			return { kind: 'nothing' };
		case 'any':
			return { kind: 'through', version: expecting.through };
	}
}

export type FrameDecision = 'decode' | 'discardAndTake' | 'deltaBeforeKeyframe';

export function expectationOf(expecting: Expecting): number {
	switch (expecting.kind) {
		case 'firstKey':
			return Expectation.first;
		case 'resyncKey':
			return Expectation.resync;
		case 'any':
			return Expectation.through;
	}
}

export function decideFrame(
	expecting: Expecting,
	frame: Pick<Frame, 'coding'>
): FrameDecision {
	const signal = frame.coding === 'key' ? Signal.key : Signal.delta;
	const effect =
		(step(Phase.ready, expectationOf(expecting), signal) >>> 8) & 255;
	switch (effect) {
		case Effect.decode:
			return 'decode';
		case Effect.take:
			return 'discardAndTake';
		case Effect.earlyDelta:
			return 'deltaBeforeKeyframe';
		default:
			throw new Error('invalid frame decision');
	}
}

export function afterDecoded(version: number): Expecting {
	return { kind: 'any', through: version };
}

export function afterDecoderLost(): Expecting {
	return RESYNC_KEY;
}

/** When a fresh lane opens, HoldsNothing guarantees the daemon starts with a keyframe. */
export function afterFreshLane(expecting: Expecting): Expecting {
	const word = step(Phase.opening, expectationOf(expecting), Signal.connected);
	return ((word >>> 4) & 15) === Expectation.first ? FIRST_KEY : expecting;
}
