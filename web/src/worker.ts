// Worker entrypoint bundled by build.rs (`worker=web/src/worker.ts`).
// Runs WebSocket protobuf transport, Session state machine, AV1 VideoDecoder,
// VideoFrame presentation track, and 48 kHz Opus AudioDecoder off the main thread.

import type { FromWorker, ToWorker } from './messages.ts';
import { WorkerRuntime } from './worker/runtime.ts';

declare const self: DedicatedWorkerGlobalScope;

const post = (m: FromWorker, transfer: Transferable[]) =>
	self.postMessage(m, transfer);

self.addEventListener('message', function onInit(e: MessageEvent<ToWorker>) {
	if (e.data.t !== 'init') {
		throw new Error(`skiff worker: ${e.data.t} before init`);
	}
	self.removeEventListener('message', onInit);
	const runtime = new WorkerRuntime(e.data, post);
	self.addEventListener('message', (ev: MessageEvent<ToWorker>) =>
		runtime.handlePage(ev.data)
	);
	runtime.connect();
});
