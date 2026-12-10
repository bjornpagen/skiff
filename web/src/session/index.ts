// Stateful wrapper around the pure viewer Session state machine.

import { SCHEMA_DIGEST } from '../wire/errors.ts';
import type { AudioWish } from '../wire/types.ts';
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
	type UnkeyedLane,
} from './state.ts';

export { stepSession, type StepResult } from './transitions.ts';

export interface SessionInit {
	readonly wantsVideo: boolean;
	readonly wantsAudio: AudioWish;
	readonly expectedSchema?: Uint8Array;
}

export class Session {
	#ctx: SessionContext;

	private constructor(ctx: SessionContext) {
		this.#ctx = ctx;
	}

	/** Starts a fresh session: asks for the lane stream immediately and waits for Open. */
	static begin(init: SessionInit): {
		readonly session: Session;
		readonly actions: readonly SessionAction[];
	} {
		const session = new Session({
			state: { kind: 'unkeyed', lane: 'asking' },
			wantsVideo: init.wantsVideo,
			wantsAudio: init.wantsAudio,
			expectedSchema: init.expectedSchema ?? SCHEMA_DIGEST,
		});
		return { session, actions: [{ kind: 'connectLane' }] };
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

	get wantsAudio(): AudioWish {
		return this.#ctx.wantsAudio;
	}

	handle(event: SessionEvent): readonly SessionAction[] {
		const { next, actions } = stepSession(this.#ctx, event);
		this.#ctx = next;
		return actions;
	}
}
