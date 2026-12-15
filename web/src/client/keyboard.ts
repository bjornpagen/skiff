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
	onInteract: () => void,
	review: (text: string) => void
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

	function focused(): boolean {
		return (
			!document.hidden &&
			document.hasFocus() &&
			host.fit() !== undefined &&
			(document.activeElement === kbd || document.activeElement === surface)
		);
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
			if (generation !== state.pasteGeneration || !focused()) return;
			if (selection !== undefined) {
				clipboard.noteLocal(selection);
				host.sendUp({ kind: 'selection', selection });
			}
		} catch (err) {
			console.warn('[skiff] paste read failed', err);
		} finally {
			if (generation === state.pasteGeneration) {
				if (focused()) emit(state.finishPaste(generation));
				else host.releaseAll();
			}
		}
	}

	// Use only the paste event's data. Voice tools and menu paste can issue one
	// without a KeyV. The desktop chooses the correct shortcut for its focus.
	function onPaste(e: ClipboardEvent): void {
		if (!focused()) return;
		e.preventDefault();
		clearPasteTimer();
		const dt = e.clipboardData;
		if (dt === null) {
			// No data to paste. Do not replay V against a stale remote clipboard.
			emit(state.pasteText(''));
			return;
		}
		// Preserve file and rich clipboard shortcuts. Without a shortcut a
		// Selection alone would never insert the text, even if HTML is offered.
		if (
			dt.types.includes('text/plain') &&
			!dt.types.includes('Files') &&
			(!dt.types.includes('text/html') || !state.hasPendingPaste)
		) {
			emit(state.pasteText(dt.getData('text/plain')));
			return;
		}
		void handlePaste(dt, state.beginClipboardRead());
	}
	for (const target of [kbd, surface]) {
		target.addEventListener('paste', onPaste);
	}

	function commit(text: string): void {
		// TextCommit turns LF into Return on X11. Review multiline edits locally
		// instead of typing potentially executable lines into a shell.
		if (/[\r\n]/.test(text)) review(text);
		else emit(state.textCommit(text));
	}

	// Chromium splits a multiline insertion into multiple input events with
	// null data for the line breaks. The cancelable beforeinput is still whole.
	kbd.addEventListener('beforeinput', (e) => {
		if (!focused() || !e.cancelable || e.isComposing || e.data === null) return;
		if (
			(e.inputType === 'insertText' ||
				e.inputType === 'insertReplacementText') &&
			/[\r\n]/.test(e.data)
		) {
			e.preventDefault();
			review(e.data);
		}
	});

	// Settled IME / dictation / input-method edits travel cleanly as TextCommit / TextDelete.
	kbd.addEventListener('compositionend', (e: CompositionEvent) => {
		if (focused() && e.data.length > 0) {
			lastComposition = { text: e.data, at: performance.now() };
			commit(e.data);
		}
		kbd.value = '';
	});

	kbd.addEventListener('input', (e: Event) => {
		if (!(e instanceof InputEvent) || e.isComposing) return;
		if (!focused()) {
			kbd.value = '';
			return;
		}
		const text = kbd.value || e.data;
		switch (e.inputType) {
			case 'insertFromPaste':
				clearPasteTimer();
				emit(state.pasteText(text ?? ''));
				break;
			case 'insertReplacementText':
			case 'insertText':
				if (text !== null && text.length > 0) {
					if (
						lastComposition?.text === text &&
						performance.now() - lastComposition.at < COMPOSITION_DEDUP_MS
					) {
						lastComposition = undefined;
						break;
					}
					lastComposition = undefined;
					commit(text);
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
	kbd.addEventListener('blur', () => {
		// Moving focus within the same page need not blur the window.
		if (state.hasPendingPaste) host.releaseAll();
	});
	surface.addEventListener('focus', () => {
		kbd.focus({ preventScroll: true });
	});
	kbd.focus({ preventScroll: true });

	return {
		resetLocal() {
			clearPasteTimer();
			lastComposition = undefined;
			kbd.value = '';
			state.resetLocal();
		},
	};
}
