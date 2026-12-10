// Desktop audio playback AudioWorklet (`audio=web/src/worklets/audio.ts`).
// Receives planar Float32 stereo chunks directly from the worker over a MessagePort
// and drains them through the bounded low-latency Ring buffer.

import {
	DESKTOP_AUDIO_FRAME_SAMPLES,
	DESKTOP_AUDIO_PACKETS,
	type AudioStreamMsg,
	type PlayerControlMsg,
	type PlayerOptions,
} from '../audio-format.ts';
import { Ring } from '../ring.ts';

class PcmPlayer extends AudioWorkletProcessor<PlayerOptions> {
	readonly #ring: Ring;

	constructor(options: { readonly processorOptions: PlayerOptions }) {
		super(options);
		const rawDeviceFrames = options.processorOptions.deviceFrames;
		const deviceFrames = Number.isFinite(rawDeviceFrames)
			? Math.max(0, Math.round(rawDeviceFrames))
			: 0;
		const capacity =
			DESKTOP_AUDIO_PACKETS * DESKTOP_AUDIO_FRAME_SAMPLES + deviceFrames;
		this.#ring = new Ring(capacity);
		this.port.addEventListener(
			'message',
			(e: MessageEvent<PlayerControlMsg>) => {
				const msg = e.data;
				switch (msg.t) {
					case 'port': {
						const port = msg.port;
						port.addEventListener(
							'message',
							(m: MessageEvent<AudioStreamMsg>) => {
								const data = m.data;
								switch (data.t) {
									case 'pcm':
										this.#ring.push(data.l, data.r);
										return;
									case 'reset':
										this.#ring.clear();
										return;
								}
							}
						);
						port.start();
						return;
					}
					case 'reset':
						this.#ring.clear();
						return;
				}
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
