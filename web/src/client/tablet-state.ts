// Pure browser Pen / Stylus state machine mirroring the daemon's Tablet InputState:
// OutOfProximity | InProximity(tool, tipDown, heldButtons).
// Converts W3C PointerEvent (Level 2 tiltX/tiltY + Level 3 altitudeAngle/azimuthAngle,
// pressure, twist, coalesced timestamps, barrel & eraser buttons) into schema-valid TabletFrames.

import type {
	TabletButton,
	TabletButtonChange,
	TabletFrame,
	TabletSample,
	TabletTip,
	TabletTool,
} from '../wire/types.ts';
import { clientToPoint, type Fit, type SurfaceRect } from './fit.ts';

export const MAX_TABLET_PRESSURE = 65_535;
export const MAX_TABLET_TILT_256 = 23_040;
export const TABLET_ROTATION_MOD = 92_160;
export const MAX_TABLET_DT_US = 100_000;
export const MAX_TABLET_BATCH = 64;

const RAD_TO_TILT_256 = (180 / Math.PI) * 256;

const TABLET_BUTTON_BITS: readonly (readonly [number, TabletButton])[] = [
	[2, 'stylus'],
	[4, 'stylus2'],
	[8, 'stylus3'],
];

/** Pure subset of W3C PointerEvent needed to produce a TabletSample. */
export interface DomPenSample {
	readonly clientX: number;
	readonly clientY: number;
	readonly pressure: number;
	readonly tiltX: number;
	readonly tiltY: number;
	readonly altitudeAngle?: number;
	readonly azimuthAngle?: number;
	readonly twist: number;
	readonly timeStamp: number;
}

export type PenEventKind = 'move' | 'down' | 'up';

function clamp(v: number, min: number, max: number): number {
	return Math.max(min, Math.min(max, v));
}

function clampInt(v: number, min: number, max: number): number {
	return Math.max(min, Math.min(max, Math.round(v)));
}

/** Converts W3C PointerEvent button index for pen/eraser into its `buttons` bit. */
export function penButtonBit(domButton: number): number {
	switch (domButton) {
		case 0:
			return 1; // Pen tip contact
		case 1:
			return 4; // Secondary barrel switch (stylus2)
		case 2:
			return 2; // Primary barrel switch (stylus)
		case 3:
			return 8; // Tertiary barrel switch (stylus3)
		case 5:
			return 32; // Eraser contact / button
		default:
			return 0;
	}
}

/**
 * Computes (tiltX256, tiltY256) in 1/256th degrees (-23040..23040), preferring PE Level 3
 * spherical angles (`altitudeAngle`/`azimuthAngle`) when present for sub-degree precision.
 */
export function penTilt256(
	sample: Pick<
		DomPenSample,
		'tiltX' | 'tiltY' | 'altitudeAngle' | 'azimuthAngle'
	>
): readonly [number, number] {
	const alt = sample.altitudeAngle;
	const az = sample.azimuthAngle;
	const rawTx = Number.isFinite(sample.tiltX) ? sample.tiltX : 0;
	const rawTy = Number.isFinite(sample.tiltY) ? sample.tiltY : 0;
	if (
		alt !== undefined &&
		az !== undefined &&
		Number.isFinite(alt) &&
		Number.isFinite(az) &&
		!(alt === Math.PI / 2 && az === 0 && (rawTx !== 0 || rawTy !== 0))
	) {
		const clampedAlt = clamp(alt, 0, Math.PI / 2);
		const cosAlt = Math.cos(clampedAlt);
		const sinAlt = Math.sin(clampedAlt);
		const txRad = Math.atan2(cosAlt * Math.cos(az), sinAlt);
		const tyRad = Math.atan2(cosAlt * Math.sin(az), sinAlt);
		return [
			clampInt(
				txRad * RAD_TO_TILT_256,
				-MAX_TABLET_TILT_256,
				MAX_TABLET_TILT_256
			),
			clampInt(
				tyRad * RAD_TO_TILT_256,
				-MAX_TABLET_TILT_256,
				MAX_TABLET_TILT_256
			),
		];
	}
	return [
		clampInt(rawTx * 256, -MAX_TABLET_TILT_256, MAX_TABLET_TILT_256),
		clampInt(rawTy * 256, -MAX_TABLET_TILT_256, MAX_TABLET_TILT_256),
	];
}

/** Converts W3C PointerEvent.twist (degrees clockwise) into [0, 92159] in 1/256th degrees. */
export function penRotation256(twist: number): number {
	if (!Number.isFinite(twist)) return 0;
	const deg = ((twist % 360) + 360) % 360;
	return Math.round(deg * 256) % TABLET_ROTATION_MOD;
}

/** Maps a batch of coalesced browser pen samples into schema-valid TabletSamples. */
export function buildTabletSamples(
	raw: readonly DomPenSample[],
	fit: Fit,
	rect: SurfaceRect,
	tipDown: boolean
): TabletSample[] {
	const out: TabletSample[] = [];
	for (let i = 0; i < raw.length; i++) {
		const s = raw[i];
		const at = clientToPoint(fit, s.clientX, s.clientY, rect);
		const pressure = tipDown
			? clampInt(
					(Number.isFinite(s.pressure) ? s.pressure : 0) * MAX_TABLET_PRESSURE,
					0,
					MAX_TABLET_PRESSURE
				)
			: 0;
		const [tiltX256, tiltY256] = penTilt256(s);
		const rotation256 = penRotation256(s.twist);
		const rawDtUs =
			i === 0
				? 0
				: Number.isFinite(s.timeStamp) && Number.isFinite(raw[i - 1].timeStamp)
					? (s.timeStamp - raw[i - 1].timeStamp) * 1000
					: 0;
		const dtUs = clampInt(rawDtUs, 0, MAX_TABLET_DT_US);
		out.push({
			at,
			pressure,
			distance: 0,
			tiltX256,
			tiltY256,
			rotation256,
			dtUs,
		});
	}
	return out;
}

type Proximity =
	| { readonly s: 'out' }
	| {
			readonly s: 'in';
			readonly tool: TabletTool;
			tipDown: boolean;
			readonly heldButtons: Set<TabletButton>;
	  };

function withZeroDt(sample: TabletSample): TabletSample {
	return sample.dtUs === 0 ? sample : { ...sample, dtUs: 0 };
}

export class TabletState {
	#state: Proximity = { s: 'out' };

	get inProximity(): boolean {
		return this.#state.s === 'in';
	}

	get tipDown(): boolean {
		return this.#state.s === 'in' && this.#state.tipDown;
	}

	get tool(): TabletTool | undefined {
		return this.#state.s === 'in' ? this.#state.tool : undefined;
	}

	get heldButtonsCount(): number {
		return this.#state.s === 'in' ? this.#state.heldButtons.size : 0;
	}

	/**
	 * Processes one browser pen event (with its coalesced samples) and returns the ordered
	 * sequence of schema-valid TabletFrames to send over `Up.tablet`.
	 */
	handle(
		kind: PenEventKind,
		button: number,
		buttons: number,
		rawSamples: readonly DomPenSample[],
		fit: Fit,
		rect: SurfaceRect
	): TabletFrame[] {
		if (rawSamples.length === 0) return [];

		const bit = penButtonBit(button);
		const effectiveButtons =
			kind === 'down'
				? buttons | bit
				: kind === 'up'
					? buttons & ~bit
					: buttons;

		const eraserActive = (effectiveButtons & 32) !== 0;
		const penTipActive = (effectiveButtons & 1) !== 0;

		let wantedTool: TabletTool;
		if (eraserActive) {
			wantedTool = 'eraser';
		} else if (kind === 'up' && button === 5) {
			wantedTool = 'eraser';
		} else if (penTipActive) {
			wantedTool = 'pen';
		} else if (this.#state.s === 'in') {
			wantedTool = this.#state.tool;
		} else {
			wantedTool = 'pen';
		}

		const wantedTipDown =
			wantedTool === 'eraser' ? eraserActive || penTipActive : penTipActive;

		const samples = buildTabletSamples(rawSamples, fit, rect, wantedTipDown);
		const frames: TabletFrame[] = [];

		// Switching between pen and eraser requires leaving proximity of the old tool first.
		if (this.#state.s === 'in' && this.#state.tool !== wantedTool) {
			frames.push({ kind: 'proximityOut' });
			this.#state = { s: 'out' };
		}

		let remaining: TabletSample[];
		if (this.#state.s === 'out') {
			const pose = withZeroDt(samples[0]);
			frames.push({
				kind: 'proximityIn',
				proximityIn: { tool: wantedTool, pose },
			});
			this.#state = {
				s: 'in',
				tool: wantedTool,
				tipDown: false,
				heldButtons: new Set(),
			};
			remaining = samples.slice(1);
		} else {
			remaining = samples;
		}

		let tipChange: TabletTip | undefined = undefined;
		if (this.#state.tipDown !== wantedTipDown) {
			this.#state.tipDown = wantedTipDown;
			tipChange = wantedTipDown ? 'down' : 'up';
		}

		const buttonChanges: TabletButtonChange[] = [];
		for (const [bBit, tb] of TABLET_BUTTON_BITS) {
			const down = (effectiveButtons & bBit) !== 0;
			if (down && !this.#state.heldButtons.has(tb)) {
				this.#state.heldButtons.add(tb);
				buttonChanges.push({ button: tb, state: 'pressed' });
			} else if (!down && this.#state.heldButtons.has(tb)) {
				this.#state.heldButtons.delete(tb);
				buttonChanges.push({ button: tb, state: 'released' });
			}
		}

		if (remaining.length === 0) {
			if (tipChange !== undefined || buttonChanges.length > 0) {
				frames.push({
					kind: 'motion',
					motion: {
						samples: [],
						...(tipChange !== undefined ? { tip: tipChange } : {}),
						buttons: buttonChanges,
					},
				});
			}
			return frames;
		}

		for (
			let offset = 0;
			offset < remaining.length;
			offset += MAX_TABLET_BATCH
		) {
			const end = Math.min(offset + MAX_TABLET_BATCH, remaining.length);
			const isLast = end === remaining.length;
			const chunk = remaining.slice(offset, end);
			chunk[0] = withZeroDt(chunk[0]);
			frames.push({
				kind: 'motion',
				motion: {
					samples: chunk,
					...(isLast && tipChange !== undefined ? { tip: tipChange } : {}),
					buttons: isLast ? buttonChanges : [],
				},
			});
		}

		return frames;
	}

	/** Leaves proximity cleanly (releases tip & held barrel buttons on the daemon). */
	proximityOut(): TabletFrame | undefined {
		if (this.#state.s === 'out') return undefined;
		this.#state = { s: 'out' };
		return { kind: 'proximityOut' };
	}

	/** Clears local state without emitting a frame (paired with Up.leave or session reset). */
	reset(): void {
		this.#state = { s: 'out' };
	}
}
