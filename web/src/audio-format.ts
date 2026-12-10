// Shared 48 kHz Opus audio constants and worklet message types.
// Imported by worklets, worker audio decoder, and main-thread audio/mic controllers
// so AudioWorklet bundles remain self-contained without pulling in protobuf code.

/** Full-band Opus sample rate in Hz (RFC 6716). */
export const AUDIO_SAMPLE_RATE = 48_000;

/** Default desktop audio Opus frame length in samples per channel (10 ms at 48 kHz). */
export const DESKTOP_AUDIO_FRAME_SAMPLES = 480;

/** Packets buffered in the playback ring beside the device's render burst (20 ms). */
export const DESKTOP_AUDIO_PACKETS = 2;

/** Microphone capture Opus frame length in samples (20 ms mono at 48 kHz). */
export const MIC_FRAME_SAMPLES = 960;

/** Microphone frame duration in microseconds (20 ms). */
export const MIC_FRAME_MICROS = 20_000;

/** Maximum encoded Opus packet byte length allowed by proto/skiff.proto AudioPacket. */
export const MAX_OPUS_PACKET_BYTES = 4096;

/** Page -> desktop audio worklet (`processorOptions`). */
export interface PlayerOptions {
	/** Device render burst in samples (`baseLatency * sampleRate`). */
	readonly deviceFrames: number;
}

/** Page -> desktop audio worklet control messages over `node.port`. */
export type PlayerControlMsg =
	| { readonly t: 'port'; readonly port: MessagePort }
	| { readonly t: 'reset' };

/** Worker -> desktop audio worklet messages over the transferred MessagePort. */
export type AudioStreamMsg =
	| {
			readonly t: 'pcm';
			readonly l: Float32Array;
			readonly r: Float32Array;
	  }
	| { readonly t: 'reset' };
