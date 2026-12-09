// Desktop audio playback AudioWorklet (`audio=web/src/worklets/audio.ts`).
// Receives planar Float32 stereo chunks directly from the worker over a MessagePort
// and drains them through the bounded low-latency Ring buffer.

import {
	DESKTOP_AUDIO_FRAME_SAMPLES,
	DESKTOP_AUDIO_PACKETS,
	type PcmChunk,
	type PlayerOptions,
} from '../audio-format.ts';
import { Ring } from '../ring.ts';

class PcmPlayer extends AudioWorkletProcessor<PlayerOptions> {
	readonly #ring: Ring;

	constructor(options: { readonly processorOptions: PlayerOptions }) {
		super(options);
		const capacity =
			DESKTOP_AUDIO_PACKETS * DESKTOP_AUDIO_FRAME_SAMPLES +
			options.processorOptions.deviceFrames;
		this.#ring = new Ring(capacity);
		this.port.addEventListener(
			'message',
			(e: MessageEvent<{ readonly port: MessagePort }>) => {
				const port = e.data.port;
				port.addEventListener('message', (m: MessageEvent<PcmChunk>) =>
					this.#ring.push(m.data.l, m.data.r)
				);
				port.start();
			}
		);
		this.port.start();
	}

	process(_: Float32Array[][], outputs: Float32Array[][]): boolean {
		const out = outputs[0];
		this.#ring.play(out[0], out[1]);
		return true;
	}
}

registerProcessor('pcm-player', PcmPlayer);
