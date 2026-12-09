// Screen visibility representation (ported from Swift's Sight):
// either nobody can see the surface (`hidden`), or it is visible with positive dimensions (`shown`).

import type { Size } from './fit.ts';

export type Sight =
	| { readonly kind: 'hidden' }
	| {
			readonly kind: 'shown';
			readonly viewport: Size;
			readonly dpr: number;
	  };

export const HIDDEN: Sight = { kind: 'hidden' };

export function sightOf(
	visible: boolean,
	width: number,
	height: number,
	dpr: number
): Sight {
	if (
		!visible ||
		width <= 0 ||
		height <= 0 ||
		!Number.isFinite(dpr) ||
		dpr <= 0
	) {
		return HIDDEN;
	}
	return { kind: 'shown', viewport: { width, height }, dpr };
}

export function sameSight(a: Sight, b: Sight): boolean {
	if (a.kind !== b.kind) return false;
	if (a.kind === 'hidden' || b.kind === 'hidden') return true;
	return (
		a.viewport.width === b.viewport.width &&
		a.viewport.height === b.viewport.height &&
		a.dpr === b.dpr
	);
}

export interface SightChange {
	/** Set when visibility toggles between hidden and shown. */
	readonly watch?: boolean;
	/** True when viewport size or DPR changed while shown. */
	readonly metricsChanged: boolean;
	/** True when transitioning from shown to hidden (release all held inputs). */
	readonly releaseAll: boolean;
}

export function diffSight(prev: Sight, next: Sight): SightChange {
	if (prev.kind === 'hidden' && next.kind === 'shown') {
		return { watch: true, metricsChanged: true, releaseAll: false };
	}
	if (prev.kind === 'shown' && next.kind === 'hidden') {
		return { watch: false, metricsChanged: false, releaseAll: true };
	}
	if (prev.kind === 'shown' && next.kind === 'shown') {
		return { metricsChanged: !sameSight(prev, next), releaseAll: false };
	}
	return { metricsChanged: false, releaseAll: false };
}
