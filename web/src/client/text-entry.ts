// Local editing for sources that type a stream of individual keystrokes.
// Only an explicit Paste can forward the draft to the current session.

import { button, el, textarea, type ClientHost } from './app.ts';
import { textPaste } from './keyboard-state.ts';

export interface TextEntry {
	setAvailable(available: boolean): void;
	readonly review: (text: string) => void;
}

export function setupTextEntry(host: ClientHost): TextEntry {
	const dialog = el('text-entry');
	if (!(dialog instanceof HTMLDialogElement)) {
		throw new Error('skiff: #text-entry is not a dialog');
	}
	const open = button('text-btn');
	const paste = button('paste-draft');
	const draft = textarea('draft');
	let composing = false;
	let original: string | undefined = undefined;
	open.disabled = true;

	function update(): void {
		draft.setCustomValidity('');
		paste.disabled = composing || draft.textLength === 0;
	}

	function clear(): void {
		original = undefined;
		composing = false;
		draft.value = '';
		update();
	}

	const review = (text: string): void => {
		if (
			open.disabled ||
			dialog.open ||
			!document.hasFocus() ||
			document.hidden
		) {
			return;
		}
		// No key, pointer or pending clipboard work may straddle a local edit.
		host.releaseAll();
		original = text;
		draft.value = text;
		update();
		dialog.showModal();
	};

	open.addEventListener('click', (e) => {
		e.stopPropagation(); // The toolbar normally refocuses #kbd after a click.
		review('');
	});
	// The textarea normalizes CRLF and lone CR to LF. Keep an untouched bulk
	// insertion byte-for-byte, but use the edited value after any changes.
	draft.addEventListener('beforeinput', (e) => {
		original =
			e.data?.includes('\r') === true &&
			draft.selectionStart === 0 &&
			draft.selectionEnd === draft.textLength
				? e.data
				: undefined;
	});
	draft.addEventListener('input', update);
	draft.addEventListener('compositionstart', () => {
		composing = true;
		update();
	});
	draft.addEventListener('compositionend', () => {
		composing = false;
		update();
	});
	paste.addEventListener('click', () => {
		if (
			!dialog.open ||
			open.disabled ||
			composing ||
			!document.hasFocus() ||
			document.hidden
		) {
			return;
		}
		const value = draft.value;
		const text =
			original?.replaceAll(/\r\n?/g, '\n') === value ? original : value;
		const up = textPaste(text);
		if (up === undefined) {
			draft.setCustomValidity(
				'Use valid Unicode text up to 16 MiB without NUL characters.'
			);
			draft.reportValidity();
			return;
		}
		host.sendUp(up);
		dialog.close();
	});
	button('cancel-draft').addEventListener('click', () => dialog.close());
	dialog.addEventListener('close', () => {
		if (dialog.open) return;
		clear();
		if (!open.disabled && document.hasFocus()) {
			host.kbd.focus({ preventScroll: true });
		}
	});

	return {
		review,
		setAvailable(available) {
			open.disabled = !available;
			if (!available) {
				dialog.close();
				clear();
			}
		},
	};
}
