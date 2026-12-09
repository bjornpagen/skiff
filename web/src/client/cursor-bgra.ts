// Premultiplied BGRA8 (wire CursorImage.bgra) to straight RGBA8 (Canvas ImageData).

/**
 * Swizzles premultiplied BGRA8 bytes into straight (unpremultiplied) RGBA8 for Canvas 2D
 * ImageData so semi-transparent cursor edges render accurately without dark fringes.
 */
export function bgraPremulToRgbaStraight(
	bgra: Uint8Array
): Uint8ClampedArray<ArrayBuffer> {
	const out = new Uint8ClampedArray(bgra.byteLength);
	for (let i = 0; i + 3 < bgra.byteLength; i += 4) {
		const b = bgra[i];
		const g = bgra[i + 1];
		const r = bgra[i + 2];
		const a = bgra[i + 3];
		if (a === 0) {
			out[i] = 0;
			out[i + 1] = 0;
			out[i + 2] = 0;
			out[i + 3] = 0;
		} else if (a === 255) {
			out[i] = r;
			out[i + 1] = g;
			out[i + 2] = b;
			out[i + 3] = 255;
		} else {
			out[i] = Math.min(255, Math.round((r * 255) / a));
			out[i + 1] = Math.min(255, Math.round((g * 255) / a));
			out[i + 2] = Math.min(255, Math.round((b * 255) / a));
			out[i + 3] = a;
		}
	}
	return out;
}
