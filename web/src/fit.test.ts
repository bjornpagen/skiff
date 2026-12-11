// Unit and property tests for Fit, Sight, and DisplayWish geometry:
//   node web/src/fit.test.ts

import {
	MAX_POINT_COORD,
	SUBPIXEL_SCALE,
	clientToPoint,
	computeFit,
	displayWishOf,
	sameDisplayWish,
} from './client/fit.ts';
import { HIDDEN, diffSight, sightOf } from './client/sight.ts';
import { encodeUp } from './wire/index.ts';

function assert(cond: boolean, msg: string): void {
	if (!cond) throw new Error(msg);
}

// 1. Fit exact device-pixel snapping & centering (matching Swift Fit.swift).
{
	assert(
		computeFit({ width: 0, height: 100 }, { width: 800, height: 600 }, 2) ===
			undefined,
		'zero desk width -> undefined'
	);
	assert(
		computeFit({ width: 100, height: 100 }, { width: 800, height: 0 }, 2) ===
			undefined,
		'zero viewport height -> undefined'
	);
	assert(
		computeFit({ width: 100, height: 100 }, { width: 800, height: 600 }, 0) ===
			undefined,
		'zero dpr -> undefined'
	);

	// Retina Apple display with odd-ish dimensions (2940x1912 @ 2x in 1470x956 viewport):
	const fit = computeFit(
		{ width: 2940, height: 1912 },
		{ width: 1470, height: 956 },
		2
	);
	assert(fit !== undefined, 'Retina 1:1 fit must succeed');
	if (fit !== undefined) {
		assert(fit.scale === 0.5, `expected scale 0.5, got ${fit.scale}`);
		assert(fit.surface.left === 0 && fit.surface.top === 0, 'centered at 0,0');
		assert(
			fit.surface.width === 1470 && fit.surface.height === 956,
			'fills viewport exactly'
		);

		// Sub-pixel mapping at corners & half-pixel center:
		const tl = clientToPoint(fit, 0, 0);
		assert(tl.x === 0 && tl.y === 0, 'top-left maps to (0,0)');

		const mid = clientToPoint(fit, 735, 478);
		assert(
			mid.x === 1470 * SUBPIXEL_SCALE && mid.y === 956 * SUBPIXEL_SCALE,
			`midpoint expected (376320,244736), got (${mid.x},${mid.y})`
		);

		// Clamps out-of-bounds client coordinates cleanly (0..desk*256-1, matching Swift Fit):
		const clampedLow = clientToPoint(fit, -50, -20);
		assert(clampedLow.x === 0 && clampedLow.y === 0, 'clamps negative to 0');
		const clampedHigh = clientToPoint(fit, 9999, 9999);
		assert(
			clampedHigh.x === 2940 * SUBPIXEL_SCALE - 1 &&
				clampedHigh.y === 1912 * SUBPIXEL_SCALE - 1 &&
				clampedHigh.x <= MAX_POINT_COORD,
			'clamps beyond surface to desk*256 - 1'
		);
		const nanPoint = clientToPoint(fit, Number.NaN, Number.POSITIVE_INFINITY);
		assert(
			nanPoint.x === 0 && nanPoint.y === 0,
			'non-finite client coords map to (0,0)'
		);
		encodeUp({
			kind: 'pointer',
			pointer: { is: 'move', at: mid, buttons: [] },
		});
	}
}

// 2. DisplayWish clamping & schema compliance across fractional & extreme DPRs.
{
	assert(displayWishOf(0, 800, 2) === undefined, '0 width -> undefined');
	assert(
		displayWishOf(1280, 800, Number.NaN) === undefined,
		'NaN dpr -> undefined'
	);

	const cases: readonly [number, number, number, number, number, number][] = [
		[1470, 956, 2, 2940, 1912, 240],
		[1920, 1080, 1.25, 2400, 1350, 150],
		[1280, 720, 1.5, 1920, 1080, 180],
		[390, 844, 3, 1170, 2532, 360],
		[20_000, 20_000, 2, 16_384, 16_384, 240],
		[100, 100, 0.1, 10, 10, 30],
		[100, 100, 20, 2000, 2000, 1200],
	];
	for (const [w, h, dpr, ew, eh, es] of cases) {
		const wish = displayWishOf(w, h, dpr);
		assert(wish !== undefined, `wish missing for ${w}x${h}@${dpr}`);
		if (wish !== undefined) {
			assert(
				wish.width === ew && wish.height === eh && wish.scale120 === es,
				`${w}x${h}@${dpr}: got ${JSON.stringify(wish)}, want ${ew}x${eh}@${es}`
			);
			encodeUp({ kind: 'display', display: wish });
		}
	}

	const a = displayWishOf(1000, 800, 2);
	const b = displayWishOf(1000, 800, 2);
	const c = displayWishOf(1000, 800, 1);
	assert(
		a !== undefined && b !== undefined && c !== undefined,
		'wishes defined'
	);
	if (a !== undefined && b !== undefined && c !== undefined) {
		assert(sameDisplayWish(a, b), 'identical wishes equal');
		assert(!sameDisplayWish(a, c), 'different DPR wishes not equal');
	}
}

// 3. Sight state transitions.
{
	const s0 = sightOf(false, 1280, 720, 2);
	assert(s0.kind === 'hidden', 'hidden tab -> HIDDEN');

	const s1 = sightOf(true, 1280, 720, 2);
	assert(s1.kind === 'shown', 'visible positive -> shown');

	const d01 = diffSight(HIDDEN, s1);
	assert(
		d01.watch === true && d01.metricsChanged && !d01.releaseAll,
		'hidden -> shown enables watch and metrics'
	);

	const d11 = diffSight(s1, sightOf(true, 1280, 720, 2));
	assert(
		d11.watch === undefined && !d11.metricsChanged && !d11.releaseAll,
		'identical shown -> no-op'
	);

	const d12 = diffSight(s1, sightOf(true, 1280, 720, 1));
	assert(
		d12.watch === undefined && d12.metricsChanged && !d12.releaseAll,
		'DPR change triggers metricsChanged'
	);

	const d10 = diffSight(s1, HIDDEN);
	assert(
		d10.watch === false && !d10.metricsChanged && d10.releaseAll,
		'shown -> hidden stops watch and releases all inputs'
	);
}

console.log('fit: geometry, DisplayWish, and Sight checks ok');
