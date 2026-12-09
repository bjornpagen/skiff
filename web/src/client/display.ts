// Browser DisplayWish observer: watches window.resize and matchMedia DPR transitions,
// re-subscribing whenever devicePixelRatio changes (dragging between 1x and 2x displays).

import type { DisplayWish } from '../wire/index.ts';
import { displayWishOf, sameDisplayWish } from './fit.ts';

export { displayWishOf, sameDisplayWish };

export interface DisplayController {
	open(): void;
	closed(): void;
	notifyMetrics(): void;
}

export function createDisplay(
	sendWish: (wish: DisplayWish) => void,
	onMetricsChange: () => void
): DisplayController {
	let sessionOpen = false;
	let sent: DisplayWish | undefined = undefined;
	let queued = false;
	let dprCleanup: (() => void) | undefined = undefined;

	function flushWish(): void {
		if (!sessionOpen) return;
		const wish = displayWishOf(
			window.innerWidth,
			window.innerHeight,
			window.devicePixelRatio
		);
		if (wish === undefined) return;
		if (sent !== undefined && sameDisplayWish(sent, wish)) return;
		sent = wish;
		sendWish(wish);
	}

	function schedule(): void {
		if (queued) return;
		queued = true;
		requestAnimationFrame(() => {
			queued = false;
			onMetricsChange();
			flushWish();
		});
	}

	function watchDpr(): void {
		if (dprCleanup !== undefined) {
			dprCleanup();
			dprCleanup = undefined;
		}
		if (typeof window.matchMedia !== 'function') return;
		const mql = window.matchMedia(
			`(resolution: ${window.devicePixelRatio}dppx)`
		);
		const onChange = () => {
			watchDpr();
			schedule();
		};
		mql.addEventListener('change', onChange, { once: true });
		dprCleanup = () => mql.removeEventListener('change', onChange);
	}

	watchDpr();
	window.addEventListener('resize', schedule);

	return {
		open() {
			sessionOpen = true;
			sent = undefined;
			flushWish();
		},
		closed() {
			sessionOpen = false;
			sent = undefined;
		},
		notifyMetrics() {
			flushWish();
		},
	};
}
