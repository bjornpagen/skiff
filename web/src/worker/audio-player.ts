// Worker-side 48 kHz Opus AudioDecoder feeding planar stereo PCM to the AudioWorklet.
// Supports both mono and stereo AudioPackets and recovers cleanly if the decoder errors.

import { AUDIO_SAMPLE_RATE, type PcmChunk } from '../audio-format.ts';
import type { AudioChannels, AudioPacket } from '../wire/index.ts';

type DecoderState =
	| { readonly s: 'none' }
	| {
			readonly s: 'open';
			readonly dec: AudioDecoder;
			readonly channels: AudioChannels;
	  };

export class AudioPlayer {
	readonly #onLog: (msg: string) => void;
	#port: MessagePort | undefined = undefined;
	#state: DecoderState = { s: 'none' };

	constructor(onLog: (msg: string) => void) {
		this.#onLog = onLog;
	}

	setPort(port: MessagePort): void {
		this.#port = port;
	}

	play(packet: AudioPacket): void {
		const port = this.#port;
		if (port === undefined) return;
		const dec = this.#ensureDecoder(packet.channels, port);
		if (dec === undefined) return;
		try {
			dec.decode(
				new EncodedAudioChunk({
					type: 'key',
					timestamp: Number(packet.ptsUs),
					data: packet.opus,
				})
			);
		} catch (err) {
			this.#onLog(`audio decode failed: ${String(err)}`);
			this.reset();
		}
	}

	reset(): void {
		if (this.#state.s === 'open') {
			const dec = this.#state.dec;
			this.#state = { s: 'none' };
			if (dec.state !== 'closed') dec.close();
		}
	}

	#ensureDecoder(
		channels: AudioChannels,
		port: MessagePort
	): AudioDecoder | undefined {
		if (this.#state.s === 'open') {
			if (
				this.#state.channels === channels &&
				this.#state.dec.state === 'configured'
			) {
				return this.#state.dec;
			}
			this.reset();
		}
		try {
			const dec = new AudioDecoder({
				output: (ad) => {
					const n = ad.numberOfFrames;
					const l = new Float32Array(n);
					const r = new Float32Array(n);
					ad.copyTo(l, { planeIndex: 0, format: 'f32-planar' });
					if (ad.numberOfChannels > 1) {
						ad.copyTo(r, { planeIndex: 1, format: 'f32-planar' });
					} else {
						r.set(l);
					}
					ad.close();
					const chunk: PcmChunk = { l, r };
					port.postMessage(chunk, [l.buffer, r.buffer]);
				},
				error: (err) => {
					if (this.#state.s === 'open' && this.#state.dec === dec) {
						this.#state = { s: 'none' };
					}
					this.#onLog(`audio decoder error: ${err.message}`);
				},
			});
			dec.configure({
				codec: 'opus',
				sampleRate: AUDIO_SAMPLE_RATE,
				numberOfChannels: channels === 'stereo' ? 2 : 1,
			});
			this.#state = { s: 'open', dec, channels };
			return dec;
		} catch (err) {
			this.#onLog(`audio configure failed: ${String(err)}`);
			return undefined;
		}
	}
}
