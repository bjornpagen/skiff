// Pure pointer held-button and position state machine.
// Reconciles the full W3C PointerEvent.buttons bitmask so chorded clicks (e.g. LMB+RMB)
// never leave buttons stuck, and guarantees no double-press, spurious release, or empty event.

import type {
	Button,
	ButtonChange,
	Point,
	PointerEvent as WirePointerEvent,
	Scroll,
} from '../wire/types.ts';

/** W3C MouseEvent.buttons bitmask <-> USB HID Button (page 0x09). */
const BUTTON_BITS: readonly (readonly [number, Button])[] = [
	[1, 'primary'],
	[2, 'secondary'],
	[4, 'tertiary'],
	[8, 'back'],
	[16, 'forward'],
];

/** Maps DOM MouseEvent.button (0..4) to USB HID Button (page 0x09). */
export function domButtonToHid(domButton: number): Button | undefined {
	switch (domButton) {
		case 0:
			return 'primary';
		case 1:
			return 'tertiary';
		case 2:
			return 'secondary';
		case 3:
			return 'back';
		case 4:
			return 'forward';
		default:
			return undefined;
	}
}

/** Maps DOM MouseEvent.button (0..4) to its W3C MouseEvent.buttons bit, or 0 if unknown. */
export function bitOfDomButton(domButton: number): number {
	switch (domButton) {
		case 0:
			return 1;
		case 1:
			return 4;
		case 2:
			return 2;
		case 3:
			return 8;
		case 4:
			return 16;
		default:
			return 0;
	}
}

function samePoint(a: Point | undefined, b: Point): boolean {
	return a !== undefined && a.x === b.x && a.y === b.y;
}

export class PointerState {
	readonly #held = new Set<Button>();
	#lastAt: Point | undefined = undefined;

	get heldCount(): number {
		return this.#held.size;
	}

	hasHeld(button: Button): boolean {
		return this.#held.has(button);
	}

	/** Reconciles position and the full W3C `buttons` bitmask against locally held buttons. */
	reconcile(at: Point, buttonsMask: number): WirePointerEvent | undefined {
		const moved = !samePoint(this.#lastAt, at);
		this.#lastAt = at;
		const buttons: ButtonChange[] = [];
		for (const [bit, btn] of BUTTON_BITS) {
			const down = (buttonsMask & bit) !== 0;
			if (down && !this.#held.has(btn)) {
				this.#held.add(btn);
				buttons.push({ button: btn, state: 'pressed' });
			} else if (!down && this.#held.has(btn)) {
				this.#held.delete(btn);
				buttons.push({ button: btn, state: 'released' });
			}
		}
		if (moved) return { is: 'move', at, buttons };
		if (buttons.length > 0) return { is: 'buttons', buttons };
		return undefined;
	}

	/** Releases every currently held button (used on lostpointercapture / pointercancel). */
	releaseAllHeld(): WirePointerEvent | undefined {
		if (this.#held.size === 0) return undefined;
		const buttons: ButtonChange[] = [];
		for (const btn of this.#held) {
			buttons.push({ button: btn, state: 'released' });
		}
		this.#held.clear();
		return { is: 'buttons', buttons };
	}

	move(at: Point): WirePointerEvent | undefined {
		if (samePoint(this.#lastAt, at)) return undefined;
		this.#lastAt = at;
		return { is: 'move', at, buttons: [] };
	}

	press(at: Point, button: Button): WirePointerEvent | undefined {
		const moved = !samePoint(this.#lastAt, at);
		this.#lastAt = at;
		if (this.#held.has(button)) {
			return moved ? { is: 'move', at, buttons: [] } : undefined;
		}
		this.#held.add(button);
		const buttons: ButtonChange[] = [{ button, state: 'pressed' }];
		return moved ? { is: 'move', at, buttons } : { is: 'buttons', buttons };
	}

	release(at: Point, button: Button): WirePointerEvent | undefined {
		const moved = !samePoint(this.#lastAt, at);
		this.#lastAt = at;
		if (!this.#held.has(button)) {
			return moved ? { is: 'move', at, buttons: [] } : undefined;
		}
		this.#held.delete(button);
		const buttons: ButtonChange[] = [{ button, state: 'released' }];
		return moved ? { is: 'move', at, buttons } : { is: 'buttons', buttons };
	}

	scroll(at: Point | undefined, scroll: Scroll): WirePointerEvent {
		const nextAt =
			at !== undefined && !samePoint(this.#lastAt, at) ? at : undefined;
		if (at !== undefined) this.#lastAt = at;
		if (nextAt !== undefined) {
			return { is: 'move', at: nextAt, buttons: [], scroll };
		}
		return { is: 'scroll', scroll };
	}

	/** Clears local held buttons and last position (paired with sending Up.leave or session reset). */
	reset(): void {
		this.#held.clear();
		this.#lastAt = undefined;
	}
}
