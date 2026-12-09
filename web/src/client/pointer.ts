// DOM pointer and wheel capture mapped through Fit into 1/256th picture pixels
// and ContinuousScroll / DiscreteScroll PointerFrames.

import type { Point } from '../wire/index.ts';
import type { ClientHost } from './app.ts';
import { clientToPoint } from './fit.ts';
import { PointerState, domButtonToHid } from './pointer-state.ts';
import { ScrollAccumulator } from './scroll.ts';

export interface PointerController {
	resetLocal(): void;
}

export function setupPointer(
	host: ClientHost,
	onInteract: () => void
): PointerController {
	const { surface } = host;
	const state = new PointerState();
	const scrolls = new ScrollAccumulator();
	let scrollQueued = false;
	let scrollAt: Point | undefined = undefined;

	function pointOf(p: { clientX: number; clientY: number }): Point | undefined {
		const fit = host.fit();
		if (fit === undefined) return undefined;
		const r = surface.getBoundingClientRect();
		return clientToPoint(fit, p.clientX, p.clientY, {
			left: r.left,
			top: r.top,
			width: r.width,
			height: r.height,
		});
	}

	function flushScroll(): void {
		scrollQueued = false;
		const items = scrolls.drain();
		const at = scrollAt;
		scrollAt = undefined;
		for (let i = 0; i < items.length; i++) {
			const frame = state.scroll(i === 0 ? at : undefined, items[i]);
			host.sendUp({ kind: 'pointer', pointer: frame });
		}
	}

	surface.addEventListener('pointermove', (e: PointerEvent) => {
		const at = pointOf(e);
		if (at === undefined) return;
		const frame = state.move(at);
		if (frame !== undefined) host.sendUp({ kind: 'pointer', pointer: frame });
	});

	surface.addEventListener('pointerdown', (e: PointerEvent) => {
		e.preventDefault();
		onInteract();
		host.kbd.focus({ preventScroll: true });
		surface.setPointerCapture(e.pointerId);
		const at = pointOf(e);
		if (at === undefined) return;
		const btn = domButtonToHid(e.button);
		const frame = btn !== undefined ? state.press(at, btn) : state.move(at);
		if (frame !== undefined) host.sendUp({ kind: 'pointer', pointer: frame });
	});

	surface.addEventListener('pointerup', (e: PointerEvent) => {
		e.preventDefault();
		const at = pointOf(e);
		if (at === undefined) return;
		const btn = domButtonToHid(e.button);
		const frame = btn !== undefined ? state.release(at, btn) : state.move(at);
		if (frame !== undefined) host.sendUp({ kind: 'pointer', pointer: frame });
	});

	surface.addEventListener('pointercancel', () => {
		host.releaseAll();
	});

	surface.addEventListener('contextmenu', (e: MouseEvent) =>
		e.preventDefault()
	);

	surface.addEventListener(
		'wheel',
		(e: WheelEvent) => {
			e.preventDefault();
			const fit = host.fit();
			if (fit === undefined) return;
			const rect = surface.getBoundingClientRect();
			const at = clientToPoint(fit, e.clientX, e.clientY, {
				left: rect.left,
				top: rect.top,
				width: rect.width,
				height: rect.height,
			});
			scrollAt = at;
			scrolls.add(
				{ deltaX: e.deltaX, deltaY: e.deltaY, deltaMode: e.deltaMode },
				fit,
				rect.width
			);
			if (!scrollQueued) {
				scrollQueued = true;
				requestAnimationFrame(flushScroll);
			}
		},
		{ passive: false }
	);

	return {
		resetLocal() {
			state.reset();
			scrolls.reset();
			scrollAt = undefined;
		},
	};
}
