// Main-thread entrypoint bundled by build.rs (`client=web/src/client/main.ts`).
// Coordinates layout (Fit & Sight), DisplayWish, physical HID keyboard, sub-pixel pointer,
// stylus/tablet & scroll, canonical MIME clipboard, premultiplied BGRA cursor, 48 kHz Opus audio & mic.

import type { FromWorker, ToWorker, WorkerStatus } from '../messages.ts';
import { describeEnd, isTerminalEnd } from '../session/state.ts';
import { Meter, type Stats } from '../stats.ts';
import type { OpenTarget, Up } from '../wire/types.ts';
import { anchor, button, el, textarea, type ClientHost } from './app.ts';
import { createAudio } from './audio.ts';
import { createClipboard } from './clipboard.ts';
import { createCursor } from './cursor.ts';
import { createDisplay } from './display.ts';
import type { Fit, Size } from './fit.ts';
import { setupKeyboard } from './keyboard.ts';
import { createMic } from './mic.ts';
import { setupPointer } from './pointer.ts';
import { HIDDEN, diffSight, sightOf, type Sight } from './sight.ts';
import { setupTextEntry } from './text-entry.ts';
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
		statusEl.textContent = `skiff needs a browser with ${missing.join(', ')}. Use a current Chrome or Edge on a desktop, at 127.0.0.1.`;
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
	const linkBanner = el('link-banner');
	const linkAnchor = anchor('link-anchor');
	const linkClose = button('link-close');
	const isMac = /Mac|iPhone|iPad/.test(
		`${navigator.platform} ${navigator.userAgent}`
	);

	let activeSessionId: number | undefined = undefined;
	let desk: Size | undefined = undefined;
	let currentFit: Fit | undefined = undefined;
	let resetInputs: () => void = noop;

	const host: ClientHost = {
		sendUp(up: Up, transfer: Transferable[] = []) {
			if (activeSessionId === undefined) return;
			post({ t: 'up', sessionId: activeSessionId, up }, transfer);
		},
		post,
		releaseAll() {
			resetInputs();
			if (activeSessionId !== undefined) {
				post(
					{ t: 'up', sessionId: activeSessionId, up: { kind: 'leave' } },
					[]
				);
			}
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

	let surfaceTab: Window | null = null;

	const hideLinkBanner = (): void => {
		linkBanner.classList.remove('show');
		linkAnchor.removeAttribute('href');
		linkAnchor.textContent = '';
	};

	const showLinkBanner = (
		url: string,
		target: '_blank' | 'skiff-surface'
	): void => {
		linkAnchor.href = url;
		linkAnchor.target = target;
		linkAnchor.rel = 'noopener noreferrer';
		linkAnchor.textContent = url;
		linkAnchor.title = url;
		linkBanner.classList.add('show');
	};

	linkBanner.addEventListener('pointerdown', (e) => e.stopPropagation());
	linkBanner.addEventListener('mousedown', (e) => e.preventDefault());
	linkAnchor.addEventListener('click', () => {
		hideLinkBanner();
		kbd.focus({ preventScroll: true });
	});
	linkClose.addEventListener('click', () => {
		hideLinkBanner();
		kbd.focus({ preventScroll: true });
	});

	function dismissSurfaceTab(): void {
		if (surfaceTab !== null) {
			try {
				if (!surfaceTab.closed) surfaceTab.close();
			} catch {
				// Ignore cross-origin errors when closing the companion tab.
			}
			surfaceTab = null;
		}
		hideLinkBanner();
	}

	function handleOpenTarget(target: OpenTarget): void {
		switch (target.kind) {
			case 'external': {
				const { url } = target;
				if (!url.startsWith('https://') && !url.startsWith('http://')) return;
				const opened = window.open(url, '_blank', 'noopener,noreferrer');
				if (opened === null) {
					showLinkBanner(url, '_blank');
				} else {
					hideLinkBanner();
				}
				return;
			}
			case 'surface': {
				switch (target.action.is) {
					case 'show': {
						const { url } = target.action.show;
						if (!url.startsWith('https://') && !url.startsWith('http://')) {
							return;
						}
						if (surfaceTab !== null) {
							try {
								if (!surfaceTab.closed) {
									surfaceTab.location.href = url;
									surfaceTab.focus();
									hideLinkBanner();
									return;
								}
							} catch {
								// Fall through to named window.open if cross-origin access throws.
							}
							surfaceTab = null;
						}
						const opened = window.open(url, 'skiff-surface');
						if (opened !== null) {
							surfaceTab = opened;
							try {
								opened.focus();
							} catch {
								// Ignore cross-origin focus errors.
							}
							hideLinkBanner();
						} else {
							showLinkBanner(url, 'skiff-surface');
						}
						return;
					}
					case 'dismiss': {
						dismissSurfaceTab();
						return;
					}
				}
			}
		}
	}

	const onInteract = (): void => {
		audio.unlock();
		clipboard.flush();
	};

	const pointer = setupPointer(host, onInteract);
	const textEntry = setupTextEntry(host);
	const keyboard = setupKeyboard(host, clipboard, onInteract, textEntry.review);
	resetInputs = () => {
		keyboard.resetLocal();
		pointer.resetLocal();
	};

	let sight: Sight = HIDDEN;

	const display = createDisplay(
		(wish) => post({ t: 'display', wish }, []),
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

	setupToolbar(tools, kbd, () => {
		video.layout(desk);
		updateSight();
	});

	document.addEventListener('visibilitychange', updateSight);
	sight = currentSight();

	const meter = new Meter(performance.now());
	const initialDisplay = display.current();
	post(
		{
			t: 'init',
			url: wsUrl.href,
			counts: meter.counts,
			track: video.track,
			watch: sight.kind === 'shown',
			audio: audio.initialWish(),
			...(initialDisplay !== undefined ? { display: initialDisplay } : {}),
		},
		[video.track]
	);

	let decodes:
		| { readonly s: 'nothing' }
		| { readonly s: 'codec'; readonly codec: string } = {
		s: 'nothing',
	};
	Object.defineProperty(window, 'skiffStats', {
		get: (): Stats => ({
			...meter.read(performance.now()),
			codec: decodes.s === 'codec' ? decodes.codec : null,
			decoder: meter.decoder(performance.timeOrigin + performance.now()),
		}),
	});

	function showStatus(status: WorkerStatus): void {
		switch (status.s) {
			case 'connecting':
				activeSessionId = undefined;
				desk = undefined;
				currentFit = undefined;
				resetInputs();
				textEntry.setAvailable(false);
				video.setActive(false);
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
				activeSessionId = undefined;
				desk = undefined;
				currentFit = undefined;
				resetInputs();
				textEntry.setAvailable(false);
				cursor.clear();
				mic.onClosed();
				audio.onClosed();
				clipboard.onClosed();
				video.setActive(false);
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

	function showWorkerFault(message: string): void {
		activeSessionId = undefined;
		desk = undefined;
		currentFit = undefined;
		resetInputs();
		textEntry.setAvailable(false);
		cursor.clear();
		mic.onClosed();
		audio.onClosed();
		clipboard.onClosed();
		video.setActive(false);
		statusEl.style.display = '';
		statusEl.classList.remove('ended');
		statusEl.textContent = `Worker error: ${message}. Reload the page to reconnect.`;
	}

	function onWorkerMessage(msg: FromWorker): void {
		switch (msg.t) {
			case 'size':
				desk = { width: msg.w, height: msg.h };
				statusEl.style.display = 'none';
				video.setActive(true);
				video.layout(desk);
				textEntry.setAvailable(activeSessionId !== undefined);
				return;
			case 'open':
				activeSessionId = msg.sessionId;
				resetInputs();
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
			case 'openTarget':
				handleOpenTarget(msg.target);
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
				console.warn('[skiff]', msg.message);
				return;
		}
	}

	worker.addEventListener('message', (e: MessageEvent<FromWorker>) =>
		onWorkerMessage(e.data)
	);
	worker.addEventListener('error', (e: ErrorEvent) => {
		console.error('[skiff] worker error', e.message, e.error);
		showWorkerFault(e.message.length > 0 ? e.message : 'unexpected failure');
	});
	worker.addEventListener('messageerror', () => {
		console.error('[skiff] worker message deserialization error');
		showWorkerFault('message serialization failure');
	});

	statusEl.addEventListener('click', () => {
		if (statusEl.classList.contains('ended')) {
			post({ t: 'connect' }, []);
		}
	});

	audio.unlock();
}

main();
