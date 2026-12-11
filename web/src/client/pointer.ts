// DOM pointer, pen/stylus, and wheel capture mapped through Fit into 1/256th picture pixels,
// PointerEvents (with full W3C buttons bitmask reconciliation), and TabletFrames.

import type { Point } from '../wire/types.ts';
import type { ClientHost } from './app.ts';
import { clientToPoint, type SurfaceRect } from './fit.ts';
import { PointerState, bitOfDomButton } from './pointer-state.ts';
import { ScrollAccumulator } from './scroll.ts';
import { TabletState, type DomPenSample } from './tablet-state.ts';

export interface PointerController {
	resetLocal(): void;
}

function toPenSample(e: PointerEvent): DomPenSample {
	return {
		clientX: e.clientX,
		clientY: e.clientY,
		pressure: e.pressure,
		tiltX: e.tiltX,
		tiltY: e.tiltY,
		altitudeAngle: e.altitudeAngle,
		azimuthAngle: e.azimuthAngle,
		twist: e.twist,
		timeStamp: e.timeStamp,
	};
}

function coalescedPenSamples(e: PointerEvent): DomPenSample[] {
	const raw =
		typeof e.getCoalescedEvents === 'function' ? e.getCoalescedEvents() : [];
	const list = raw.length > 0 ? raw : [e];
	return list.map(toPenSample);
}

export function setupPointer(
	host: ClientHost,
	onInteract: () => void
): PointerController {
	const { surface } = host;
	const state = new PointerState();
	const tablet = new TabletState();
	const scrolls = new ScrollAccumulator();
	let scrollRafId: number | undefined = undefined;
	let scrollAt: Point | undefined = undefined;
	let capturedPointerId: number | undefined = undefined;
	let capturedPenId: number | undefined = undefined;

	let cachedRect: SurfaceRect | undefined = undefined;
	const invalidateRect = (): void => {
		cachedRect = undefined;
	};
	if (typeof ResizeObserver !== 'undefined') {
		const ro = new ResizeObserver(invalidateRect);
		ro.observe(surface);
		ro.observe(document.documentElement);
	}
	window.addEventListener('resize', invalidateRect);

	function surfaceRect(): SurfaceRect {
		if (cachedRect === undefined) {
			const r = surface.getBoundingClientRect();
			cachedRect = {
				left: r.left,
				top: r.top,
				width: r.width,
				height: r.height,
			};
		}
		return cachedRect;
	}

	function pointOf(p: { clientX: number; clientY: number }): Point | undefined {
		const fit = host.fit();
		if (fit === undefined) return undefined;
		return clientToPoint(fit, p.clientX, p.clientY, surfaceRect());
	}

	function flushScroll(): void {
		if (scrollRafId !== undefined) {
			cancelAnimationFrame(scrollRafId);
			scrollRafId = undefined;
		}
		const items = scrolls.drain();
		const at = scrollAt;
		scrollAt = undefined;
		for (let i = 0; i < items.length; i++) {
			const frame = state.scroll(i === 0 ? at : undefined, items[i]);
			host.sendUp({ kind: 'pointer', pointer: frame });
		}
	}

	function flushScrollIfQueued(): void {
		if (scrollRafId !== undefined) flushScroll();
	}

	function emitPen(kind: 'move' | 'down' | 'up', e: PointerEvent): void {
		const fit = host.fit();
		if (fit === undefined) return;
		const frames = tablet.handle(
			kind,
			e.button,
			e.buttons,
			coalescedPenSamples(e),
			fit,
			surfaceRect()
		);
		for (const frame of frames) {
			host.sendUp({ kind: 'tablet', tablet: frame });
		}
	}

	function leavePenProximity(): void {
		const frame = tablet.proximityOut();
		if (frame !== undefined) {
			host.sendUp({ kind: 'tablet', tablet: frame });
		}
	}

	surface.addEventListener('pointermove', (e: PointerEvent) => {
		if (!e.isPrimary) return;
		if (e.pointerType === 'pen') {
			emitPen('move', e);
			return;
		}
		const at = pointOf(e);
		if (at === undefined) return;
		const frame = state.reconcile(at, e.buttons);
		if (frame !== undefined) host.sendUp({ kind: 'pointer', pointer: frame });
	});

	surface.addEventListener('pointerdown', (e: PointerEvent) => {
		if (!e.isPrimary) return;
		e.preventDefault();
		onInteract();
		flushScrollIfQueued();

		if (e.pointerType === 'pen') {
			// Do not focus #kbd on pen down so iPadOS/Android does not raise the on-screen keyboard.
			try {
				surface.setPointerCapture(e.pointerId);
				capturedPenId = e.pointerId;
			} catch {
				// Ignore NotFoundError on synthetic or already-ended pointers.
			}
			emitPen('down', e);
			return;
		}

		host.kbd.focus({ preventScroll: true });
		try {
			surface.setPointerCapture(e.pointerId);
			capturedPointerId = e.pointerId;
		} catch {
			// Ignore NotFoundError on synthetic or already-ended pointers.
		}
		const at = pointOf(e);
		if (at === undefined) return;
		const mask = e.buttons | bitOfDomButton(e.button);
		const frame = state.reconcile(at, mask);
		if (frame !== undefined) host.sendUp({ kind: 'pointer', pointer: frame });
	});

	surface.addEventListener('pointerup', (e: PointerEvent) => {
		if (!e.isPrimary) return;
		e.preventDefault();
		flushScrollIfQueued();

		if (e.pointerType === 'pen') {
			if (capturedPenId === e.pointerId) capturedPenId = undefined;
			emitPen('up', e);
			return;
		}

		const mask = e.buttons & ~bitOfDomButton(e.button);
		if (capturedPointerId === e.pointerId && mask === 0) {
			capturedPointerId = undefined;
		}
		const at = pointOf(e);
		if (at === undefined) return;
		const frame = state.reconcile(at, mask);
		if (frame !== undefined) host.sendUp({ kind: 'pointer', pointer: frame });
	});

	for (const type of ['pointerleave', 'pointerout'] as const) {
		surface.addEventListener(type, (e: PointerEvent) => {
			if (e.pointerType === 'pen' && e.isPrimary && !tablet.tipDown) {
				leavePenProximity();
			}
		});
	}

	surface.addEventListener('pointercancel', (e: PointerEvent) => {
		if (!e.isPrimary) return;
		if (e.pointerType === 'pen') {
			if (capturedPenId === e.pointerId) capturedPenId = undefined;
			leavePenProximity();
			return;
		}
		if (capturedPointerId === e.pointerId) capturedPointerId = undefined;
		const frame = state.releaseAllHeld();
		if (frame !== undefined) host.sendUp({ kind: 'pointer', pointer: frame });
	});

	surface.addEventListener('lostpointercapture', (e: PointerEvent) => {
		if (e.pointerType === 'pen') {
			if (capturedPenId === e.pointerId) {
				capturedPenId = undefined;
				leavePenProximity();
			}
			return;
		}
		if (e.isPrimary || capturedPointerId === e.pointerId) {
			capturedPointerId = undefined;
			const frame = state.releaseAllHeld();
			if (frame !== undefined) host.sendUp({ kind: 'pointer', pointer: frame });
		}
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
			const rect = surfaceRect();
			const at = clientToPoint(fit, e.clientX, e.clientY, rect);
			scrollAt = at;
			scrolls.add(
				{ deltaX: e.deltaX, deltaY: e.deltaY, deltaMode: e.deltaMode },
				fit,
				rect.width
			);
			scrollRafId ??= requestAnimationFrame(flushScroll);
		},
		{ passive: false }
	);

	return {
		resetLocal() {
			if (scrollRafId !== undefined) {
				cancelAnimationFrame(scrollRafId);
				scrollRafId = undefined;
			}
			state.reset();
			tablet.reset();
			scrolls.reset();
			scrollAt = undefined;
			capturedPointerId = undefined;
			capturedPenId = undefined;
		},
	};
}
