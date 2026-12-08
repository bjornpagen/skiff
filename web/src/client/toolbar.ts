// Toolbar (top right, on hover): microphone and fullscreen buttons.
import type { App } from './app';
import { button } from './app';

/** Why the browser refused fullscreen (it needs a user gesture). */
const fullscreen = (e: unknown) => console.warn('[voxl] fullscreen', e);

export function setupToolbar(app: App, onFullscreenChange: () => void) {
	const { tools } = app;
	const fsBtn = button('fs-btn');

	for (const type of ['pointermove', 'pointerdown'] as const)
		document.addEventListener(type, (p) => {
			const r = tools.getBoundingClientRect();
			tools.classList.toggle(
				'show',
				p.clientY <= r.bottom && p.clientX >= r.left
			);
		});
	// Clicks on the toolbar must not reach the desktop surface underneath.
	for (const b of tools.querySelectorAll('button'))
		b.addEventListener('pointerdown', (e) => e.stopPropagation());

	if (!document.fullscreenEnabled) fsBtn.style.display = 'none';
	fsBtn.addEventListener('click', () => {
		if (document.fullscreenElement) document.exitFullscreen().catch(fullscreen);
		else
			document.documentElement
				.requestFullscreen({ navigationUI: 'hide' })
				.catch(fullscreen);
	});
	// In fullscreen, capture browser shortcuts (Cmd/Ctrl+W, T, L, ...) for the desktop.
	// Hold Esc to leave fullscreen.
	document.addEventListener('fullscreenchange', () => {
		const kl = navigator.keyboard;
		if (document.fullscreenElement)
			kl.lock().catch((e: unknown) => console.warn('[voxl] keyboard lock', e));
		else kl.unlock();
		fsBtn.classList.toggle('on', !!document.fullscreenElement);
		onFullscreenChange();
	});
}
