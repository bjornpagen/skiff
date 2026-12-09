// Main-thread entrypoint bundled by build.rs (`client=web/src/client/main.ts`).
// Coordinates layout (Fit & Sight), DisplayWish, physical HID keyboard, sub-pixel pointer
// & scroll, canonical MIME clipboard, premultiplied BGRA cursor, 48 kHz Opus audio & mic.

import type { FromWorker, ToWorker, WorkerStatus } from '../messages.ts';
import { describeEnd, isTerminalEnd } from '../session/index.ts';
import { Meter, type Stats } from '../stats.ts';
import type { Up } from '../wire/index.ts';
import { el, textarea, type ClientHost } from './app.ts';
import { createAudio } from './audio.ts';
import { createClipboard } from './clipboard.ts';
import { createCursor } from './cursor.ts';
import { createDisplay } from './display.ts';
import type { Fit, Size } from './fit.ts';
import { setupKeyboard } from './keyboard.ts';
import { createMic } from './mic.ts';
import { setupPointer } from './pointer.ts';
import { HIDDEN, diffSight, sightOf, type Sight } from './sight.ts';
import { setupToolbar } from './toolbar.ts';
import { createVideo } from './video.ts';

const REQUIRED: readonly (readonly [string, () => boolean])[] = [
	['a secure context (HTTPS or localhost)', () => window.isSecureContext],
	['WebCodecs video decoding', () => 'VideoDecoder' in window],
	['WebCodecs audio decoding', () => 'AudioDecoder' in window],
	['WebCodecs audio encoding', () => 'AudioEncoder' in window],
	['MediaStreamTrackGenerator', () => 'MediaStreamTrackGenerator' in window],
	['ClipboardItem', () => 'ClipboardItem' in window],
	['the Keyboard Lock API', () => 'keyboard' in navigator],
	['cross-origin isolation', () => window.crossOriginIsolated],
];

const noop = (): void => {};

function currentSight(): Sight {
	return sightOf(
		!document.hidden,
		window.innerWidth,
		window.innerHeight,
		window.devicePixelRatio
	);
}

function main(): void {
	const statusEl = el('status');
	const missing = REQUIRED.filter(([, has]) => !has()).map(([name]) => name);
	if (missing.length > 0) {
		statusEl.textContent = `voxl needs a browser with ${missing.join(', ')}. Use a current Chrome or Edge on a desktop, at 127.0.0.1.`;
		return;
	}

	const wsUrl = new URL('ws', location.href);
	wsUrl.protocol = location.protocol === 'https:' ? 'wss:' : 'ws:';
	const worker = new Worker('worker.js');
	const post = (msg: ToWorker, transfer: Transferable[]): void =>
		worker.postMessage(msg, transfer);

	const surface = el('surface');
	const kbd = textarea('kbd');
	const tools = el('tools');
	const isMac = /Mac|iPhone|iPad/.test(
		`${navigator.platform} ${navigator.userAgent}`
	);

	let desk: Size | undefined = undefined;
	let currentFit: Fit | undefined = undefined;
	let resetInputs: () => void = noop;

	const host: ClientHost = {
		sendUp(up: Up, transfer: Transferable[] = []) {
			post({ t: 'up', up }, transfer);
		},
		post,
		releaseAll() {
			resetInputs();
			post({ t: 'up', up: { kind: 'leave' } }, []);
		},
		fit: () => currentFit,
		surface,
		kbd,
		tools,
		isMac,
	};

	const cursor = createCursor(surface);
	const video = createVideo(surface, (fit) => {
		currentFit = fit;
		cursor.apply(fit);
	});
	const clipboard = createClipboard();
	const audio = createAudio(host);
	const mic = createMic(host);

	const onInteract = (): void => {
		audio.unlock();
		clipboard.flush();
	};

	const pointer = setupPointer(host, onInteract);
	const keyboard = setupKeyboard(host, clipboard, onInteract);
	resetInputs = () => {
		keyboard.resetLocal();
		pointer.resetLocal();
	};

	let sight: Sight = HIDDEN;

	const display = createDisplay(
		(wish) => host.sendUp({ kind: 'display', display: wish }),
		() => {
			updateSight();
			video.layout(desk);
		}
	);

	function updateSight(): void {
		const next = currentSight();
		const diff = diffSight(sight, next);
		sight = next;
		if (diff.releaseAll) host.releaseAll();
		if (diff.watch !== undefined) post({ t: 'watch', on: diff.watch }, []);
		if (diff.metricsChanged) display.notifyMetrics();
	}

	setupToolbar(tools, () => {
		video.layout(desk);
		updateSight();
	});

	document.addEventListener('visibilitychange', updateSight);
	sight = currentSight();

	const meter = new Meter(performance.now());
	post(
		{
			t: 'init',
			url: wsUrl.href,
			counts: meter.counts,
			track: video.track,
			watch: sight.kind === 'shown',
			audio: audio.initialWish(),
		},
		[video.track]
	);

	let decodes:
		| { readonly s: 'nothing' }
		| { readonly s: 'codec'; readonly codec: string } = {
		s: 'nothing',
	};
	Object.defineProperty(window, 'voxlStats', {
		get: (): Stats => ({
			...meter.read(performance.now()),
			codec: decodes.s === 'codec' ? decodes.codec : null,
			decoder: meter.decoder(performance.timeOrigin + performance.now()),
		}),
	});

	function showStatus(status: WorkerStatus): void {
		switch (status.s) {
			case 'connecting':
				desk = undefined;
				currentFit = undefined;
				resetInputs();
				statusEl.style.display = '';
				statusEl.classList.remove('ended');
				statusEl.textContent = 'Connecting…';
				return;
			case 'waiting':
				statusEl.style.display = '';
				statusEl.classList.remove('ended');
				statusEl.textContent = 'Waiting for the picture…';
				return;
			case 'ended': {
				desk = undefined;
				currentFit = undefined;
				resetInputs();
				cursor.clear();
				mic.onClosed();
				audio.onClosed();
				display.closed();
				statusEl.style.display = '';
				const terminal = isTerminalEnd(status.end);
				statusEl.classList.toggle('ended', !terminal);
				const detail = describeEnd(status.end);
				statusEl.textContent = terminal
					? detail
					: `Ended: ${detail}. Click to connect again.`;
				return;
			}
		}
	}

	function onWorkerMessage(msg: FromWorker): void {
		switch (msg.t) {
			case 'size':
				desk = { width: msg.w, height: msg.h };
				statusEl.style.display = 'none';
				video.layout(desk);
				return;
			case 'open':
				resetInputs();
				display.open();
				mic.onOpen();
				return;
			case 'status':
				showStatus(msg.status);
				return;
			case 'cursor':
				cursor.set(msg.cursor);
				return;
			case 'selection':
				clipboard.onRemote(msg.selection);
				return;
			case 'link':
				window.open(msg.url, '_blank', 'noopener,noreferrer');
				return;
			case 'audioStatus':
				audio.onStatus(msg.status);
				return;
			case 'micStatus':
				mic.onStatus(msg.status);
				return;
			case 'decodes':
				decodes = { s: 'codec', codec: msg.codec };
				return;
			case 'decodesNothing':
				decodes = { s: 'nothing' };
				return;
			case 'log':
				console.warn('[voxl]', msg.message);
				return;
		}
	}

	worker.addEventListener('message', (e: MessageEvent<FromWorker>) =>
		onWorkerMessage(e.data)
	);

	statusEl.addEventListener('click', () => {
		if (statusEl.classList.contains('ended')) {
			post({ t: 'connect' }, []);
		}
	});

	audio.unlock();
}

main();
