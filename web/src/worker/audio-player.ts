// Worker-side 48 kHz Opus AudioDecoder feeding planar stereo PCM to the AudioWorklet.
// Supports both mono and stereo AudioPackets and recovers cleanly if the decoder errors.

import { AUDIO_SAMPLE_RATE, type AudioStreamMsg } from '../audio-format.ts';
import type { AudioChannels, AudioPacket } from '../wire/types.ts';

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
		if (this.#port !== undefined && this.#port !== port) {
			this.#port.close();
		}
		this.#port = port;
	}

	play(packet: AudioPacket): void {
		if (this.#port === undefined) return;
		const dec = this.#ensureDecoder(packet.channels);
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
		if (this.#port !== undefined) {
			const resetMsg: AudioStreamMsg = { t: 'reset' };
			this.#port.postMessage(resetMsg, []);
		}
	}

	#ensureDecoder(channels: AudioChannels): AudioDecoder | undefined {
		if (this.#state.s === 'open') {
			if (
				this.#state.channels === channels &&
				this.#state.dec.state === 'configured'
			) {
				return this.#state.dec;
			}
			this.reset();
		}
		let dec: AudioDecoder | undefined = undefined;
		try {
			dec = new AudioDecoder({
				output: (ad) => {
					const outPort = this.#port;
					let l: Float32Array<ArrayBuffer>;
					let r: Float32Array<ArrayBuffer>;
					try {
						if (outPort === undefined) return;
						const n = ad.numberOfFrames;
						l = new Float32Array(n);
						r = new Float32Array(n);
						ad.copyTo(l, { planeIndex: 0, format: 'f32-planar' });
						if (ad.numberOfChannels > 1) {
							ad.copyTo(r, { planeIndex: 1, format: 'f32-planar' });
						} else {
							r.set(l);
						}
					} finally {
						ad.close();
					}
					const msg: AudioStreamMsg = { t: 'pcm', l, r };
					outPort.postMessage(msg, [l.buffer, r.buffer]);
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
			if (dec !== undefined && dec.state !== 'closed') dec.close();
			this.#onLog(`audio configure failed: ${String(err)}`);
			return undefined;
		}
	}
}
