// Stateful wrapper around the pure viewer Session state machine.

import { SCHEMA_DIGEST } from '../wire/errors.ts';
import type { StreamWish } from '../wire/types.ts';
import type {
	SessionAction,
	SessionContext,
	SessionEvent,
	SessionState,
} from './state.ts';
import { stepSession } from './transitions.ts';

export {
	FIRST_KEY,
	RESYNC_KEY,
	afterDecoded,
	afterDecoderLost,
	afterFreshLane,
	decideFrame,
	holdsOf,
	type Expecting,
	type FrameDecision,
} from './expecting.ts';

export {
	bytesEqual,
	codeOfEnd,
	describeEnd,
	describeRelayEnd,
	isTerminalEnd,
	type End,
	type LaneState,
	type SessionAction,
	type SessionContext,
	type SessionEvent,
	type SessionState,
	type Standing,
} from './state.ts';

export { stepSession, type StepResult } from './transitions.ts';

export interface SessionInit {
	readonly wantsVideo: boolean;
	readonly wantsAudio: StreamWish;
	readonly expectedSchema?: Uint8Array;
}

export class Session {
	#ctx: SessionContext;

	private constructor(ctx: SessionContext) {
		this.#ctx = ctx;
	}

	/** Starts a fresh session waiting for Down.open (no lane is opened before Open). */
	static begin(init: SessionInit): Session {
		return new Session({
			state: { kind: 'unkeyed' },
			wantsVideo: init.wantsVideo,
			wantsAudio: init.wantsAudio,
			expectedSchema: init.expectedSchema ?? SCHEMA_DIGEST,
		});
	}

	get state(): SessionState {
		return this.#ctx.state;
	}

	get ended(): boolean {
		return this.#ctx.state.kind === 'ended';
	}

	get wantsVideo(): boolean {
		return this.#ctx.wantsVideo;
	}

	get wantsAudio(): StreamWish {
		return this.#ctx.wantsAudio;
	}

	handle(event: SessionEvent): readonly SessionAction[] {
		const { next, actions } = stepSession(this.#ctx, event);
		this.#ctx = next;
		return actions;
	}
}
