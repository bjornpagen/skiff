// Browser WebCodecs VideoDecoder pipeline owned by the worker.
// Protocol sequencing (Open, FirstKey, ResyncKey, Holds, Took) lives solely in
// web/src/session/; Frames manages only the VideoDecoder instance lifecycle,
// reporting `lost(version)` on recoverable delta/context loss so Session requests
// a keyframe via Watch(HoldsNothing) without closing the lane, and `failed(why)`
// on unrecoverable codec/keyframe failures.

import type { Decoder } from './stats.ts';
import type { Coding } from './wire/index.ts';

export interface FrameMeta {
	readonly version: number;
	readonly coding: Coding;
}

/** Token identifying one session's async codec support check. */
export interface CodecCheck {
	readonly codec: string;
}

export interface World<D, P, B> {
	check(session: CodecCheck): void;
	decodes(codec: string): void;
	decodesNothing(): void;
	open(codec: string): D;
	decode(dec: D, coding: Coding, at: number, data: B): void;
	decoder(state: Decoder): void;
	close(dec: D): void;
	letGo(picture: P): void;
	present(picture: P, version: number, coding: Coding, since: number): void;
	/** Recoverable decoder loss on `version`: Session sends Took + Watch(HoldsNothing). */
	lost(version: number): void;
	/** Unrecoverable codec or decoder error: Session ends. */
	failed(why: string): void;
}

interface Opened<D> {
	readonly session: CodecCheck;
	readonly dec: D;
}

type Pipeline<D> =
	| { readonly s: 'none' }
	| { readonly s: 'ready'; readonly session: CodecCheck }
	| ({ readonly s: 'idle' } & Opened<D>)
	| ({
			readonly s: 'decoding';
			readonly version: number;
			readonly coding: Coding;
			readonly since: number;
	  } & Opened<D>);

const NONE: Pipeline<never> = { s: 'none' };

export class Frames<D, P, B> {
	readonly #world: World<D, P, B>;
	#state: Pipeline<D> = NONE;

	constructor(world: World<D, P, B>) {
		this.#world = world;
	}

	/** Starts a new session's decoder pipeline for `codec`. */
	openSession(codec: string): void {
		this.#shut(this.#state);
		const session: CodecCheck = { codec };
		this.#state = { s: 'ready', session };
		this.#world.check(session);
	}

	/** Async codec-support check reported `session.codec` unsupported. */
	unsupported(session: CodecCheck): void {
		if (this.#state.s === 'none' || this.#state.session !== session) return;
		this.#fail(this.#state, `this browser cannot decode ${session.codec}`);
	}

	/** Session ended or closed: tear down any open decoder. */
	closed(): void {
		this.#state = this.#shut(this.#state);
	}

	/** Decodes one frame authorized by Session. */
	decode(at: number, frame: FrameMeta, data: B): void {
		const s = this.#state;
		switch (s.s) {
			case 'none':
				this.#fail(s, 'frame given before session opened');
				return;
			case 'decoding':
				this.#fail(s, 'frame given while decoder already holds one');
				return;
			case 'ready':
				if (frame.coding === 'delta') {
					// Decoder was lost while idle; ask Session to resync from a keyframe.
					this.#world.lost(frame.version);
					return;
				}
				this.#openAndDecode(s.session, at, frame, data);
				return;
			case 'idle':
				this.#decodeOnOpen(s, at, frame, data);
				return;
		}
	}

	/** WebCodecs emitted a decoded picture from `dec`. */
	output(dec: D, picture: P): void {
		const s = this.#state;
		if (s.s !== 'decoding' || s.dec !== dec) {
			this.#world.letGo(picture);
			return;
		}
		this.#state = { s: 'idle', session: s.session, dec: s.dec };
		this.#world.decoder({ s: 'idle' });
		this.#world.present(picture, s.version, s.coding, s.since);
	}

	/** WebCodecs reported an asynchronous error on `dec` (which WebCodecs already closed). */
	error(dec: D, name: string, message: string): void {
		const s = this.#state;
		if (s.s !== 'idle' && s.s !== 'decoding') return;
		if (s.dec !== dec) return;
		const detail = `${name}: ${message}`;
		if (s.s === 'decoding') {
			this.#world.decoder({ s: 'idle' });
		}
		this.#world.decodesNothing();
		if (name === 'NotSupportedError') {
			this.#state = NONE;
			this.#world.failed(`the decoder failed: ${detail}`);
			return;
		}
		if (s.s === 'decoding') {
			if (s.coding === 'key') {
				this.#state = NONE;
				this.#world.failed(`keyframe decode failed: ${detail}`);
				return;
			}
			// Recoverable delta decode loss: keep session alive and request keyframe.
			this.#state = { s: 'ready', session: s.session };
			this.#world.lost(s.version);
			return;
		}
		// Lost while idle (e.g. GPU reset): reopen lazily on next keyframe or resync on next delta.
		this.#state = { s: 'ready', session: s.session };
	}

	#openAndDecode(
		session: CodecCheck,
		at: number,
		frame: FrameMeta,
		data: B
	): void {
		let dec: D;
		try {
			dec = this.#world.open(session.codec);
		} catch (err) {
			this.#state = NONE;
			this.#world.failed(`cannot decode ${session.codec}: ${String(err)}`);
			return;
		}
		this.#world.decodes(session.codec);
		this.#decodeOnOpen({ s: 'idle', session, dec }, at, frame, data);
	}

	#decodeOnOpen(
		s: Extract<Pipeline<D>, { readonly s: 'idle' }>,
		at: number,
		frame: FrameMeta,
		data: B
	): void {
		try {
			this.#world.decode(s.dec, frame.coding, at, data);
		} catch (err) {
			this.#world.close(s.dec);
			this.#world.decodesNothing();
			if (frame.coding === 'delta') {
				this.#state = { s: 'ready', session: s.session };
				this.#world.lost(frame.version);
			} else {
				this.#state = NONE;
				this.#world.failed(`keyframe refused by decoder: ${String(err)}`);
			}
			return;
		}
		this.#state = {
			s: 'decoding',
			session: s.session,
			dec: s.dec,
			version: frame.version,
			coding: frame.coding,
			since: at,
		};
		this.#world.decoder({ s: 'decoding', since: at });
	}

	#shut(s: Pipeline<D>): Pipeline<never> {
		switch (s.s) {
			case 'none':
			case 'ready':
				return NONE;
			case 'idle':
				this.#world.close(s.dec);
				this.#world.decodesNothing();
				return NONE;
			case 'decoding':
				this.#world.close(s.dec);
				this.#world.decoder({ s: 'idle' });
				this.#world.decodesNothing();
				return NONE;
		}
	}

	#fail(s: Pipeline<D>, why: string): void {
		this.#state = this.#shut(s);
		this.#world.failed(why);
	}
}
