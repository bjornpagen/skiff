// Microphone capture AudioWorklet (`mic=web/src/worklets/mic.ts`).
// Batches 48 kHz mono Float32 samples into 20 ms (960-sample) Opus frames.

import { MIC_FRAME_SAMPLES } from '../audio-format.ts';

class MicCapture extends AudioWorkletProcessor {
	#buf = new Float32Array(MIC_FRAME_SAMPLES);
	#n = 0;

	process(inputs: Float32Array[][]): boolean {
		const ch = inputs.at(0)?.at(0);
		if (ch === undefined) return true;
		for (let i = 0; i < ch.length; i++) {
			this.#buf[this.#n++] = ch[i];
			if (this.#n === MIC_FRAME_SAMPLES) {
				this.port.postMessage(this.#buf, [this.#buf.buffer]);
				this.#buf = new Float32Array(MIC_FRAME_SAMPLES);
				this.#n = 0;
			}
		}
		return true;
	}
}

registerProcessor('mic-capture', MicCapture);
