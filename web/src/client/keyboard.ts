// DOM keyboard, paste, and text-input bridge over the physical HID KeyboardState machine.

import type { Up } from '../wire/types.ts';
import type { ClientHost } from './app.ts';
import { readPasteSelection, type ClipboardController } from './clipboard.ts';
import { KeyboardState, type DomKeyEvent } from './keyboard-state.ts';

/** Maximum time to wait for a browser `paste` event after deferring Cmd/Ctrl+V. */
const PASTE_WAIT_MS = 150;

/** Window to suppress duplicate `insertText` events fired immediately after `compositionend`. */
const COMPOSITION_DEDUP_MS = 50;

function toDomKeyEvent(e: KeyboardEvent): DomKeyEvent {
	return {
		code: e.code,
		key: e.key,
		repeat: e.repeat,
		isComposing: e.isComposing,
		ctrlKey: e.ctrlKey,
		shiftKey: e.shiftKey,
		altKey: e.altKey,
		metaKey: e.metaKey,
		capsLock: e.getModifierState('CapsLock'),
		numLock: e.getModifierState('NumLock'),
	};
}

export interface KeyboardController {
	/** Resets local held-key & paste state without sending Leave (called by host.releaseAll / reconnect). */
	resetLocal(): void;
}

export function setupKeyboard(
	host: ClientHost,
	clipboard: ClipboardController,
	onInteract: () => void
): KeyboardController {
	const { kbd, surface, isMac } = host;
	const state = new KeyboardState(isMac);
	let pasteTimer: number | undefined = undefined;
	let lastComposition:
		| { readonly text: string; readonly at: number }
		| undefined = undefined;

	function clearPasteTimer(): void {
		if (pasteTimer !== undefined) {
			window.clearTimeout(pasteTimer);
			pasteTimer = undefined;
		}
	}

	function emit(ups: readonly Up[]): void {
		for (const up of ups) host.sendUp(up);
	}

	function onKeyDown(e: KeyboardEvent): void {
		if (!e.isComposing) onInteract();
		const res = state.keyDown(toDomKeyEvent(e));
		emit(res.ups);
		if (res.consumed) {
			e.preventDefault();
		} else if (state.hasPendingPaste) {
			clearPasteTimer();
			const gen = state.pasteGeneration;
			pasteTimer = window.setTimeout(() => {
				pasteTimer = undefined;
				emit(state.flushAwaitingPaste(gen));
			}, PASTE_WAIT_MS);
		}
	}

	function onKeyUp(e: KeyboardEvent): void {
		if (e.isComposing) return;
		e.preventDefault();
		const ups = state.keyUp(toDomKeyEvent(e));
		if (!state.hasPendingPaste) clearPasteTimer();
		emit(ups);
	}

	for (const target of [kbd, surface]) {
		target.addEventListener('keydown', onKeyDown);
		target.addEventListener('keyup', onKeyUp);
	}

	// Browser paste event: read canonical Selection (including async image -> PNG)
	// while KeyboardState queues any keys typed in the meantime so order never scrambles.
	async function handlePaste(
		dt: DataTransfer,
		generation: number
	): Promise<void> {
		try {
			const selection = await readPasteSelection(dt);
			if (generation !== state.pasteGeneration) return;
			if (selection !== undefined) {
				clipboard.noteLocal(selection);
				host.sendUp({ kind: 'selection', selection });
			}
		} catch (err) {
			console.warn('[skiff] paste read failed', err);
		} finally {
			emit(state.finishPaste(generation));
		}
	}

	// Listen on document so paste succeeds even if focus briefly landed on #surface or body.
	document.addEventListener('paste', (e: ClipboardEvent) => {
		e.preventDefault();
		clearPasteTimer();
		const generation = state.beginClipboardRead();
		const dt = e.clipboardData;
		if (dt === null) {
			emit(state.finishPaste(generation));
			return;
		}
		void handlePaste(dt, generation);
	});

	// Settled IME / dictation / input-method edits travel cleanly as TextCommit / TextDelete.
	kbd.addEventListener('compositionend', (e: CompositionEvent) => {
		if (e.data.length > 0) {
			lastComposition = { text: e.data, at: performance.now() };
			emit(state.textCommit(e.data));
		}
		kbd.value = '';
	});

	kbd.addEventListener('input', (e: Event) => {
		if (!(e instanceof InputEvent) || e.isComposing) return;
		switch (e.inputType) {
			case 'insertText':
				if (e.data !== null && e.data.length > 0) {
					if (
						lastComposition !== undefined &&
						lastComposition.text === e.data &&
						performance.now() - lastComposition.at < COMPOSITION_DEDUP_MS
					) {
						lastComposition = undefined;
						break;
					}
					lastComposition = undefined;
					emit(state.textCommit(e.data));
				}
				break;
			case 'insertLineBreak':
			case 'insertParagraph':
				lastComposition = undefined;
				emit(state.textCommit('\n'));
				break;
			case 'deleteContentBackward':
				lastComposition = undefined;
				emit(state.textDelete(1, 0));
				break;
			case 'deleteContentForward':
				lastComposition = undefined;
				emit(state.textDelete(0, 1));
				break;
			default:
				break;
		}
		kbd.value = '';
	});

	window.addEventListener('blur', () => host.releaseAll());
	surface.addEventListener('focus', () => {
		kbd.focus({ preventScroll: true });
	});
	kbd.focus({ preventScroll: true });

	return {
		resetLocal() {
			clearPasteTimer();
			lastComposition = undefined;
			state.resetLocal();
		},
	};
}
