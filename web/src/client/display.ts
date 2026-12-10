// Browser DisplayWish observer: watches window.resize, ResizeObserver, and matchMedia DPR
// transitions (including fractional browser zoom), keeping the worker's cached DisplayWish fresh.

import type { DisplayWish } from '../wire/types.ts';
import { displayWishOf, sameDisplayWish } from './fit.ts';

export { displayWishOf, sameDisplayWish };

export interface DisplayController {
	/** Returns the current DisplayWish for the viewport (used in worker init). */
	current(): DisplayWish | undefined;
	/** Re-syncs DisplayWish when viewport metrics change. */
	notifyMetrics(): void;
}

function currentDisplayWish(): DisplayWish | undefined {
	return displayWishOf(
		window.innerWidth,
		window.innerHeight,
		window.devicePixelRatio
	);
}

export function createDisplay(
	sendWish: (wish: DisplayWish) => void,
	onMetricsChange: () => void
): DisplayController {
	let sent: DisplayWish | undefined = undefined;
	let queued = false;
	let watchedDpr = window.devicePixelRatio;
	let dprCleanup: (() => void) | undefined = undefined;

	function flushWish(): void {
		const wish = currentDisplayWish();
		if (wish === undefined) return;
		if (sent !== undefined && sameDisplayWish(sent, wish)) return;
		sent = wish;
		sendWish(wish);
	}

	function checkDpr(): void {
		if (window.devicePixelRatio !== watchedDpr) {
			watchDpr();
		}
	}

	function schedule(): void {
		checkDpr();
		if (queued) return;
		queued = true;
		requestAnimationFrame(() => {
			queued = false;
			checkDpr();
			onMetricsChange();
			flushWish();
		});
	}

	function watchDpr(): void {
		if (dprCleanup !== undefined) {
			dprCleanup();
			dprCleanup = undefined;
		}
		watchedDpr = window.devicePixelRatio;
		if (
			typeof window.matchMedia !== 'function' ||
			!Number.isFinite(watchedDpr) ||
			watchedDpr <= 0
		) {
			return;
		}
		const mql = window.matchMedia(`(resolution: ${watchedDpr}dppx)`);
		const onChange = () => {
			watchDpr();
			schedule();
		};
		mql.addEventListener('change', onChange, { once: true });
		dprCleanup = () => mql.removeEventListener('change', onChange);
	}

	watchDpr();
	window.addEventListener('resize', schedule);
	if (typeof ResizeObserver !== 'undefined') {
		const ro = new ResizeObserver(schedule);
		ro.observe(document.documentElement);
	}

	// Capture initial wish as baseline; caller passes `current()` in worker init.
	sent = currentDisplayWish();

	return {
		current: currentDisplayWish,
		notifyMetrics() {
			checkDpr();
			flushWish();
		},
	};
}
