// Typed message boundary between the page (main thread) and the worker.

import type { End } from './session/index.ts';
import type {
	AudioStatus,
	AudioWish,
	Cursor,
	Selection,
	Up,
} from './wire/index.ts';

export type WorkerStatus =
	| { readonly s: 'connecting' }
	| { readonly s: 'waiting' }
	| { readonly s: 'ended'; readonly end: End };

/** Worker -> page. */
export type FromWorker =
	| { readonly t: 'size'; readonly w: number; readonly h: number }
	| { readonly t: 'decodes'; readonly codec: string }
	| { readonly t: 'decodesNothing' }
	| { readonly t: 'status'; readonly status: WorkerStatus }
	| { readonly t: 'open'; readonly codec: string }
	| { readonly t: 'cursor'; readonly cursor: Cursor }
	| { readonly t: 'selection'; readonly selection: Selection }
	| { readonly t: 'link'; readonly url: string }
	| { readonly t: 'audioStatus'; readonly status: AudioStatus }
	| { readonly t: 'micStatus'; readonly status: AudioStatus }
	| { readonly t: 'log'; readonly message: string };

/** Page -> worker. */
export type ToWorker =
	| {
			readonly t: 'init';
			readonly url: string;
			readonly counts: Uint32Array;
			readonly track: WritableStream<VideoFrame>;
			readonly watch: boolean;
			readonly audio: AudioWish;
	  }
	| { readonly t: 'connect' }
	| { readonly t: 'up'; readonly up: Up }
	| { readonly t: 'watch'; readonly on: boolean }
	| { readonly t: 'audio'; readonly wish: AudioWish }
	| { readonly t: 'audioPort'; readonly port: MessagePort };
