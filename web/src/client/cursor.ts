// Remote cursor rendering from premultiplied BGRA8 CursorImage scaled through Fit.
// Swizzles and unpremultiplies pixels once per CursorImage, rescaling only when scale/DPR changes.

import type { Cursor } from '../wire/types.ts';
import { context2d } from './app.ts';
import { bgraPremulToRgbaStraight } from './cursor-bgra.ts';
import type { Fit } from './fit.ts';

const MIN_CURSOR_PX = 24;
const MAX_CURSOR_PX = 128;

type CursorCache =
	| { readonly kind: 'none' }
	| { readonly kind: 'hidden' }
	| {
			readonly kind: 'image';
			readonly src: HTMLCanvasElement;
			readonly width: number;
			readonly height: number;
			readonly hotX: number;
			readonly hotY: number;
	  };

interface RenderedCursor {
	readonly src: HTMLCanvasElement;
	readonly scale: number;
	readonly dpr: number;
}

export interface CursorController {
	set(cursor: Cursor): void;
	apply(fit: Fit | undefined): void;
	clear(): void;
}

export function createCursor(surface: HTMLElement): CursorController {
	let cache: CursorCache = { kind: 'none' };
	let currentFit: Fit | undefined = undefined;
	let rendered: RenderedCursor | undefined = undefined;
	const scaled = document.createElement('canvas');

	function render(): void {
		switch (cache.kind) {
			case 'none':
				rendered = undefined;
				surface.style.cursor = '';
				return;
			case 'hidden':
				rendered = undefined;
				surface.style.cursor = 'none';
				return;
			case 'image': {
				const { src, width, height, hotX, hotY } = cache;
				const rawDpr = window.devicePixelRatio;
				const dpr =
					Number.isFinite(rawDpr) && rawDpr > 0 ? Math.max(1, rawDpr) : 1;
				const viewScale = currentFit?.scale ?? 1;
				const longest = Math.max(width, height);
				const s = Math.min(
					Math.max(viewScale, MIN_CURSOR_PX / longest),
					MAX_CURSOR_PX / longest
				);

				if (
					rendered?.src === src &&
					rendered.scale === s &&
					rendered.dpr === dpr
				) {
					return;
				}

				const cssW = Math.max(1, Math.round(width * s));
				const cssH = Math.max(1, Math.round(height * s));
				const devW = Math.max(1, Math.round(cssW * dpr));
				const devH = Math.max(1, Math.round(cssH * dpr));

				scaled.width = devW;
				scaled.height = devH;
				const cx = context2d(scaled);
				cx.imageSmoothingQuality = 'high';
				cx.clearRect(0, 0, devW, devH);
				cx.drawImage(src, 0, 0, devW, devH);

				const url = scaled.toDataURL('image/png');
				const hsx = Math.max(0, Math.min(cssW - 1, Math.round(hotX * s)));
				const hsy = Math.max(0, Math.min(cssH - 1, Math.round(hotY * s)));
				if (dpr > 1) {
					surface.style.cursor = `image-set(url(${url}) ${dpr}x) ${hsx} ${hsy}, default`;
					if (surface.style.cursor.length === 0) {
						surface.style.cursor = `-webkit-image-set(url(${url}) ${dpr}x) ${hsx} ${hsy}, default`;
					}
					if (surface.style.cursor.length === 0) {
						surface.style.cursor = `url(${url}) ${hsx} ${hsy}, default`;
					}
				} else {
					surface.style.cursor = `url(${url}) ${hsx} ${hsy}, default`;
				}
				rendered = { src, scale: s, dpr };
				return;
			}
		}
	}

	return {
		set(cursor: Cursor) {
			if (cursor.kind === 'hidden') {
				cache = { kind: 'hidden' };
				render();
				return;
			}
			const { width, height, hotX, hotY, bgra } = cursor.image;
			const src = document.createElement('canvas');
			src.width = width;
			src.height = height;
			const rgba = bgraPremulToRgbaStraight(bgra);
			context2d(src).putImageData(new ImageData(rgba, width, height), 0, 0);
			cache = { kind: 'image', src, width, height, hotX, hotY };
			render();
		},
		apply(fit: Fit | undefined) {
			currentFit = fit;
			render();
		},
		clear() {
			cache = { kind: 'none' };
			render();
		},
	};
}
