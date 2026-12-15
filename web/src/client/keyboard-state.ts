// Physical 144-key USB HID keyboard state machine (browser-free).
// Enforces every daemon InputState invariant:
// - KeyboardEnter is sent before the first Key after start or Leave, strictly excluding
//   the pressing key itself and its modifier family so modifier-first presses never double-press.
// - OS-swallowed keyups, repeat-before-press, opposite-side synthesized modifier releases,
//   and macOS Meta keyup swallowing are reconciled before reaching the wire.
// - Paste shortcuts hold and queue subsequent key events in order until clipboard read completes.

import { MAX_SELECTION_BYTES } from '../wire/errors.ts';
import { keyFromDomCode, type KeyUsage } from '../wire/keys.ts';
import type { Lock, TextDelete, Up } from '../wire/types.ts';
import { utf8ByteLen } from './clipboard-codec.ts';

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
	| { readonly kind: 'up'; readonly event: DomKeyEvent }
	| { readonly kind: 'paste'; readonly up: Up };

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

/** One native paste, never a sequence of Return/Tab keystrokes. Reject lossy
 * UTF-8 conversions and invalid payloads here, before they can close the socket. */
export function textPaste(text: string): Up | undefined {
	if (
		text.length === 0 ||
		text.length > MAX_SELECTION_BYTES ||
		/[\0\uD800-\uDFFF]/u.test(text) ||
		utf8ByteLen(text) > MAX_SELECTION_BYTES
	) {
		return undefined;
	}
	return {
		kind: 'deliver',
		deliver: { payload: { kind: 'text', text }, submit: false },
	};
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
			this.#pasteGen++;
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
		if (e.isComposing) return [];
		const usage = keyFromDomCode(e.code);
		if (usage === undefined) return [];

		if (this.#paste.s === 'readingClipboard') {
			this.#paste.queued.push({ kind: 'up', event: e });
			return [];
		}
		if (this.#paste.s === 'awaitingPaste') {
			this.#paste.queued.push({ kind: 'up', event: e });
			// If the paste trigger or its accelerator modifier releases before any browser
			// paste event fired (e.g. macOS swallows KeyV keyup while Meta is held), flush now.
			const accelFamily: ModFamily = this.#isMac ? 'meta' : 'ctrl';
			if (this.#paste.trigger === usage || familyOf(usage) === accelFamily) {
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
		} else if (this.#paste.s === 'none') {
			// A menu paste also needs an ordering barrier during image conversion.
			this.#pasteGen++;
			this.#paste = { s: 'readingClipboard', queued: [] };
		}
		return this.#pasteGen;
	}

	/** Bounded safety flush if a browser `paste` event never arrives for `awaitingPaste`. */
	flushAwaitingPaste(generation: number): readonly Up[] {
		if (generation !== this.#pasteGen || this.#paste.s !== 'awaitingPaste') {
			return [];
		}
		return this.#flushQueuedPaste();
	}

	/** Flushes queued key events in order once clipboard reading settles (ignored if stale). */
	finishPaste(generation: number): readonly Up[] {
		if (generation !== this.#pasteGen) return [];
		return this.#flushQueuedPaste();
	}

	/** The host chooses the paste chord. Swallow just the deferred V, retaining
	 * modifier releases and any following keys. A menu/voice paste has no V. */
	pasteText(text: string): readonly Up[] {
		const up = textPaste(text);
		if (this.#paste.s === 'readingClipboard') {
			if (up !== undefined) this.#paste.queued.push({ kind: 'paste', up });
			return [];
		}
		if (this.#paste.s === 'awaitingPaste') this.#paste.queued.shift();
		const tail = this.#flushQueuedPaste();
		return up === undefined ? tail : [up, ...tail];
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
		if (b === 0 && a === 0) return [];
		const textDelete: TextDelete =
			b > 0 && a > 0
				? { is: 'both', before: b, after: a }
				: b > 0
					? { is: 'before', count: b }
					: { is: 'after', count: a };
		return [{ kind: 'textDelete', textDelete }];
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
		if (e.repeat || e.altKey || e.shiftKey) return false;
		if (this.#isMac) {
			if (!e.metaKey || e.ctrlKey) return false;
		} else {
			if (!e.ctrlKey || e.metaKey) return false;
		}
		return e.key === 'v' || e.key === 'V';
	}

	#flushQueuedPaste(): readonly Up[] {
		if (this.#paste.s === 'none') return [];
		const queued = this.#paste.queued;
		this.#paste = NO_PASTE;
		const ups: Up[] = [];
		for (const item of queued) {
			if (item.kind === 'paste') {
				ups.push(item.up);
				continue;
			}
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

	#reconcileHeldMods(
		e: DomKeyEvent,
		skipFamily: ModFamily | undefined,
		ups: Up[]
	): void {
		const stale: KeyUsage[] = [];
		let releaseMeta = false;
		for (const held of this.#held) {
			const family = familyOf(held);
			if (family === undefined || family === skipFamily) continue;
			if (!flagOf(e, family)) {
				stale.push(held);
				if (this.#isMac && family === 'meta') {
					releaseMeta = true;
				}
			}
		}
		if (stale.length === 0) return;
		if (releaseMeta) {
			this.#releaseNonModifiers(ups);
		}
		for (const mod of stale) {
			if (this.#held.delete(mod)) {
				const family = familyOf(mod);
				if (family !== undefined && this.#enteredMods.get(family) === mod) {
					this.#enteredMods.delete(family);
				}
				ups.push({
					kind: 'key',
					key: { usage: mod, state: 'released' },
				});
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
			// Browsers toggle getModifierState('CapsLock'/'NumLock') to the post-press state
			// on the keydown event itself; send the pre-press lock state in KeyboardEnter so
			// the following Key(pressed) toggles the daemon to match rather than inverting it.
			const capsBefore =
				usage === 'CapsLock' && !e.repeat ? !e.capsLock : e.capsLock;
			const numBefore =
				usage === 'NumLock' && !e.repeat ? !e.numLock : e.numLock;
			const locked: Lock[] = [];
			if (capsBefore) locked.push('caps');
			if (numBefore) locked.push('num');
			this.#entered = true;
			ups.push({
				kind: 'keyboardEnter',
				keyboardEnter: { pressed, locked },
			});
		} else {
			this.#reconcileHeldMods(e, ownFamily, ups);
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

		this.#reconcileHeldMods(e, undefined, ups);
	}
}
