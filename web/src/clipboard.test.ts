// Unit tests for canonical bare-MIME Selection builder & premultiplied BGRA8 cursor conversion:
//   node web/src/clipboard.test.ts

import {
	buildSelection,
	canonicalizeMime,
	selectionsEqual,
} from './client/clipboard-codec.ts';
import { bgraPremulToRgbaStraight } from './client/cursor-bgra.ts';
import {
	MAX_SELECTION_BYTES,
	encodeUp,
	type Representation,
} from './wire/index.ts';

function assert(cond: boolean, msg: string): void {
	if (!cond) throw new Error(msg);
}

// 1. Canonical bare lowercase MIME normalization.
assert(
	canonicalizeMime('TEXT/PLAIN; charset=utf-8') === 'text/plain',
	'strips charset parameter and lowercases'
);
assert(
	canonicalizeMime('  Image/PNG ; name="a.png" ') === 'image/png',
	'trims whitespace and strips params'
);
assert(
	canonicalizeMime('application/vnd.custom+json') ===
		'application/vnd.custom+json',
	'valid structured suffix kept'
);
assert(canonicalizeMime('') === undefined, 'empty MIME rejected');
assert(canonicalizeMime('textplain') === undefined, 'missing slash rejected');
assert(
	canonicalizeMime('text/plain/extra') === undefined,
	'extra slash rejected'
);
assert(
	canonicalizeMime(`text/${'a'.repeat(260)}`) === undefined,
	'>255 char MIME rejected'
);

// 2. Selection deduplication, text/* invariant, and 16 MiB total payload cap.
{
	const sel = buildSelection([
		{ kind: 'text', mime: 'TEXT/PLAIN; charset=utf-8', text: 'hello' },
		{ kind: 'text', mime: 'text/plain', text: 'duplicate ignored' },
		{ kind: 'bytes', mime: 'text/html', data: new Uint8Array([1, 2]) }, // mismatched kind
		{ kind: 'text', mime: 'image/png', text: 'wrong kind' }, // mismatched kind
		{ kind: 'text', mime: 'text/html', text: '<b>hello</b>' },
		{ kind: 'bytes', mime: 'image/PNG', data: new Uint8Array([0x89, 0x50]) },
		{ kind: 'text', mime: 'text/csv', text: '' }, // empty skipped
	]);
	assert(sel !== undefined, 'selection built');
	if (sel !== undefined) {
		assert(
			sel.representations.length === 3,
			`expected 3 valid reps, got ${sel.representations.length}`
		);
		assert(
			sel.representations[0].mime === 'text/plain' &&
				sel.representations[0].kind === 'text' &&
				sel.representations[0].text === 'hello',
			'first text/plain wins'
		);
		assert(
			sel.representations[1].mime === 'text/html' &&
				sel.representations[2].mime === 'image/png',
			'canonical mimes preserved'
		);
		encodeUp({ kind: 'selection', selection: sel });
		assert(
			selectionsEqual(sel, { representations: [...sel.representations] }),
			'equal'
		);
		assert(
			!selectionsEqual(sel, {
				representations: [sel.representations[0]],
			}),
			'different lengths not equal'
		);
	}

	// Enforce 16 MiB total cap across multiple representations:
	const tenMiB = new Uint8Array(10 * 1024 * 1024).fill(1);
	const sevenMiB = new Uint8Array(7 * 1024 * 1024).fill(2);
	const capped = buildSelection([
		{ kind: 'bytes', mime: 'image/png', data: tenMiB },
		{ kind: 'bytes', mime: 'image/jpeg', data: sevenMiB },
		{ kind: 'text', mime: 'text/plain', text: 'fits' },
	]);
	assert(capped !== undefined, 'capped selection valid');
	if (capped !== undefined) {
		assert(
			capped.representations.length === 2,
			`expected 2 reps (10 MiB + 'fits'), got ${capped.representations.length}`
		);
		assert(
			capped.representations[0].mime === 'image/png' &&
				capped.representations[1].mime === 'text/plain',
			'7 MiB rep skipped to stay <= 16 MiB while small text still fits'
		);
		encodeUp({ kind: 'selection', selection: capped });
	}

	// Over 16 MiB single item -> undefined:
	const over = new Uint8Array(MAX_SELECTION_BYTES + 1);
	assert(
		buildSelection([{ kind: 'bytes', mime: 'image/png', data: over }]) ===
			undefined,
		'>16 MiB single item dropped'
	);

	// Over 32 representations capped cleanly at 32:
	const many: Representation[] = [];
	for (let i = 0; i < 40; i++) {
		many.push({ kind: 'text', mime: `text/x-t${i}`, text: `v${i}` });
	}
	const capped32 = buildSelection(many);
	assert(
		capped32 !== undefined && capped32.representations.length === 32,
		'capped at 32 representations'
	);
	if (capped32 !== undefined) {
		encodeUp({ kind: 'selection', selection: capped32 });
	}
}

// 3. Premultiplied BGRA8 -> straight RGBA8 conversion.
{
	// Pixel 0: transparent (0,0,0,0) -> (0,0,0,0)
	// Pixel 1: opaque BGRA (10, 20, 30, 255) -> RGBA (30, 20, 10, 255)
	// Pixel 2: 50% alpha premultiplied BGRA (64, 32, 128, 128) -> straight RGBA (~255, ~64, ~128, 128)
	const bgra = new Uint8Array([5, 6, 7, 0, 10, 20, 30, 255, 64, 32, 128, 128]);
	const rgba = bgraPremulToRgbaStraight(bgra);
	assert(rgba.length === bgra.length, 'length preserved');
	// Transparent pixel zeroed:
	assert(
		rgba[0] === 0 && rgba[1] === 0 && rgba[2] === 0 && rgba[3] === 0,
		'alpha=0 -> zeroed'
	);
	// Opaque swizzle B,G,R,A -> R,G,B,A:
	assert(
		rgba[4] === 30 && rgba[5] === 20 && rgba[6] === 10 && rgba[7] === 255,
		`opaque swizzle mismatch: ${[rgba[4], rgba[5], rgba[6], rgba[7]].join(',')}`
	);
	// Semi-transparent unpremultiply:
	assert(
		rgba[8] === 255 && rgba[9] === 64 && rgba[10] === 128 && rgba[11] === 128,
		`premul unpremultiply mismatch: ${[rgba[8], rgba[9], rgba[10], rgba[11]].join(',')}`
	);
}

console.log('clipboard: canonical MIME Selection + BGRA8 cursor checks ok');
