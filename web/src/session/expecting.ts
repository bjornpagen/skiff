// Video stream decoder expectation state: FirstKey | ResyncKey | Any(through).
// Separates initial lane startup (where a delta is a protocol fault) from mid-lane
// recovery after decoder loss (where in-flight deltas are discarded and acknowledged
// with Up.took so neither relay nor daemon deadlocks until the recovery keyframe arrives).

import type { Frame, Holds } from '../wire/index.ts';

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

export function decideFrame(
	expecting: Expecting,
	frame: Pick<Frame, 'coding'>
): FrameDecision {
	switch (expecting.kind) {
		case 'firstKey':
			return frame.coding === 'key' ? 'decode' : 'deltaBeforeKeyframe';
		case 'resyncKey':
			return frame.coding === 'key' ? 'decode' : 'discardAndTake';
		case 'any':
			return 'decode';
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
	switch (expecting.kind) {
		case 'firstKey':
		case 'resyncKey':
			return FIRST_KEY;
		case 'any':
			return expecting;
	}
}
