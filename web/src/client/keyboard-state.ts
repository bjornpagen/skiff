// Physical 144-key USB HID keyboard state machine (browser-free).
// Enforces every daemon InputState invariant:
// - KeyboardEnter is sent before the first Key after start or Leave, strictly excluding
//   the pressing key itself and its modifier family so modifier-first presses never double-press.
// - OS-swallowed keyups, repeat-before-press, opposite-side synthesized modifier releases,
//   and macOS Meta keyup swallowing are reconciled before reaching the wire.
// - Paste shortcuts hold and queue subsequent key events in order until clipboard read completes.

import {
	keyFromDomCode,
	type KeyUsage,
	type Lock,
	type Up,
} from '../wire/index.ts';

export interface DomKeyEvent {
	readonly code: string;
	readonly key: string;
	readonly repeat: boolean;
	readonly isComposing: boolean;
	readonly ctrlKey: boolean;
	readonly shiftKey: boolean;
	readonly altKey: boolean;
	readonly metaKey: boolean;
	readonly capsLock: boolean;
	readonly numLock: boolean;
}

export type ModFamily = 'ctrl' | 'shift' | 'alt' | 'meta';

const MOD_FAMILIES: readonly ModFamily[] = ['ctrl', 'shift', 'alt', 'meta'];

const LEFT_MOD: Readonly<Record<ModFamily, KeyUsage>> = {
	ctrl: 'ControlLeft',
	shift: 'ShiftLeft',
	alt: 'AltLeft',
	meta: 'MetaLeft',
};

const MAX_TEXT_COMMIT_BYTES = 4096;
const MAX_TEXT_DELETE_SIDE = 1024;

export function familyOf(usage: KeyUsage): ModFamily | undefined {
	switch (usage) {
		case 'ControlLeft':
		case 'ControlRight':
			return 'ctrl';
		case 'ShiftLeft':
		case 'ShiftRight':
			return 'shift';
		case 'AltLeft':
		case 'AltRight':
			return 'alt';
		case 'MetaLeft':
		case 'MetaRight':
			return 'meta';
		default:
			return undefined;
	}
}

export function isModifierKey(usage: KeyUsage): boolean {
	return familyOf(usage) !== undefined;
}

function flagOf(e: DomKeyEvent, family: ModFamily): boolean {
	switch (family) {
		case 'ctrl':
			return e.ctrlKey;
		case 'shift':
			return e.shiftKey;
		case 'alt':
			return e.altKey;
		case 'meta':
			return e.metaKey;
	}
}

type QueuedKeyEvent =
	| { readonly kind: 'down'; readonly event: DomKeyEvent }
	| { readonly kind: 'up'; readonly event: DomKeyEvent };

type PendingPaste =
	| { readonly s: 'none' }
	| {
			readonly s: 'awaitingPaste';
			readonly trigger: KeyUsage;
			readonly queued: QueuedKeyEvent[];
	  }
	| {
			readonly s: 'readingClipboard';
			readonly queued: QueuedKeyEvent[];
	  };

const NO_PASTE: PendingPaste = { s: 'none' };

export interface KeyDownResult {
	/** Whether the DOM event should be preventDefault'd (false while deferring for browser paste). */
	readonly consumed: boolean;
	readonly ups: readonly Up[];
}

export function chunkTextCommit(text: string): string[] {
	const clean = text.replaceAll('\0', '');
	if (clean.length === 0) return [];
	const chunks: string[] = [];
	let start = 0;
	let bytes = 0;
	for (let i = 0; i < clean.length;) {
		const c = clean.charCodeAt(i);
		let step = 1;
		let charBytes = 3;
		if (c < 0x80) {
			charBytes = 1;
		} else if (c < 0x800) {
			charBytes = 2;
		} else if (c >= 0xd800 && c <= 0xdbff && i + 1 < clean.length) {
			const next = clean.charCodeAt(i + 1);
			if (next >= 0xdc00 && next <= 0xdfff) {
				step = 2;
				charBytes = 4;
			}
		}
		if (bytes + charBytes > MAX_TEXT_COMMIT_BYTES && i > start) {
			chunks.push(clean.slice(start, i));
			start = i;
			bytes = 0;
		}
		bytes += charBytes;
		i += step;
	}
	if (start < clean.length) chunks.push(clean.slice(start));
	return chunks;
}

export class KeyboardState {
	readonly #isMac: boolean;
	#entered = false;
	readonly #held = new Set<KeyUsage>();
	readonly #enteredMods = new Map<ModFamily, KeyUsage>();
	#paste: PendingPaste = NO_PASTE;
	#pasteGen = 0;

	constructor(isMac: boolean) {
		this.#isMac = isMac;
	}

	get pasteGeneration(): number {
		return this.#pasteGen;
	}

	get hasPendingPaste(): boolean {
		return this.#paste.s !== 'none';
	}

	/** Processes a keydown, optionally deferring a paste shortcut to let the browser fire `paste`. */
	keyDown(e: DomKeyEvent, allowPasteDefer = true): KeyDownResult {
		if (e.isComposing) return { consumed: false, ups: [] };
		const usage = keyFromDomCode(e.code);
		if (usage === undefined) return { consumed: false, ups: [] };

		if (this.#paste.s !== 'none') {
			this.#paste.queued.push({ kind: 'down', event: e });
			return { consumed: true, ups: [] };
		}

		if (allowPasteDefer && this.#isPasteShortcut(e)) {
			this.#paste = {
				s: 'awaitingPaste',
				trigger: usage,
				queued: [{ kind: 'down', event: e }],
			};
			return { consumed: false, ups: [] };
		}

		const ups: Up[] = [];
		this.#applyKeyDown(e, usage, ups);
		return { consumed: true, ups };
	}

	keyUp(e: DomKeyEvent): readonly Up[] {
		const usage = keyFromDomCode(e.code);
		if (usage === undefined) return [];

		if (this.#paste.s === 'readingClipboard') {
			this.#paste.queued.push({ kind: 'up', event: e });
			return [];
		}
		if (this.#paste.s === 'awaitingPaste') {
			this.#paste.queued.push({ kind: 'up', event: e });
			// If the paste trigger releases before any browser paste event fired, flush now.
			if (this.#paste.trigger === usage) {
				return this.#flushQueuedPaste();
			}
			return [];
		}

		const ups: Up[] = [];
		this.#applyKeyUp(e, usage, ups);
		return ups;
	}

	/** Marks that the browser's `paste` event fired and async clipboard conversion is starting. */
	beginClipboardRead(): number {
		if (this.#paste.s === 'awaitingPaste') {
			this.#paste = { s: 'readingClipboard', queued: this.#paste.queued };
		}
		return this.#pasteGen;
	}

	/** Flushes queued key events in order once clipboard reading settles (ignored if stale). */
	finishPaste(generation: number): readonly Up[] {
		if (generation !== this.#pasteGen) return [];
		return this.#flushQueuedPaste();
	}

	textCommit(text: string): readonly Up[] {
		return chunkTextCommit(text).map((chunk) => ({
			kind: 'textCommit',
			textCommit: { text: chunk },
		}));
	}

	textDelete(before: number, after: number): readonly Up[] {
		const b = Math.max(0, Math.min(MAX_TEXT_DELETE_SIDE, Math.trunc(before)));
		const a = Math.max(0, Math.min(MAX_TEXT_DELETE_SIDE, Math.trunc(after)));
		if (b + a === 0) return [];
		return [{ kind: 'textDelete', textDelete: { before: b, after: a } }];
	}

	/** Releases focus and clears all held/queued state, returning `Up.leave`. */
	leave(): Up {
		this.resetLocal();
		return { kind: 'leave' };
	}

	/** Clears local tracking without emitting `Up.leave` (e.g. session closed or coordinated leave). */
	resetLocal(): void {
		this.#entered = false;
		this.#held.clear();
		this.#enteredMods.clear();
		this.#paste = NO_PASTE;
		this.#pasteGen++;
	}

	#isPasteShortcut(e: DomKeyEvent): boolean {
		if (e.repeat || e.altKey) return false;
		const accel = this.#isMac ? e.metaKey : e.ctrlKey;
		if (!accel) return false;
		return e.key === 'v' || e.key === 'V';
	}

	#flushQueuedPaste(): readonly Up[] {
		if (this.#paste.s === 'none') return [];
		const queued = this.#paste.queued;
		this.#paste = NO_PASTE;
		const ups: Up[] = [];
		for (const item of queued) {
			const usage = keyFromDomCode(item.event.code);
			if (usage === undefined) continue;
			if (item.kind === 'down') {
				this.#applyKeyDown(item.event, usage, ups);
			} else {
				this.#applyKeyUp(item.event, usage, ups);
			}
		}
		return ups;
	}

	#reconcileEnteredMods(
		e: DomKeyEvent,
		skipFamily: ModFamily | undefined,
		ups: Up[]
	): void {
		for (const [family, synthUsage] of this.#enteredMods.entries()) {
			if (family === skipFamily) continue;
			if (!flagOf(e, family)) {
				this.#enteredMods.delete(family);
				if (this.#held.delete(synthUsage)) {
					if (this.#isMac && family === 'meta') {
						this.#releaseNonModifiers(ups);
					}
					ups.push({
						kind: 'key',
						key: { usage: synthUsage, state: 'released' },
					});
				}
			}
		}
	}

	#releaseNonModifiers(ups: Up[]): void {
		for (const held of this.#held) {
			if (!isModifierKey(held)) {
				this.#held.delete(held);
				ups.push({ kind: 'key', key: { usage: held, state: 'released' } });
			}
		}
	}

	#applyKeyDown(e: DomKeyEvent, usage: KeyUsage, ups: Up[]): void {
		const ownFamily = familyOf(usage);
		if (!this.#entered) {
			const pressed: KeyUsage[] = [];
			for (const family of MOD_FAMILIES) {
				if (family === ownFamily) continue;
				if (flagOf(e, family)) {
					const mod = LEFT_MOD[family];
					pressed.push(mod);
					this.#held.add(mod);
					this.#enteredMods.set(family, mod);
				}
			}
			const locked: Lock[] = [];
			if (e.capsLock) locked.push('caps');
			if (e.numLock) locked.push('num');
			this.#entered = true;
			ups.push({
				kind: 'keyboardEnter',
				keyboardEnter: { pressed, locked },
			});
		} else {
			this.#reconcileEnteredMods(e, ownFamily, ups);
			// Explicit non-repeat press of a modifier family replaces any synthesized entry for that family.
			if (!e.repeat && ownFamily !== undefined) {
				const synth = this.#enteredMods.get(ownFamily);
				if (synth !== undefined && synth !== usage) {
					this.#enteredMods.delete(ownFamily);
					if (this.#held.delete(synth)) {
						ups.push({ kind: 'key', key: { usage: synth, state: 'released' } });
					}
				}
			}
		}

		if (e.repeat) {
			if (this.#held.has(usage)) {
				ups.push({ kind: 'key', key: { usage, state: 'repeated' } });
			} else {
				this.#held.add(usage);
				ups.push({ kind: 'key', key: { usage, state: 'pressed' } });
			}
			return;
		}

		if (this.#held.has(usage)) {
			// OS swallowed the prior keyup: release cleanly before pressing again.
			if (
				ownFamily !== undefined &&
				this.#enteredMods.get(ownFamily) === usage
			) {
				this.#enteredMods.delete(ownFamily);
			}
			ups.push({ kind: 'key', key: { usage, state: 'released' } });
			ups.push({ kind: 'key', key: { usage, state: 'pressed' } });
			return;
		}

		this.#held.add(usage);
		ups.push({ kind: 'key', key: { usage, state: 'pressed' } });
	}

	#applyKeyUp(e: DomKeyEvent, usage: KeyUsage, ups: Up[]): void {
		if (!this.#entered) return;
		const ownFamily = familyOf(usage);

		if (this.#held.has(usage)) {
			// macOS swallows keyups of non-modifier keys released while Command is held.
			if (this.#isMac && ownFamily === 'meta') {
				this.#releaseNonModifiers(ups);
			}
			this.#held.delete(usage);
			if (
				ownFamily !== undefined &&
				this.#enteredMods.get(ownFamily) === usage
			) {
				this.#enteredMods.delete(ownFamily);
			}
			ups.push({ kind: 'key', key: { usage, state: 'released' } });
		} else if (ownFamily !== undefined) {
			// Opposite-side release of a modifier synthesized in KeyboardEnter (e.g. ShiftRight for ShiftLeft).
			const synth = this.#enteredMods.get(ownFamily);
			if (synth !== undefined && this.#held.has(synth)) {
				if (this.#isMac && ownFamily === 'meta') {
					this.#releaseNonModifiers(ups);
				}
				this.#enteredMods.delete(ownFamily);
				this.#held.delete(synth);
				ups.push({ kind: 'key', key: { usage: synth, state: 'released' } });
			}
		}

		this.#reconcileEnteredMods(e, undefined, ups);
	}
}
