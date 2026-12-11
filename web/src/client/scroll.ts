// Scroll conversion and per-frame batching separating ContinuousScroll (1/256th picture px)
// from DiscreteScroll (1/120th wheel detent, Wayland axis_value120 / Windows WHEEL_DELTA).

import type { Scroll } from '../wire/types.ts';
import { cssDeltaToSubpixels, type Fit } from './fit.ts';

/** WheelEvent.deltaMode constants (W3C UI Events). */
export const DELTA_MODE_PIXEL = 0;
export const DELTA_MODE_LINE = 1;
export const DELTA_MODE_PAGE = 2;

/** Three lines equal one wheel detent (120 v120), so 1 line = 40 v120. */
export const V120_PER_LINE = 40;

/** One page equals 10 detents (1200 v120). */
export const V120_PER_PAGE = 1200;

export const MAX_CONTINUOUS_DELTA = 16_777_216;
export const MAX_DISCRETE_DELTA = 120_000;

export interface WheelSample {
	readonly deltaX: number;
	readonly deltaY: number;
	readonly deltaMode: number;
}

function clampInt(v: number, min: number, max: number): number {
	return Math.max(min, Math.min(max, v));
}

function takeWhole(acc: number, limit: number): readonly [number, number] {
	const whole = Math.trunc(acc);
	const clamped = clampInt(whole, -limit, limit);
	return [clamped, acc - whole];
}

/**
 * Accumulates fractional continuous and discrete scroll deltas independently so
 * sub-unit wheel/trackpad steps are never lost and continuous/discrete never mix.
 */
export class ScrollAccumulator {
	#contX = 0;
	#contY = 0;
	#discX = 0;
	#discY = 0;

	add(sample: WheelSample, fit: Fit, surfaceWidth: number): void {
		if (sample.deltaMode === DELTA_MODE_PIXEL) {
			this.#contX += cssDeltaToSubpixels(fit, sample.deltaX, surfaceWidth);
			this.#contY += cssDeltaToSubpixels(fit, sample.deltaY, surfaceWidth);
			return;
		}
		const scale =
			sample.deltaMode === DELTA_MODE_PAGE ? V120_PER_PAGE : V120_PER_LINE;
		this.#discX += sample.deltaX * scale;
		this.#discY += sample.deltaY * scale;
	}

	/** Drains any whole-unit continuous and/or discrete Scroll payloads ready to emit. */
	drain(): Scroll[] {
		const out: Scroll[] = [];
		const [cdx, remCX] = takeWhole(this.#contX, MAX_CONTINUOUS_DELTA);
		const [cdy, remCY] = takeWhole(this.#contY, MAX_CONTINUOUS_DELTA);
		if (cdx !== 0 || cdy !== 0) {
			this.#contX = remCX;
			this.#contY = remCY;
			out.push({
				kind: 'continuous',
				continuous: { is: 'move', dx: cdx, dy: cdy },
			});
		}
		const [ddx, remDX] = takeWhole(this.#discX, MAX_DISCRETE_DELTA);
		const [ddy, remDY] = takeWhole(this.#discY, MAX_DISCRETE_DELTA);
		if (ddx !== 0 || ddy !== 0) {
			this.#discX = remDX;
			this.#discY = remDY;
			out.push({ kind: 'discrete', dx120: ddx, dy120: ddy });
		}
		return out;
	}

	reset(): void {
		this.#contX = 0;
		this.#contY = 0;
		this.#discX = 0;
		this.#discY = 0;
	}
}
