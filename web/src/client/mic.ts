// Microphone capture: 48 kHz mono 20 ms (960 samples) Opus via WebCodecs -> Up.micPacket.
// Syncs MicWish ('on' | 'off') and reflects daemon Down.micStatus in the toolbar.

import {
	AUDIO_SAMPLE_RATE,
	MAX_OPUS_PACKET_BYTES,
	MIC_FRAME_MICROS,
	MIC_FRAME_SAMPLES,
} from '../audio-format.ts';
import type { AudioStatus } from '../wire/index.ts';
import { button, type ClientHost } from './app.ts';

const MIC_OPUS_CONFIG: AudioEncoderConfig = {
	codec: 'opus',
	sampleRate: AUDIO_SAMPLE_RATE,
	numberOfChannels: 1,
	bitrate: 32_000,
	opus: { frameDuration: MIC_FRAME_MICROS, application: 'voip' },
};

type MicState =
	| { readonly s: 'off' }
	| { readonly s: 'starting'; readonly gen: number }
	| {
			readonly s: 'on';
			readonly gen: number;
			readonly stream: MediaStream;
			readonly ctx: AudioContext;
			readonly enc: AudioEncoder;
	  };

export interface MicController {
	onOpen(): void;
	onStatus(status: AudioStatus): void;
	onClosed(): void;
}

export function createMic(host: ClientHost): MicController {
	const btn = button('mic-btn');
	let mic: MicState = { s: 'off' };
	let sessionOpen = false;
	const isSessionOpen = (): boolean => sessionOpen;
	let gen = 0;
	let ptsUs = 0;

	function render(errorText?: string): void {
		const on = mic.s === 'on';
		btn.classList.toggle('on', on);
		btn.setAttribute('aria-pressed', String(on));
		host.tools.classList.toggle('mic-on', on);
		if (errorText !== undefined) {
			btn.classList.add('err');
			btn.title = errorText;
		} else {
			btn.classList.remove('err');
			btn.title = on ? 'Turn microphone off' : 'Turn microphone on';
		}
	}

	function stop(notifyDaemon: boolean, errorText?: string): void {
		gen++;
		const prev = mic;
		mic = { s: 'off' };
		ptsUs = 0;
		if (prev.s === 'on') {
			if (notifyDaemon && sessionOpen) {
				host.sendUp({ kind: 'mic', mic: 'off' });
			}
			for (const track of prev.stream.getTracks()) track.stop();
			prev.ctx
				.close()
				.catch((err: unknown) => console.warn('[voxl] microphone close', err));
			if (prev.enc.state !== 'closed') prev.enc.close();
		}
		render(errorText);
	}

	function onPcmChunk(samples: Float32Array<ArrayBuffer>): void {
		if (mic.s !== 'on' || !sessionOpen) return;
		if (samples.length !== MIC_FRAME_SAMPLES) return;
		const data = new AudioData({
			format: 'f32-planar',
			sampleRate: AUDIO_SAMPLE_RATE,
			numberOfFrames: samples.length,
			numberOfChannels: 1,
			timestamp: ptsUs,
			data: samples,
		});
		ptsUs += MIC_FRAME_MICROS;
		try {
			mic.enc.encode(data);
		} finally {
			data.close();
		}
	}

	async function start(): Promise<void> {
		if (!sessionOpen || mic.s !== 'off') return;
		const myGen = ++gen;
		mic = { s: 'starting', gen: myGen };
		render();

		let stream: MediaStream;
		try {
			stream = await navigator.mediaDevices.getUserMedia({
				audio: {
					channelCount: 1,
					echoCancellation: true,
					noiseSuppression: true,
					autoGainControl: true,
				},
			});
		} catch (err) {
			if (myGen !== gen) return;
			const msg =
				err instanceof DOMException && err.name === 'NotAllowedError'
					? 'Microphone access was blocked'
					: 'No microphone available';
			stop(false, msg);
			return;
		}

		if (myGen !== gen || !isSessionOpen()) {
			for (const track of stream.getTracks()) track.stop();
			return;
		}

		const ctx = new AudioContext({
			sampleRate: AUDIO_SAMPLE_RATE,
			latencyHint: 'interactive',
		});

		let enc: AudioEncoder;
		try {
			await ctx.audioWorklet.addModule('mic.js');
			const support = await AudioEncoder.isConfigSupported(MIC_OPUS_CONFIG);
			if (!support.supported) {
				throw new Error('this browser cannot encode 48 kHz mono Opus');
			}
			enc = new AudioEncoder({
				output: (chunk) => {
					if (myGen !== gen || !sessionOpen) return;
					if (
						chunk.byteLength === 0 ||
						chunk.byteLength > MAX_OPUS_PACKET_BYTES
					) {
						return;
					}
					const opus = new Uint8Array(chunk.byteLength);
					chunk.copyTo(opus);
					host.sendUp(
						{
							kind: 'micPacket',
							micPacket: {
								ptsUs: BigInt(Math.max(0, Math.round(chunk.timestamp))),
								samples: MIC_FRAME_SAMPLES,
								channels: 'mono',
								opus,
							},
						},
						[opus.buffer]
					);
				},
				error: (err) => {
					if (myGen !== gen) return;
					stop(true, `Microphone encoder failed: ${err.message}`);
				},
			});
			enc.configure(MIC_OPUS_CONFIG);

			const node = new AudioWorkletNode(ctx, 'mic-capture', {
				numberOfInputs: 1,
				numberOfOutputs: 0,
				channelCount: 1,
				channelCountMode: 'explicit',
			});
			node.port.addEventListener(
				'message',
				(e: MessageEvent<Float32Array<ArrayBuffer>>) => onPcmChunk(e.data)
			);
			node.port.start();
			ctx.createMediaStreamSource(stream).connect(node);
			if (ctx.state !== 'running') await ctx.resume();
		} catch (err) {
			for (const track of stream.getTracks()) track.stop();
			ctx.close().catch(() => {});
			if (myGen === gen) {
				stop(false, `Microphone could not start: ${String(err)}`);
			}
			return;
		}

		if (myGen !== gen || !isSessionOpen()) {
			for (const track of stream.getTracks()) track.stop();
			ctx.close().catch(() => {});
			if (enc.state !== 'closed') enc.close();
			return;
		}

		ptsUs = 0;
		mic = { s: 'on', gen: myGen, stream, ctx, enc };
		host.sendUp({ kind: 'mic', mic: 'on' });
		render();
	}

	btn.addEventListener('click', () => {
		if (mic.s === 'on') stop(true);
		else if (mic.s === 'off') void start();
	});

	return {
		onOpen() {
			sessionOpen = true;
			host.tools.classList.add('mic');
			render();
		},
		onStatus(status: AudioStatus) {
			switch (status.kind) {
				case 'active':
					render();
					return;
				case 'off':
					if (mic.s !== 'off') stop(false);
					else render();
					return;
				case 'unavailable':
					stop(false, `Microphone unavailable: ${status.detail}`);
					return;
			}
		},
		onClosed() {
			sessionOpen = false;
			stop(false);
		},
	};
}
