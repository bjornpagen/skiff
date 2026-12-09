// Worker runtime: bridges RelaySocket, Session, Frames, Track, AudioPlayer, and stats.

import { Frames } from '../frames.ts';
import type { FromWorker, ToWorker } from '../messages.ts';
import {
	Session,
	type SessionAction,
	type SessionEvent,
} from '../session/index.ts';
import { Count, Timed, holds, took } from '../stats.ts';
import { Track } from '../track.ts';
import type { AudioWish, ToPage } from '../wire/index.ts';
import { AudioPlayer } from './audio-player.ts';
import { RelaySocket } from './socket.ts';

type InitMsg = Extract<ToWorker, { readonly t: 'init' }>;

const micros = (ms: number): number => Math.round(ms * 1000);
const now = (): number => performance.timeOrigin + performance.now();

interface ActiveConnection {
	readonly socket: RelaySocket;
	readonly session: Session;
}

export class WorkerRuntime {
	readonly #url: string;
	readonly #counts: Uint32Array;
	readonly #post: (m: FromWorker, transfer: Transferable[]) => void;
	readonly #track: Track<VideoFrame>;
	readonly #frames: Frames<VideoDecoder, VideoFrame, Uint8Array>;
	readonly #audio: AudioPlayer;

	#wantsVideo: boolean;
	#wantsAudio: AudioWish;
	#active: ActiveConnection | undefined = undefined;
	#frameArrivalMs = 0;

	constructor(
		init: InitMsg,
		post: (m: FromWorker, transfer: Transferable[]) => void
	) {
		this.#url = init.url;
		this.#counts = init.counts;
		this.#post = post;
		this.#wantsVideo = init.watch;
		this.#wantsAudio = init.audio;
		this.#audio = new AudioPlayer((message) => post({ t: 'log', message }, []));

		const writer = init.track.getWriter();
		this.#track = new Track<VideoFrame>({
			write: (frame) => {
				writer.write(frame).then(
					() => this.#track.written(),
					(err: unknown) => {
						post({ t: 'log', message: `video track: ${String(err)}` }, []);
						this.#track.written();
					}
				);
			},
			letGo: (frame) => frame.close(),
			size: (w, h) => post({ t: 'size', w, h }, []),
		});

		this.#frames = new Frames<VideoDecoder, VideoFrame, Uint8Array>({
			check: (check) => {
				const { codec } = check;
				void (async () => {
					try {
						const support = await VideoDecoder.isConfigSupported({
							codec,
							optimizeForLatency: true,
						});
						if (!support.supported) this.#frames.unsupported(check);
					} catch (err) {
						this.#dispatch({
							kind: 'decoderFailed',
							detail: `codec check failed for ${codec}: ${String(err)}`,
						});
					}
				})();
			},
			decodes: (codec) => post({ t: 'decodes', codec }, []),
			decodesNothing: () => post({ t: 'decodesNothing' }, []),
			open: (codec) => {
				const dec = new VideoDecoder({
					output: (frame) => this.#frames.output(dec, frame),
					error: (err) => this.#frames.error(dec, err.name, err.message),
				});
				dec.configure({
					codec,
					optimizeForLatency: true,
					hardwareAcceleration: 'no-preference',
				});
				return dec;
			},
			decode: (dec, coding, at, data) => {
				dec.decode(
					new EncodedVideoChunk({
						type: coding,
						timestamp: micros(at),
						data,
					})
				);
			},
			decoder: (state) => holds(this.#counts, state),
			close: (dec) => dec.close(),
			letGo: (frame) => frame.close(),
			present: (frame, version, coding, since) => {
				Atomics.add(this.#counts, Count.Frames, 1);
				const elapsedUs = micros(now() - since);
				took(
					this.#counts,
					coding === 'key' ? Timed.DecodeKey : Timed.DecodeDelta,
					elapsedUs
				);
				this.#track.present(frame, frame.displayWidth, frame.displayHeight);
				this.#dispatch({ kind: 'decoded', version });
			},
			lost: (version) => {
				post(
					{ t: 'log', message: `video decoder lost on frame ${version}` },
					[]
				);
				this.#dispatch({ kind: 'decoderLost', version });
			},
			failed: (detail) => {
				post({ t: 'log', message: `video: ${detail}` }, []);
				this.#dispatch({ kind: 'decoderFailed', detail });
			},
		});
	}

	connect(): void {
		if (this.#active !== undefined && !this.#active.session.ended) return;
		this.#post({ t: 'status', status: { s: 'connecting' } }, []);

		const { session, actions } = Session.begin({
			wantsVideo: this.#wantsVideo,
			wantsAudio: this.#wantsAudio,
		});

		const socket = new RelaySocket(this.#url, now, {
			onMessage: (at, msg) => {
				if (this.#active?.socket !== socket) return;
				this.#onRelayMessage(at, msg);
			},
			onWireError: (rule, detail) => {
				if (this.#active?.socket !== socket) return;
				this.#dispatch({ kind: 'wireError', rule, detail });
			},
			onClose: () => {
				if (this.#active?.socket !== socket) return;
				this.#dispatch({
					kind: 'controlEnded',
					detail: 'the connection to the relay closed',
				});
			},
		});

		this.#active = { socket, session };
		this.#runActions(this.#active, actions);
	}

	handlePage(msg: ToWorker): void {
		switch (msg.t) {
			case 'init':
				throw new Error('voxl worker: unexpected second init');
			case 'connect':
				this.connect();
				return;
			case 'up':
				this.#dispatch({ kind: 'say', up: msg.up });
				return;
			case 'watch':
				this.#wantsVideo = msg.on;
				this.#dispatch({ kind: 'wantsVideo', on: msg.on });
				return;
			case 'audio':
				this.#wantsAudio = msg.wish;
				this.#dispatch({ kind: 'wantsAudio', wish: msg.wish });
				return;
			case 'audioPort':
				this.#audio.setPort(msg.port);
				return;
		}
	}

	#onRelayMessage(at: number, msg: ToPage): void {
		switch (msg.kind) {
			case 'down':
				this.#dispatch({ kind: 'down', down: msg.down });
				return;
			case 'frame':
				Atomics.add(this.#counts, Count.Bytes, msg.frame.av1.byteLength);
				took(this.#counts, Timed.Pipe, msg.frame.pipeUs);
				this.#frameArrivalMs = at;
				this.#dispatch({ kind: 'frame', frame: msg.frame });
				return;
			case 'laneEnded':
				this.#dispatch({ kind: 'laneEnded', detail: 'lane socket closed' });
				return;
			case 'ended':
				this.#dispatch({ kind: 'relayEnded', ended: msg.ended });
				return;
		}
	}

	#dispatch(event: SessionEvent): void {
		const active = this.#active;
		if (active === undefined || active.session.ended) return;
		const openedCodec =
			active.session.state.kind === 'unkeyed' &&
			event.kind === 'down' &&
			event.down.kind === 'open'
				? event.down.open.codec
				: undefined;
		const actions = active.session.handle(event);
		if (openedCodec !== undefined && !actions.some((a) => a.kind === 'end')) {
			this.#frames.openSession(openedCodec);
			this.#post({ t: 'status', status: { s: 'waiting' } }, []);
			this.#post({ t: 'open', codec: openedCodec }, []);
		}
		this.#runActions(active, actions);
	}

	#runActions(conn: ActiveConnection, initial: readonly SessionAction[]): void {
		const queue: SessionAction[] = [...initial];
		for (let i = 0; i < queue.length; i++) {
			const action = queue[i];
			if (this.#active !== conn && action.kind !== 'end') return;
			switch (action.kind) {
				case 'connectLane': {
					// Relay multiplexes lane opening over the existing WebSocket via FromPage.openLane.
					const follow = conn.session.handle({ kind: 'laneConnected' });
					for (const next of follow) queue.push(next);
					break;
				}
				case 'attachLane':
					conn.socket.send({ kind: 'openLane', openLane: action.opening });
					break;
				case 'send':
					conn.socket.send({ kind: 'up', up: action.up });
					break;
				case 'decode':
					this.#frames.decode(
						this.#frameArrivalMs,
						action.frame,
						action.frame.av1
					);
					break;
				case 'play':
					this.#audio.play(action.packet);
					break;
				case 'audioStatus':
					this.#post({ t: 'audioStatus', status: action.status }, []);
					break;
				case 'micStatus':
					this.#post({ t: 'micStatus', status: action.status }, []);
					break;
				case 'cursor':
					this.#post({ t: 'cursor', cursor: action.cursor }, []);
					break;
				case 'selection':
					this.#post({ t: 'selection', selection: action.selection }, []);
					break;
				case 'link':
					this.#post({ t: 'link', url: action.url }, []);
					break;
				case 'end':
					conn.socket.close();
					if (this.#active === conn) this.#active = undefined;
					this.#frames.closed();
					this.#track.closed();
					this.#audio.reset();
					this.#post(
						{ t: 'status', status: { s: 'ended', end: action.end } },
						[]
					);
					break;
			}
		}
	}
}
