// Property-based oracle tests for PointerState and ScrollAccumulator:
//   node web/src/pointer.test.ts
// Proves every emitted PointerEvent passes protobuf encodeUp AND satisfies the daemon's
// synchronous InputState button-balance rules across 10,000 randomized runs.

import { computeFit } from './client/fit.ts';
import {
	PointerState,
	bitOfDomButton,
	domButtonToHid,
} from './client/pointer-state.ts';
import {
	DELTA_MODE_LINE,
	DELTA_MODE_PAGE,
	DELTA_MODE_PIXEL,
	ScrollAccumulator,
	V120_PER_LINE,
	V120_PER_PAGE,
} from './client/scroll.ts';
import {
	encodeUp,
	type Button,
	type PointerEvent as WirePointerEvent,
} from './wire/index.ts';

function assert(cond: boolean, msg: string): void {
	if (!cond) throw new Error(msg);
}

function random(seed: number) {
	let a = seed >>> 0;
	return (n: number) => {
		a = (a + 0x6d2b79f5) >>> 0;
		let t = a;
		t = Math.imul(t ^ (t >>> 15), t | 1);
		t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
		return ((t ^ (t >>> 14)) >>> 0) % n;
	};
}

// 1. Exact DOM button -> HID button mapping.
assert(domButtonToHid(0) === 'primary', 'button 0 -> primary');
assert(domButtonToHid(1) === 'tertiary', 'button 1 -> tertiary (middle)');
assert(domButtonToHid(2) === 'secondary', 'button 2 -> secondary (right)');
assert(domButtonToHid(3) === 'back', 'button 3 -> back');
assert(domButtonToHid(4) === 'forward', 'button 4 -> forward');
assert(domButtonToHid(5) === undefined, 'unknown button -> undefined');
assert(domButtonToHid(-1) === undefined, 'negative button -> undefined');

assert(bitOfDomButton(0) === 1, 'button 0 -> bit 1 (primary)');
assert(bitOfDomButton(1) === 4, 'button 1 -> bit 4 (tertiary)');
assert(bitOfDomButton(2) === 2, 'button 2 -> bit 2 (secondary)');
assert(bitOfDomButton(3) === 8, 'button 3 -> bit 8 (back)');
assert(bitOfDomButton(4) === 16, 'button 4 -> bit 16 (forward)');
assert(bitOfDomButton(5) === 0, 'unknown button -> bit 0');

// 1b. W3C chorded `buttons` bitmask reconciliation (LMB down -> RMB chord on move -> LMB up on move -> RMB up).
{
	const ptr = new PointerState();
	const p0 = { x: 256, y: 256 };
	const p1 = { x: 512, y: 256 };

	// pointerdown LMB (buttons=1)
	const f1 = ptr.reconcile(p0, 1);
	assert(
		f1?.is === 'move' &&
			f1.buttons.length === 1 &&
			f1.buttons[0].button === 'primary' &&
			f1.buttons[0].state === 'pressed',
		'LMB down pressed'
	);
	if (f1 !== undefined) encodeUp({ kind: 'pointer', pointer: f1 });

	// pointermove with chorded RMB pressed (buttons=3)
	const f2 = ptr.reconcile(p1, 3);
	assert(
		f2?.is === 'move' &&
			f2.buttons.length === 1 &&
			f2.buttons[0].button === 'secondary' &&
			f2.buttons[0].state === 'pressed',
		'chorded RMB pressed on move'
	);
	if (f2 !== undefined) encodeUp({ kind: 'pointer', pointer: f2 });

	// pointermove with LMB released while RMB still held (buttons=2)
	const f3 = ptr.reconcile(p1, 2);
	assert(
		f3?.is === 'buttons' &&
			f3.buttons.length === 1 &&
			f3.buttons[0].button === 'primary' &&
			f3.buttons[0].state === 'released',
		'chorded LMB released on move (fixes stuck LMB!)'
	);
	if (f3 !== undefined) encodeUp({ kind: 'pointer', pointer: f3 });

	// pointerup RMB (buttons=0)
	const f4 = ptr.reconcile(p1, 0);
	assert(
		f4?.is === 'buttons' &&
			f4.buttons.length === 1 &&
			f4.buttons[0].button === 'secondary' &&
			f4.buttons[0].state === 'released',
		'RMB released'
	);
	if (f4 !== undefined) encodeUp({ kind: 'pointer', pointer: f4 });
	assert(ptr.heldCount === 0, 'no stuck buttons after chorded click');

	// Simultaneous button swap in one frame + lostpointercapture releaseAllHeld():
	const f5 = ptr.reconcile(p0, 1 | 4);
	assert(
		f5?.is === 'move' && f5.buttons.length === 2,
		'simultaneous 2 presses'
	);
	if (f5 !== undefined) encodeUp({ kind: 'pointer', pointer: f5 });
	const f6 = ptr.releaseAllHeld();
	assert(
		f6?.is === 'buttons' &&
			f6.buttons.length === 2 &&
			f6.buttons.every((b) => b.state === 'released') &&
			ptr.heldCount === 0,
		'releaseAllHeld releases every held button cleanly'
	);
	if (f6 !== undefined) encodeUp({ kind: 'pointer', pointer: f6 });
	assert(
		ptr.releaseAllHeld() === undefined,
		'releaseAllHeld when empty -> undefined'
	);
}

// 2. ScrollAccumulator: continuous vs discrete separation and fractional remainder.
{
	const fit = computeFit(
		{ width: 2000, height: 1000 },
		{ width: 1000, height: 500 },
		2
	);
	assert(fit !== undefined, 'fit must exist');
	if (fit !== undefined) {
		const acc = new ScrollAccumulator();
		// 1 CSS px on 1000px surface showing 2000px desk = 2 picture px = 512 sub-pixels.
		acc.add(
			{ deltaX: 0, deltaY: 1, deltaMode: DELTA_MODE_PIXEL },
			fit,
			fit.surface.width
		);
		// Plus a discrete wheel detent of 3 lines = 120 v120.
		acc.add(
			{ deltaX: 0, deltaY: 3, deltaMode: DELTA_MODE_LINE },
			fit,
			fit.surface.width
		);
		const drained = acc.drain();
		assert(drained.length === 2, 'continuous and discrete drain independently');
		assert(
			drained[0].kind === 'continuous' &&
				drained[0].continuous.is === 'move' &&
				drained[0].continuous.dx === 0 &&
				drained[0].continuous.dy === 512 &&
				drained[0].continuous.phase === undefined,
			`unexpected continuous scroll: ${JSON.stringify(drained[0])}`
		);
		assert(
			drained[1].kind === 'discrete' &&
				drained[1].dx120 === 0 &&
				drained[1].dy120 === 3 * V120_PER_LINE,
			`unexpected discrete line scroll: ${JSON.stringify(drained[1])}`
		);
		for (const s of drained) {
			encodeUp({ kind: 'pointer', pointer: { is: 'scroll', scroll: s } });
		}

		// Sub-subpixel deltas accumulate cleanly across frames without dropping.
		for (let i = 0; i < 4; i++) {
			acc.add(
				{ deltaX: 0, deltaY: 0.0005, deltaMode: DELTA_MODE_PIXEL },
				fit,
				fit.surface.width
			);
		}
		const small = acc.drain();
		assert(
			small.length === 1 &&
				small[0].kind === 'continuous' &&
				small[0].continuous.is === 'move' &&
				small[0].continuous.dy === 1,
			`expected accumulated dy=1, got ${JSON.stringify(small)}`
		);

		// Page scroll mode -> V120_PER_PAGE.
		acc.add(
			{ deltaX: -1, deltaY: 2, deltaMode: DELTA_MODE_PAGE },
			fit,
			fit.surface.width
		);
		const page = acc.drain();
		assert(
			page.length === 1 &&
				page[0].kind === 'discrete' &&
				page[0].dx120 === -V120_PER_PAGE &&
				page[0].dy120 === 2 * V120_PER_PAGE,
			`unexpected page scroll: ${JSON.stringify(page)}`
		);
	}
}

// 3. Seeded property test against daemon InputState held_buttons oracle.
const RUNS = 10_000;
const STEPS = 50;
const reached = {
	move: 0,
	dedupMove: 0,
	reconcile: 0,
	releaseAllHeld: 0,
	press: 0,
	doublePressIgnored: 0,
	release: 0,
	unheldReleaseIgnored: 0,
	continuousScroll: 0,
	discreteScroll: 0,
	reset: 0,
};

const fit = computeFit(
	{ width: 2560, height: 1440 },
	{ width: 1280, height: 720 },
	2
);
assert(fit !== undefined, 'fixture fit valid');

for (let seed = 1; seed <= RUNS; seed++) {
	const draw = random(seed);
	const ptr = new PointerState();
	const scrolls = new ScrollAccumulator();
	const daemonHeld = new Set<Button>();

	const applyFrame = (frame: WirePointerEvent, ctx: string) => {
		encodeUp({ kind: 'pointer', pointer: frame });
		const buttons = frame.is === 'scroll' ? [] : frame.buttons;
		for (const change of buttons) {
			if (change.state === 'pressed') {
				assert(!daemonHeld.has(change.button), `${ctx}: double-press`);
				daemonHeld.add(change.button);
			} else {
				assert(daemonHeld.has(change.button), `${ctx}: unheld-release`);
				daemonHeld.delete(change.button);
			}
		}
	};

	for (let step = 0; step < STEPS; step++) {
		const at = { x: draw(4) * 256, y: draw(4) * 256 };
		const r = draw(100);
		if (r < 18) {
			const f = ptr.move(at);
			if (f === undefined) reached.dedupMove++;
			else {
				reached.move++;
				applyFrame(f, `seed ${seed} move`);
			}
		} else if (r < 40) {
			const mask = draw(32);
			const f = ptr.reconcile(at, mask);
			if (f !== undefined) {
				reached.reconcile++;
				applyFrame(f, `seed ${seed} reconcile`);
			}
		} else if (r < 55) {
			const btn = domButtonToHid(draw(5));
			if (btn !== undefined) {
				const wasHeld = daemonHeld.has(btn);
				const f = ptr.press(at, btn);
				if (wasHeld) reached.doublePressIgnored++;
				else reached.press++;
				if (f !== undefined) applyFrame(f, `seed ${seed} press`);
			}
		} else if (r < 70) {
			const btn = domButtonToHid(draw(5));
			if (btn !== undefined) {
				const wasHeld = daemonHeld.has(btn);
				const f = ptr.release(at, btn);
				if (!wasHeld) reached.unheldReleaseIgnored++;
				else reached.release++;
				if (f !== undefined) applyFrame(f, `seed ${seed} release`);
			}
		} else if (r < 78) {
			const f = ptr.releaseAllHeld();
			if (f !== undefined) {
				reached.releaseAllHeld++;
				applyFrame(f, `seed ${seed} releaseAllHeld`);
			}
		} else if (r < 92 && fit !== undefined) {
			const mode = [DELTA_MODE_PIXEL, DELTA_MODE_LINE, DELTA_MODE_PAGE][
				draw(3)
			];
			scrolls.add(
				{ deltaX: draw(7) - 3, deltaY: draw(7) - 3, deltaMode: mode },
				fit,
				fit.surface.width
			);
			for (const s of scrolls.drain()) {
				if (s.kind === 'continuous') reached.continuousScroll++;
				else reached.discreteScroll++;
				applyFrame(ptr.scroll(at, s), `seed ${seed} scroll`);
			}
		} else {
			ptr.reset();
			scrolls.reset();
			daemonHeld.clear();
			reached.reset++;
		}
		assert(
			ptr.heldCount === daemonHeld.size,
			`seed ${seed}: heldCount mismatch`
		);
	}
}

for (const [clause, n] of Object.entries(reached)) {
	assert(n > 0, `pointer.test: never reached ${clause}`);
}
console.log(`pointer: ${RUNS} runs ok`, reached);
