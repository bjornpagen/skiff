// Pure pointer held-button and position state machine.
// Guarantees the daemon never sees a double-press, spurious release, or empty PointerFrame.

import type { Button, Point, PointerFrame, Scroll } from '../wire/index.ts';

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

	move(at: Point): PointerFrame | undefined {
		if (samePoint(this.#lastAt, at)) return undefined;
		this.#lastAt = at;
		return { at, buttons: [] };
	}

	press(at: Point, button: Button): PointerFrame | undefined {
		const moved = !samePoint(this.#lastAt, at);
		this.#lastAt = at;
		if (this.#held.has(button)) {
			return moved ? { at, buttons: [] } : undefined;
		}
		this.#held.add(button);
		return {
			...(moved ? { at } : {}),
			buttons: [{ button, state: 'pressed' }],
		};
	}

	release(at: Point, button: Button): PointerFrame | undefined {
		const moved = !samePoint(this.#lastAt, at);
		this.#lastAt = at;
		if (!this.#held.has(button)) {
			return moved ? { at, buttons: [] } : undefined;
		}
		this.#held.delete(button);
		return {
			...(moved ? { at } : {}),
			buttons: [{ button, state: 'released' }],
		};
	}

	scroll(at: Point | undefined, scroll: Scroll): PointerFrame {
		const nextAt =
			at !== undefined && !samePoint(this.#lastAt, at) ? at : undefined;
		if (at !== undefined) this.#lastAt = at;
		return {
			...(nextAt !== undefined ? { at: nextAt } : {}),
			buttons: [],
			scroll,
		};
	}

	/** Clears local held buttons and last position (paired with sending Up.leave or session reset). */
	reset(): void {
		this.#held.clear();
		this.#lastAt = undefined;
	}
}
