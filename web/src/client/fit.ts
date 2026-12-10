// Pure desktop-to-viewport layout geometry, DisplayWish computation, and 1/256th
// picture-pixel coordinate mapping. Arithmetic matches Swift's Fit operation for operation.

import type { DisplayWish, Point } from '../wire/types.ts';

/** Wayland wl_fixed_t spatial unit: 256 sub-pixels per picture pixel. */
export const SUBPIXEL_SCALE = 256;

/** Schema maximum coordinate in 1/256th picture pixels (65536 * 256). */
export const MAX_POINT_COORD = 16_777_216;

const MIN_DISPLAY_SIDE = 1;
const MAX_DISPLAY_SIDE = 16_384;
const MIN_SCALE_120 = 30;
const MAX_SCALE_120 = 1200;

export interface Size {
	readonly width: number;
	readonly height: number;
}

export interface SurfaceRect {
	readonly left: number;
	readonly top: number;
	readonly width: number;
	readonly height: number;
}

export interface Fit {
	readonly desk: Size;
	readonly surface: SurfaceRect;
	/** CSS pixels on screen per picture pixel. */
	readonly scale: number;
}

function clamp(v: number, min: number, max: number): number {
	return Math.max(min, Math.min(max, v));
}

/** Computes a schema-valid DisplayWish from CSS viewport size and devicePixelRatio. */
export function displayWishOf(
	widthCss: number,
	heightCss: number,
	dpr: number
): DisplayWish | undefined {
	if (widthCss <= 0 || heightCss <= 0 || !Number.isFinite(dpr) || dpr <= 0) {
		return undefined;
	}
	return {
		width: clamp(
			Math.round(widthCss * dpr),
			MIN_DISPLAY_SIDE,
			MAX_DISPLAY_SIDE
		),
		height: clamp(
			Math.round(heightCss * dpr),
			MIN_DISPLAY_SIDE,
			MAX_DISPLAY_SIDE
		),
		scale120: clamp(Math.round(dpr * 120), MIN_SCALE_120, MAX_SCALE_120),
	};
}

export function sameDisplayWish(a: DisplayWish, b: DisplayWish): boolean {
	return (
		a.width === b.width && a.height === b.height && a.scale120 === b.scale120
	);
}

/** Computes the largest centered fit of `desk` inside `viewport`, snapped to whole device pixels. */
export function computeFit(
	desk: Size,
	viewport: Size,
	dpr: number
): Fit | undefined {
	if (
		desk.width <= 0 ||
		desk.height <= 0 ||
		viewport.width <= 0 ||
		viewport.height <= 0 ||
		!Number.isFinite(dpr) ||
		dpr <= 0
	) {
		return undefined;
	}
	const ratio = Math.min(
		viewport.width / desk.width,
		viewport.height / desk.height
	);
	const deviceHeight = Math.max(1, Math.floor(ratio * desk.height * dpr));
	const scale = deviceHeight / dpr / desk.height;
	const width = desk.width * scale;
	const height = desk.height * scale;
	return {
		desk,
		scale,
		surface: {
			left: (viewport.width - width) / 2,
			top: (viewport.height - height) / 2,
			width,
			height,
		},
	};
}

/** Maps a CSS client coordinate onto a schema-valid Point in 1/256th picture pixels. */
export function clientToPoint(
	fit: Fit,
	clientX: number,
	clientY: number,
	rect: SurfaceRect = fit.surface
): Point {
	if (
		rect.width <= 0 ||
		rect.height <= 0 ||
		!Number.isFinite(clientX) ||
		!Number.isFinite(clientY)
	) {
		return { x: 0, y: 0 };
	}
	const maxX = Math.min(
		MAX_POINT_COORD,
		Math.max(0, fit.desk.width * SUBPIXEL_SCALE - 1)
	);
	const maxY = Math.min(
		MAX_POINT_COORD,
		Math.max(0, fit.desk.height * SUBPIXEL_SCALE - 1)
	);
	const x = Math.round(
		((clientX - rect.left) / rect.width) * fit.desk.width * SUBPIXEL_SCALE
	);
	const y = Math.round(
		((clientY - rect.top) / rect.height) * fit.desk.height * SUBPIXEL_SCALE
	);
	return {
		x: clamp(x, 0, maxX),
		y: clamp(y, 0, maxY),
	};
}

/** Converts a CSS-pixel scroll delta into floating-point 1/256th picture-pixel units. */
export function cssDeltaToSubpixels(
	fit: Fit,
	deltaCss: number,
	surfaceWidth: number = fit.surface.width
): number {
	if (surfaceWidth <= 0) return 0;
	return deltaCss * (fit.desk.width / surfaceWidth) * SUBPIXEL_SCALE;
}
