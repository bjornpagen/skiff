// Floating top-right toolbar: hover reveal, fullscreen toggle, and Keyboard Lock.

import { button } from './app.ts';

const warnFullscreen = (err: unknown) => console.warn('[voxl] fullscreen', err);

export function setupToolbar(
	tools: HTMLElement,
	onFullscreenChange: () => void
): void {
	const fsBtn = button('fs-btn');

	for (const type of ['pointermove', 'pointerdown'] as const) {
		document.addEventListener(type, (p: PointerEvent) => {
			const r = tools.getBoundingClientRect();
			tools.classList.toggle(
				'show',
				p.clientY <= r.bottom && p.clientX >= r.left
			);
		});
	}

	for (const b of tools.querySelectorAll('button')) {
		b.addEventListener('pointerdown', (e) => e.stopPropagation());
	}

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
				console.warn('[voxl] keyboard lock', err)
			);
		} else {
			kl.unlock();
		}
		fsBtn.classList.toggle('on', document.fullscreenElement !== null);
		onFullscreenChange();
	});
}
