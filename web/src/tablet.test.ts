// Unit & property-based oracle tests for browser Pen / Stylus TabletState:
//   node web/src/tablet.test.ts
// Proves every emitted TabletFrame passes protobuf encodeUp AND satisfies the daemon's
// synchronous Tablet InputState proximity/contact/button/batch invariants across 10,000 runs.

import { computeFit } from './client/fit.ts';
import {
	MAX_TABLET_BATCH,
	MAX_TABLET_DT_US,
	MAX_TABLET_PRESSURE,
	MAX_TABLET_TILT_256,
	TabletState,
	penRotation256,
	penTilt256,
	type DomPenSample,
	type PenEventKind,
} from './client/tablet-state.ts';
import {
	encodeUp,
	type TabletButton,
	type TabletButtonChange,
	type TabletFrame,
	type TabletTool,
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

/** Exact replica of the daemon's synchronous Tablet InputState validator. */
class DaemonTabletOracle {
	inProximity = false;
	tool: TabletTool | undefined = undefined;
	tipDown = false;
	readonly heldButtons = new Set<TabletButton>();

	#applyButtons(buttons: readonly TabletButtonChange[], ctx: string): void {
		for (const change of buttons) {
			if (change.state === 'pressed') {
				assert(
					!this.heldButtons.has(change.button),
					`${ctx}: double-press ${change.button}`
				);
				this.heldButtons.add(change.button);
			} else {
				assert(
					this.heldButtons.has(change.button),
					`${ctx}: unheld-release ${change.button}`
				);
				this.heldButtons.delete(change.button);
			}
		}
	}

	apply(frame: TabletFrame, ctx: string): void {
		// Validate through the full protobuf wire encoder.
		encodeUp({ kind: 'tablet', tablet: frame });

		switch (frame.kind) {
			case 'proximityIn':
				assert(
					!this.inProximity,
					`${ctx}: proximityIn while already in proximity`
				);
				assert(
					frame.proximityIn.pose.dtUs === 0,
					`${ctx}: proximityIn.pose.dtUs must be 0`
				);
				this.inProximity = true;
				this.tool = frame.proximityIn.tool;
				this.tipDown = frame.proximityIn.pose.state === 'contact';
				this.heldButtons.clear();
				break;
			case 'update': {
				assert(this.inProximity, `${ctx}: update while out of proximity`);
				switch (frame.update.is) {
					case 'poses': {
						const { poses, buttons } = frame.update;
						assert(
							poses.length >= 1 && poses.length <= MAX_TABLET_BATCH,
							`${ctx}: invalid poses length ${poses.length}`
						);
						assert(poses[0].dtUs === 0, `${ctx}: first pose dtUs must be 0`);
						this.tipDown = poses[poses.length - 1].state === 'contact';
						this.#applyButtons(buttons, ctx);
						break;
					}
					case 'buttons': {
						const { buttons } = frame.update;
						assert(
							buttons.length >= 1 && buttons.length <= 3,
							`${ctx}: invalid buttons length ${buttons.length}`
						);
						this.#applyButtons(buttons, ctx);
						break;
					}
				}
				break;
			}
			case 'proximityOut':
				assert(this.inProximity, `${ctx}: proximityOut while out of proximity`);
				this.inProximity = false;
				this.tool = undefined;
				this.tipDown = false;
				this.heldButtons.clear();
				break;
			case 'gesture':
				break;
		}
	}

	leave(): void {
		this.inProximity = false;
		this.tool = undefined;
		this.tipDown = false;
		this.heldButtons.clear();
	}
}

const fit = computeFit(
	{ width: 2560, height: 1440 },
	{ width: 1280, height: 720 },
	2
);
assert(fit !== undefined, 'fixture fit must exist');

// ---------------------------------------------------------------------------
// 1. Axis conversion unit tests: PE L2 tiltX/tiltY, PE L3 altitude/azimuth, twist.
{
	// PE L2 tiltX / tiltY:
	const [tx0, ty0] = penTilt256({ tiltX: 30, tiltY: -45 });
	assert(tx0 === 30 * 256 && ty0 === -45 * 256, 'PE L2 integer tilt -> 1/256°');

	const [txClamp, tyClamp] = penTilt256({ tiltX: 120, tiltY: -120 });
	assert(
		txClamp === MAX_TABLET_TILT_256 && tyClamp === -MAX_TABLET_TILT_256,
		'PE L2 tilt clamped to +-23040'
	);

	// PE L3 altitudeAngle / azimuthAngle:
	// Perpendicular (alt = pi/2, az = 0) -> (0, 0)
	const [px, py] = penTilt256({
		tiltX: 0,
		tiltY: 0,
		altitudeAngle: Math.PI / 2,
		azimuthAngle: 0,
	});
	assert(px === 0 && py === 0, 'perpendicular PE L3 tilt -> (0, 0)');

	// Tilted 45° right (+X): alt = pi/4, az = 0 -> (+45°, 0°)
	const [rx, ry] = penTilt256({
		tiltX: 0,
		tiltY: 0,
		altitudeAngle: Math.PI / 4,
		azimuthAngle: 0,
	});
	assert(
		rx === 45 * 256 && ry === 0,
		`expected (+11520, 0), got (${rx}, ${ry})`
	);

	// Tilted 45° down (+Y): alt = pi/4, az = pi/2 -> (0°, +45°)
	const [dx, dy] = penTilt256({
		tiltX: 0,
		tiltY: 0,
		altitudeAngle: Math.PI / 4,
		azimuthAngle: Math.PI / 2,
	});
	assert(
		dx === 0 && dy === 45 * 256,
		`expected (0, +11520), got (${dx}, ${dy})`
	);

	// Sub-degree tilt precision (e.g. 22.5° right -> 5760):
	const [sx, sy] = penTilt256({
		tiltX: 23,
		tiltY: 0,
		altitudeAngle: (67.5 * Math.PI) / 180,
		azimuthAngle: 0,
	});
	assert(
		sx === Math.round(22.5 * 256) && sy === 0,
		`expected sub-degree 5760, got (${sx}, ${sy})`
	);

	// Twist normalization into [0, 92159]:
	assert(penRotation256(0) === 0, 'twist 0 -> 0');
	assert(penRotation256(90) === 90 * 256, 'twist 90 -> 23040');
	assert(penRotation256(360) === 0, 'twist 360 wraps to 0');
	assert(penRotation256(-90) === 270 * 256, 'negative twist wraps cleanly');
	assert(penRotation256(Number.NaN) === 0, 'NaN twist -> 0');
}

function mkPenSample(
	x: number,
	y: number,
	t: number,
	pressure = 0.5
): DomPenSample {
	return {
		clientX: x,
		clientY: y,
		pressure,
		tiltX: 15,
		tiltY: -10,
		twist: 45,
		timeStamp: t,
	};
}

// ---------------------------------------------------------------------------
// 2. Targeted scenarios: hover -> stroke -> coalesced >64 chunking -> barrel -> eraser switch.
if (fit !== undefined) {
	const tab = new TabletState();
	const oracle = new DaemonTabletOracle();

	// 2a. Hover entry emits only proximityIn(pen) with HoverPose (no pressure field).
	const hoverFrames = tab.handle(
		'move',
		-1,
		0,
		[mkPenSample(100, 100, 10, 0.5)],
		fit,
		fit.surface
	);
	assert(
		hoverFrames.length === 1 &&
			hoverFrames[0].kind === 'proximityIn' &&
			hoverFrames[0].proximityIn.tool === 'pen' &&
			hoverFrames[0].proximityIn.pose.state === 'hover' &&
			hoverFrames[0].proximityIn.pose.distance === 0,
		'hover entry emits proximityIn(pen) with HoverPose'
	);
	for (const f of hoverFrames) oracle.apply(f, 'hover');

	// 2b. Tip down + primary barrel switch pressed simultaneously.
	const downFrames = tab.handle(
		'down',
		0,
		1 | 2,
		[mkPenSample(100, 100, 14, 1.0)],
		fit,
		fit.surface
	);
	assert(
		downFrames.length === 1 &&
			downFrames[0].kind === 'update' &&
			downFrames[0].update.is === 'poses' &&
			downFrames[0].update.poses[0].state === 'contact' &&
			downFrames[0].update.poses[0].pressure === MAX_TABLET_PRESSURE &&
			downFrames[0].update.buttons.length === 1 &&
			downFrames[0].update.buttons[0].button === 'stylus' &&
			downFrames[0].update.buttons[0].state === 'pressed',
		'tip down + barrel press emits ContactPose + button change'
	);
	for (const f of downFrames) oracle.apply(f, 'down');

	// 2c. High-rate coalesced batch > 64 samples chunks into valid <=64 TabletPoses frames.
	const burst: DomPenSample[] = [];
	for (let i = 0; i < 70; i++) {
		burst.push(mkPenSample(100 + i, 100 + i, 20 + i * 4.167, 0.75));
	}
	const burstFrames = tab.handle('move', -1, 1 | 2, burst, fit, fit.surface);
	assert(
		burstFrames.length === 2 &&
			burstFrames[0].kind === 'update' &&
			burstFrames[0].update.is === 'poses' &&
			burstFrames[0].update.poses.length === 64 &&
			burstFrames[1].kind === 'update' &&
			burstFrames[1].update.is === 'poses' &&
			burstFrames[1].update.poses.length === 6,
		`expected 64+6 chunks, got ${burstFrames.length} frames`
	);
	for (const f of burstFrames) oracle.apply(f, 'burst');
	if (
		burstFrames[0].kind === 'update' &&
		burstFrames[0].update.is === 'poses'
	) {
		assert(
			burstFrames[0].update.poses[0].dtUs === 0 &&
				burstFrames[0].update.poses[1].dtUs === 4167,
			'dtUs computed accurately from coalesced timeStamp'
		);
	}

	// Huge >100 ms timestamp gap clamps cleanly to MAX_TABLET_DT_US (100000):
	const gapFrames = tab.handle(
		'move',
		-1,
		1 | 2,
		[mkPenSample(100, 100, 1000, 0.5), mkPenSample(102, 102, 1500, 0.5)],
		fit,
		fit.surface
	);
	assert(
		gapFrames.length === 1 &&
			gapFrames[0].kind === 'update' &&
			gapFrames[0].update.is === 'poses' &&
			gapFrames[0].update.poses[1].dtUs === MAX_TABLET_DT_US,
		'large dtUs gap clamped to 100000'
	);
	for (const f of gapFrames) oracle.apply(f, 'gap');

	// 2d. Eraser switch (button=5, buttons=32): emits proximityOut + proximityIn(eraser, ContactPose).
	const eraserFrames = tab.handle(
		'down',
		5,
		32,
		[mkPenSample(200, 200, 400, 0.8)],
		fit,
		fit.surface
	);
	assert(
		eraserFrames.length === 2 &&
			eraserFrames[0].kind === 'proximityOut' &&
			eraserFrames[1].kind === 'proximityIn' &&
			eraserFrames[1].proximityIn.tool === 'eraser' &&
			eraserFrames[1].proximityIn.pose.state === 'contact',
		`unexpected eraser switch frames: ${JSON.stringify(eraserFrames.map((f) => f.kind))}`
	);
	for (const f of eraserFrames) oracle.apply(f, 'eraser-down');

	// 2e. Eraser lift (button=5, buttons=0) stays in eraser tool and emits update(poses: [HoverPose]).
	const eraserUp = tab.handle(
		'up',
		5,
		0,
		[mkPenSample(200, 200, 410, 0)],
		fit,
		fit.surface
	);
	assert(
		eraserUp.length === 1 &&
			eraserUp[0].kind === 'update' &&
			eraserUp[0].update.is === 'poses' &&
			eraserUp[0].update.poses[0].state === 'hover' &&
			tab.tool === 'eraser' &&
			!tab.tipDown,
		'eraser lift keeps eraser tool with HoverPose'
	);
	for (const f of eraserUp) oracle.apply(f, 'eraser-up');

	// 2f. proximityOut leaves cleanly and second proximityOut is idempotent undefined.
	const outFrame = tab.proximityOut();
	assert(outFrame?.kind === 'proximityOut', 'proximityOut emitted');
	if (outFrame !== undefined) oracle.apply(outFrame, 'prox-out');
	assert(tab.proximityOut() === undefined, 'second proximityOut is undefined');

	// 2g. Direct entry with barrel button held emits proximityIn + update(buttons).
	const directBarrel = tab.handle(
		'down',
		0,
		1 | 2,
		[mkPenSample(120, 120, 500, 0.6)],
		fit,
		fit.surface
	);
	assert(
		directBarrel.length === 2 &&
			directBarrel[0].kind === 'proximityIn' &&
			directBarrel[0].proximityIn.pose.state === 'contact' &&
			directBarrel[1].kind === 'update' &&
			directBarrel[1].update.is === 'buttons' &&
			directBarrel[1].update.buttons.length === 1,
		'direct entry with barrel button emits proximityIn + update(buttons)'
	);
	for (const f of directBarrel) oracle.apply(f, 'direct-barrel');
}

// ---------------------------------------------------------------------------
// 3. Seeded property-based oracle test across 10,000 randomized stylus sessions.
const RUNS = 10_000;
const STEPS = 45;

const reached = {
	proximityInPen: 0,
	proximityInEraser: 0,
	toolSwitchPenToEraser: 0,
	toolSwitchEraserToPen: 0,
	tipDown: 0,
	tipUp: 0,
	barrelPress: 0,
	barrelRelease: 0,
	buttonsOnlyUpdate: 0,
	coalescedMulti: 0,
	proximityOut: 0,
	reset: 0,
};

const KINDS: readonly PenEventKind[] = ['move', 'down', 'up'];
const BUTTONS: readonly number[] = [-1, 0, 1, 2, 3, 5];

if (fit !== undefined) {
	for (let seed = 1; seed <= RUNS; seed++) {
		const draw = random(seed);
		const tab = new TabletState();
		const oracle = new DaemonTabletOracle();
		let ts = 1000;

		for (let step = 0; step < STEPS; step++) {
			const r = draw(100);
			if (r < 12) {
				const out = tab.proximityOut();
				if (out !== undefined) {
					reached.proximityOut++;
					oracle.apply(out, `seed ${seed} out`);
				}
				continue;
			}
			if (r < 18) {
				tab.reset();
				oracle.leave();
				reached.reset++;
				continue;
			}

			const kind = KINDS[draw(KINDS.length)];
			const button = kind === 'move' ? -1 : BUTTONS[draw(BUTTONS.length)];
			const maskBits = [0, 1, 2, 3, 4, 5, 6, 8, 9, 32, 34];
			const buttons = maskBits[draw(maskBits.length)];
			const count = draw(6) === 0 ? 2 + draw(5) : 1;
			if (count > 1) reached.coalescedMulti++;

			const samples: DomPenSample[] = [];
			for (let i = 0; i < count; i++) {
				ts += draw(150);
				samples.push({
					clientX: draw(1400) - 50,
					clientY: draw(800) - 40,
					pressure: draw(101) / 100,
					tiltX: draw(181) - 90,
					tiltY: draw(181) - 90,
					...(draw(2) === 0
						? {
								altitudeAngle: (draw(100) / 100) * (Math.PI / 2),
								azimuthAngle: (draw(360) * Math.PI) / 180,
							}
						: {}),
					twist: draw(400) - 20,
					timeStamp: ts,
				});
			}

			const prevTool = oracle.tool;
			const frames = tab.handle(
				kind,
				button,
				buttons,
				samples,
				fit,
				fit.surface
			);
			for (const f of frames) {
				const wasTipDown = oracle.tipDown;
				if (f.kind === 'proximityIn') {
					if (f.proximityIn.tool === 'pen') {
						reached.proximityInPen++;
						if (prevTool === 'eraser') reached.toolSwitchEraserToPen++;
					} else {
						reached.proximityInEraser++;
						if (prevTool === 'pen') reached.toolSwitchPenToEraser++;
					}
					if (f.proximityIn.pose.state === 'contact') reached.tipDown++;
				} else if (f.kind === 'update') {
					if (f.update.is === 'poses') {
						const nowDown =
							f.update.poses[f.update.poses.length - 1].state === 'contact';
						if (!wasTipDown && nowDown) reached.tipDown++;
						if (wasTipDown && !nowDown) reached.tipUp++;
						for (const b of f.update.buttons) {
							if (b.state === 'pressed') reached.barrelPress++;
							else reached.barrelRelease++;
						}
					} else {
						reached.buttonsOnlyUpdate++;
						for (const b of f.update.buttons) {
							if (b.state === 'pressed') reached.barrelPress++;
							else reached.barrelRelease++;
						}
					}
				}
				oracle.apply(f, `seed ${seed} step ${step}`);
			}

			assert(
				tab.inProximity === oracle.inProximity &&
					tab.tipDown === oracle.tipDown &&
					tab.tool === oracle.tool &&
					tab.heldButtonsCount === oracle.heldButtons.size,
				`seed ${seed} step ${step}: state diverged from oracle`
			);
		}
	}
}

for (const [clause, n] of Object.entries(reached)) {
	assert(n > 0, `tablet.test: never reached ${clause}`);
}
console.log(`tablet: ${RUNS} runs ok`, reached);
