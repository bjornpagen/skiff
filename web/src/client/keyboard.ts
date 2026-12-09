// DOM keyboard, paste, and text-input bridge over the physical HID KeyboardState machine.

import type { Up } from '../wire/index.ts';
import type { ClientHost } from './app.ts';
import { readPasteSelection, type ClipboardController } from './clipboard.ts';
import { KeyboardState, type DomKeyEvent } from './keyboard-state.ts';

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

	function emit(ups: readonly Up[]): void {
		for (const up of ups) host.sendUp(up);
	}

	function onKeyDown(e: KeyboardEvent): void {
		if (!e.isComposing) onInteract();
		const res = state.keyDown(toDomKeyEvent(e));
		emit(res.ups);
		if (res.consumed) e.preventDefault();
	}

	function onKeyUp(e: KeyboardEvent): void {
		e.preventDefault();
		emit(state.keyUp(toDomKeyEvent(e)));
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
			console.warn('[voxl] paste read failed', err);
		} finally {
			emit(state.finishPaste(generation));
		}
	}

	kbd.addEventListener('paste', (e: ClipboardEvent) => {
		e.preventDefault();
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
		if (e.data.length > 0) emit(state.textCommit(e.data));
		kbd.value = '';
	});

	kbd.addEventListener('input', (e: Event) => {
		if (!(e instanceof InputEvent) || e.isComposing) return;
		switch (e.inputType) {
			case 'insertText':
				if (e.data !== null && e.data.length > 0) {
					emit(state.textCommit(e.data));
				}
				break;
			case 'insertLineBreak':
			case 'insertParagraph':
				emit(state.textCommit('\n'));
				break;
			case 'deleteContentBackward':
				emit(state.textDelete(1, 0));
				break;
			case 'deleteContentForward':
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
			state.resetLocal();
		},
	};
}
