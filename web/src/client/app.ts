// Shared main-thread client host contract and typed DOM lookup helpers.

import type { ToWorker } from '../messages.ts';
import type { Up } from '../wire/types.ts';
import type { Fit } from './fit.ts';

export interface ClientHost {
	/** Sends a typed protobuf Up message to the worker (fenced by active sessionId). */
	sendUp(up: Up, transfer?: Transferable[]): void;
	/** Posts a typed control/transfer message directly to the worker. */
	post(msg: ToWorker, transfer: Transferable[]): void;
	/** Releases all local input state and sends Up.leave to the daemon. */
	releaseAll(): void;
	/** Current fitted layout of the remote picture, or undefined before first picture. */
	fit(): Fit | undefined;
	readonly surface: HTMLElement;
	readonly kbd: HTMLTextAreaElement;
	readonly tools: HTMLElement;
	readonly isMac: boolean;
}

export function el(id: string): HTMLElement {
	const e = document.getElementById(id);
	if (e === null) throw new Error(`skiff: #${id} is missing from index.html`);
	return e;
}

export function textarea(id: string): HTMLTextAreaElement {
	const e = el(id);
	if (!(e instanceof HTMLTextAreaElement)) {
		throw new Error(`skiff: #${id} is not a text area in index.html`);
	}
	return e;
}

export function button(id: string): HTMLButtonElement {
	const e = el(id);
	if (!(e instanceof HTMLButtonElement)) {
		throw new Error(`skiff: #${id} is not a button in index.html`);
	}
	return e;
}

export function anchor(id: string): HTMLAnchorElement {
	const e = el(id);
	if (!(e instanceof HTMLAnchorElement)) {
		throw new Error(`skiff: #${id} is not an anchor in index.html`);
	}
	return e;
}

export function context2d(canvas: HTMLCanvasElement): CanvasRenderingContext2D {
	const ctx = canvas.getContext('2d');
	if (ctx === null) throw new Error('skiff: a canvas without a 2D context');
	return ctx;
}
