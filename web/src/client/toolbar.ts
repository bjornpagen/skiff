// Floating top-right toolbar: hover reveal, focus preservation, fullscreen toggle, and Keyboard Lock.

import { button } from './app.ts';

const warnFullscreen = (err: unknown) =>
	console.warn('[skiff] fullscreen', err);

interface Bounds {
	readonly left: number;
	readonly bottom: number;
}

export function setupToolbar(
	tools: HTMLElement,
	kbd: HTMLTextAreaElement,
	onFullscreenChange: () => void
): void {
	const fsBtn = button('fs-btn');

	let cachedBounds: Bounds | undefined = undefined;
	const invalidateBounds = (): void => {
		cachedBounds = undefined;
	};
	if (typeof ResizeObserver !== 'undefined') {
		const ro = new ResizeObserver(invalidateBounds);
		ro.observe(tools);
		ro.observe(document.documentElement);
	}
	window.addEventListener('resize', invalidateBounds);

	function bounds(): Bounds {
		if (cachedBounds === undefined) {
			const r = tools.getBoundingClientRect();
			cachedBounds = { left: r.left, bottom: r.bottom };
		}
		return cachedBounds;
	}

	document.addEventListener('pointermove', (p: PointerEvent) => {
		// Never pop the toolbar open while the user is dragging on the remote desktop.
		if (p.buttons !== 0 && !tools.classList.contains('show')) return;
		const r = bounds();
		tools.classList.toggle(
			'show',
			p.clientY <= r.bottom && p.clientX >= r.left
		);
	});

	document.addEventListener('pointerdown', (p: PointerEvent) => {
		const r = bounds();
		tools.classList.toggle(
			'show',
			p.clientY <= r.bottom && p.clientX >= r.left
		);
	});

	// Stop toolbar clicks from reaching #surface or stealing keyboard focus from #kbd.
	tools.addEventListener('pointerdown', (e) => e.stopPropagation());
	tools.addEventListener('mousedown', (e) => e.preventDefault());
	tools.addEventListener('click', () => {
		kbd.focus({ preventScroll: true });
	});

	if (!document.fullscreenEnabled) {
		fsBtn.style.display = 'none';
	}

	fsBtn.addEventListener('click', () => {
		if (document.fullscreenElement !== null) {
			document.exitFullscreen().catch(warnFullscreen);
		} else {
			document.documentElement
				.requestFullscreen({ navigationUI: 'hide' })
				.catch(warnFullscreen);
		}
	});

	document.addEventListener('fullscreenchange', () => {
		const kl = navigator.keyboard;
		if (document.fullscreenElement !== null) {
			kl.lock().catch((err: unknown) =>
				console.warn('[skiff] keyboard lock', err)
			);
		} else {
			kl.unlock();
		}
		fsBtn.classList.toggle('on', document.fullscreenElement !== null);
		invalidateBounds();
		onFullscreenChange();
	});
}
