// Property-based & scenario tests for physical 144-key HID KeyboardState:
//   node web/src/keyboard.test.ts
// Runs against a strict daemon InputState oracle (proto/skiff.proto + Stage 3 rules) AND
// encodes every emitted Up through web/src/wire/index.ts to prove 100% wire validity.

import {
	KeyboardState,
	chunkTextCommit,
	isModifierKey,
	textPaste,
	type DomKeyEvent,
} from './client/keyboard-state.ts';
import {
	KEY_USAGES,
	MAX_SELECTION_BYTES,
	decodeUp,
	encodeUp,
	keyFromDomCode,
	type KeyUsage,
	type Up,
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

/** Exact replica of the daemon's synchronous InputState protocol validator. */
class DaemonInputOracle {
	focused = false;
	readonly held = new Set<KeyUsage>();

	apply(up: Up, ctx: string): void {
		// Also validate through protobuf wire encoder!
		encodeUp(up);
		switch (up.kind) {
			case 'keyboardEnter':
				assert(!this.focused, `${ctx}: KeyboardEnter while already focused`);
				this.focused = true;
				this.held.clear();
				for (const u of up.keyboardEnter.pressed) {
					assert(!this.held.has(u), `${ctx}: duplicate ${u} in KeyboardEnter`);
					this.held.add(u);
				}
				break;
			case 'key': {
				assert(
					this.focused,
					`${ctx}: Key(${up.key.usage}) before KeyboardEnter`
				);
				const { usage, state } = up.key;
				if (state === 'pressed') {
					assert(!this.held.has(usage), `${ctx}: double-press ${usage}`);
					this.held.add(usage);
				} else if (state === 'repeated') {
					assert(this.held.has(usage), `${ctx}: repeat unheld ${usage}`);
				} else {
					assert(this.held.has(usage), `${ctx}: release unheld ${usage}`);
					this.held.delete(usage);
				}
				break;
			}
			case 'leave':
				this.focused = false;
				this.held.clear();
				break;
			case 'textCommit':
			case 'textDelete':
			case 'deliver':
				break;
			default:
				throw new Error(`${ctx}: unexpected Up.${up.kind}`);
		}
	}
}

function mkEvent(
	code: string,
	overrides: Partial<DomKeyEvent> = {}
): DomKeyEvent {
	return {
		code,
		key: overrides.key ?? code,
		repeat: overrides.repeat ?? false,
		isComposing: overrides.isComposing ?? false,
		ctrlKey: overrides.ctrlKey ?? false,
		shiftKey: overrides.shiftKey ?? false,
		altKey: overrides.altKey ?? false,
		metaKey: overrides.metaKey ?? false,
		capsLock: overrides.capsLock ?? false,
		numLock: overrides.numLock ?? false,
	};
}

// ---------------------------------------------------------------------------
// 1. All 144 physical HID usages resolve via keyFromDomCode.

assert(KEY_USAGES.length === 144, 'expected 144 KEY_USAGES');
for (const u of KEY_USAGES) {
	assert(keyFromDomCode(u) === u, `keyFromDomCode(${u}) failed`);
}

// ---------------------------------------------------------------------------
// 2. Targeted invariant scenarios.

// 2a. Pressing a modifier as the first key excludes itself & its family from KeyboardEnter!
{
	const kb = new KeyboardState(false);
	const oracle = new DaemonInputOracle();
	const r = kb.keyDown(
		mkEvent('ShiftRight', { shiftKey: true, ctrlKey: true, capsLock: true })
	);
	assert(r.consumed, 'modifier press consumed');
	for (const u of r.ups) oracle.apply(u, 'mod-first');
	assert(r.ups.length === 2, 'KeyboardEnter + Key');
	assert(r.ups[0].kind === 'keyboardEnter', 'first is KeyboardEnter');
	if (r.ups[0].kind === 'keyboardEnter') {
		assert(
			r.ups[0].keyboardEnter.pressed.join(',') === 'ControlLeft',
			`expected only ControlLeft, got ${r.ups[0].keyboardEnter.pressed.join(',')}`
		);
		assert(
			r.ups[0].keyboardEnter.locked.join(',') === 'caps',
			'expected CapsLock in locked'
		);
	}
	assert(
		r.ups[1].kind === 'key' &&
			r.ups[1].key.usage === 'ShiftRight' &&
			r.ups[1].key.state === 'pressed',
		'second is ShiftRight pressed'
	);
}

// 2b. Opposite-side release of a synthesized modifier (ShiftRight releasing synthesized ShiftLeft).
{
	const kb = new KeyboardState(false);
	const oracle = new DaemonInputOracle();
	for (const u of kb.keyDown(mkEvent('KeyA', { shiftKey: true })).ups) {
		oracle.apply(u, 'enter-shift');
	}
	assert(oracle.held.has('ShiftLeft') && oracle.held.has('KeyA'), 'both held');
	for (const u of kb.keyUp(mkEvent('ShiftRight', { shiftKey: false }))) {
		oracle.apply(u, 'opposite-up');
	}
	assert(!oracle.held.has('ShiftLeft'), 'ShiftLeft released via ShiftRight up');
	assert(oracle.held.has('KeyA'), 'KeyA still held');
}

// 2c. OS-swallowed keyup recovery (second non-repeat keydown for already held key).
{
	const kb = new KeyboardState(false);
	const oracle = new DaemonInputOracle();
	for (const u of kb.keyDown(mkEvent('KeyA')).ups) oracle.apply(u, 'first');
	const second = kb.keyDown(mkEvent('KeyA'));
	for (const u of second.ups) oracle.apply(u, 'swallowed');
	assert(
		second.ups.length === 2 &&
			second.ups[0].kind === 'key' &&
			second.ups[0].key.state === 'released' &&
			second.ups[1].kind === 'key' &&
			second.ups[1].key.state === 'pressed',
		'must emit released then pressed on swallowed keyup'
	);
}

// 2d. macOS Meta keyup cleanup releases non-modifier keys BEFORE releasing Meta.
{
	const kb = new KeyboardState(true);
	const oracle = new DaemonInputOracle();
	for (const u of kb.keyDown(mkEvent('MetaLeft', { metaKey: true })).ups) {
		oracle.apply(u, 'mac-meta-down');
	}
	for (const u of kb.keyDown(mkEvent('KeyC', { metaKey: true, key: 'c' }))
		.ups) {
		oracle.apply(u, 'mac-c-down');
	}
	const up = kb.keyUp(mkEvent('MetaLeft', { metaKey: false }));
	for (const u of up) oracle.apply(u, 'mac-meta-up');
	assert(up.length === 2, 'macOS Meta up releases KeyC then MetaLeft');
	assert(
		up[0].kind === 'key' &&
			up[0].key.usage === 'KeyC' &&
			up[0].key.state === 'released',
		'KeyC released first'
	);
	assert(
		up[1].kind === 'key' &&
			up[1].key.usage === 'MetaLeft' &&
			up[1].key.state === 'released',
		'MetaLeft released second'
	);
	assert(oracle.held.size === 0, 'nothing left held');
}

// 2e. Async paste queuing preserves strict order & cancels cleanly on leave.
{
	const kb = new KeyboardState(true);
	const oracle = new DaemonInputOracle();
	for (const u of kb.keyDown(mkEvent('MetaLeft', { metaKey: true })).ups) {
		oracle.apply(u, 'paste-meta');
	}
	// Cmd+V deferred for browser paste event:
	const vDown = kb.keyDown(mkEvent('KeyV', { metaKey: true, key: 'v' }));
	assert(!vDown.consumed && vDown.ups.length === 0, 'Cmd+V deferred');
	const gen = kb.beginClipboardRead();
	// Keys typed while async image conversion is running are queued:
	const vUp = kb.keyUp(mkEvent('KeyV', { metaKey: true, key: 'v' }));
	const metaUp = kb.keyUp(mkEvent('MetaLeft', { metaKey: false }));
	const enterDown = kb.keyDown(mkEvent('Enter', { key: 'Enter' }));
	assert(
		vUp.length === 0 && metaUp.length === 0 && enterDown.ups.length === 0,
		'all queued while readingClipboard'
	);
	// Clipboard finishes -> flush in exact order:
	const flushed = kb.finishPaste(gen);
	for (const u of flushed) oracle.apply(u, 'paste-flush');
	const summary = flushed
		.filter((u): u is Extract<Up, { kind: 'key' }> => u.kind === 'key')
		.map((u) => `${u.key.usage}:${u.key.state}`);
	assert(
		summary.join(',') ===
			'KeyV:pressed,KeyV:released,MetaLeft:released,Enter:pressed',
		`unexpected paste flush order: ${summary.join(',')}`
	);

	// Stale generation after leave() must flush nothing:
	oracle.apply(kb.leave(), 'paste-leave');
	kb.keyDown(mkEvent('KeyV', { metaKey: true, key: 'v' }));
	const staleGen = kb.beginClipboardRead();
	oracle.apply(kb.leave(), 'cancel-paste');
	assert(kb.finishPaste(staleGen).length === 0, 'stale paste must not flush');
}

// Native text paste can arrive without a physical shortcut (voice tools, menu).
// Never chunk, trim, normalize or turn a trailing newline into a Return key.
{
	const kb = new KeyboardState(true);
	for (const text of [
		' \t\r\n\n ',
		'\uFEFFe\u0301 ≠ é 👩🏾‍🚀 中文\r\n\tsecond\rthird\n',
		'🐚'.repeat(4097),
	]) {
		const ups = kb.pasteText(text);
		assert(ups.length === 1, 'one voice paste, no shortcut');
		const up = decodeUp(encodeUp(ups[0]));
		assert(
			up.kind === 'deliver' &&
				up.deliver.payload.kind === 'text' &&
				up.deliver.payload.text === text &&
				!up.deliver.submit &&
				up.deliver.target === undefined,
			'paste into current focus preserves exact UTF-8 and never submits'
		);
	}
	const limit = '🐚'.repeat(MAX_SELECTION_BYTES / 4);
	assert(textPaste(limit)?.kind === 'deliver', '16 MiB inclusive');
	for (const invalid of ['', 'x\0y', '\ud800', 'a\udfff', limit + 'x']) {
		assert(
			kb.pasteText(invalid).length === 0,
			'reject invalid paste atomically'
		);
	}
	const image = kb.beginClipboardRead();
	assert(kb.pasteText('queued').length === 0, 'wait for a menu image paste');
	assert(kb.finishPaste(image)[0]?.kind === 'deliver', 'release queued text');
}

// A successful paste consumes only the deferred V. No duplicate key replay,
// even on macOS when keyup is swallowed. Never paste stale data on refusal.
for (const mac of [true, false]) {
	const kb = new KeyboardState(mac);
	const oracle = new DaemonInputOracle();
	const mod = mac ? 'MetaLeft' : 'ControlLeft';
	const flags = mac ? { metaKey: true } : { ctrlKey: true };
	for (const up of kb.keyDown(mkEvent(mod, flags)).ups) oracle.apply(up, mod);
	const v = mkEvent('KeyV', { ...flags, key: 'v' });
	kb.keyDown(v);
	const gen = kb.pasteGeneration;
	const paste = kb.pasteText('test');
	assert(paste.length === 1 && paste[0].kind === 'deliver', 'consume V');
	assert(
		!kb.hasPendingPaste && kb.flushAwaitingPaste(gen).length === 0,
		'no timer replay'
	);
	if (!mac) assert(kb.keyUp(v).length === 0, 'no stray V release');
	kb.keyDown(v);
	assert(kb.pasteText('bad\0text').length === 0, 'no stale V on refusal');
	for (const up of kb.keyUp(mkEvent(mod))) oracle.apply(up, mod);
	assert(oracle.held.size === 0, 'modifier release survives paste');

	// A second, shortcut-free paste must not overtake a pending file read.
	kb.keyDown(v);
	const read = kb.beginClipboardRead();
	kb.keyUp(v);
	kb.keyUp(mkEvent(mod));
	assert(kb.pasteText('second').length === 0, 'wait for image paste');
	kb.keyDown(mkEvent('Space'));
	const flushed = kb.finishPaste(read);
	assert(flushed.at(-2)?.kind === 'deliver', 'paste ordered before next key');
	for (const up of flushed) oracle.apply(up, 'image then text');
	kb.keyDown(v);
	const stale = kb.beginClipboardRead();
	kb.pasteText('cancelled');
	kb.resetLocal();
	assert(kb.finishPaste(stale).length === 0, 'reset drops queued text');
}

// 2g. Regression: Cmd+Shift+V / Ctrl+Cmd+V / Ctrl+Shift+V must NOT enter awaitingPaste deadlock.
{
	const mac = new KeyboardState(true);
	const macOracle = new DaemonInputOracle();
	for (const u of mac.keyDown(mkEvent('MetaLeft', { metaKey: true })).ups) {
		macOracle.apply(u, 'cmd-shift-v-meta');
	}
	for (const u of mac.keyDown(
		mkEvent('ShiftLeft', { metaKey: true, shiftKey: true })
	).ups) {
		macOracle.apply(u, 'cmd-shift-v-shift');
	}
	const shiftV = mac.keyDown(
		mkEvent('KeyV', { metaKey: true, shiftKey: true, key: 'V' })
	);
	assert(
		shiftV.consumed && !mac.hasPendingPaste,
		'macOS Cmd+Shift+V must be consumed immediately, never awaitingPaste'
	);
	for (const u of shiftV.ups) macOracle.apply(u, 'cmd-shift-v-down');
	assert(macOracle.held.has('KeyV'), 'KeyV pressed immediately on Cmd+Shift+V');

	const ctrlCmdV = mac.keyDown(
		mkEvent('KeyV', { metaKey: true, ctrlKey: true, key: 'v' })
	);
	assert(
		ctrlCmdV.consumed && !mac.hasPendingPaste,
		'macOS Ctrl+Cmd+V must not defer paste'
	);
	for (const u of ctrlCmdV.ups) macOracle.apply(u, 'ctrl-cmd-v');

	const lin = new KeyboardState(false);
	const linShiftV = lin.keyDown(
		mkEvent('KeyV', { ctrlKey: true, shiftKey: true, key: 'V' })
	);
	assert(
		linShiftV.consumed && !lin.hasPendingPaste,
		'non-Mac Ctrl+Shift+V must not defer paste'
	);
	const linMetaV = lin.keyDown(
		mkEvent('KeyV', { ctrlKey: true, metaKey: true, key: 'v' })
	);
	assert(
		linMetaV.consumed && !lin.hasPendingPaste,
		'non-Mac Ctrl+Meta+V must not defer paste'
	);
}

// 2h. Regression: awaitingPaste flushes cleanly if Meta releases before paste fires (macOS swallowed KeyV keyup)
//     and via bounded flushAwaitingPaste safety timer.
{
	const kb = new KeyboardState(true);
	const oracle = new DaemonInputOracle();
	for (const u of kb.keyDown(mkEvent('MetaLeft', { metaKey: true })).ups) {
		oracle.apply(u, 'meta-flush-down');
	}
	const defer = kb.keyDown(mkEvent('KeyV', { metaKey: true, key: 'v' }));
	assert(!defer.consumed && kb.hasPendingPaste, 'Cmd+V deferred');
	// macOS swallows KeyV keyup while Meta is held; releasing MetaLeft must flush awaitingPaste!
	const flushed = kb.keyUp(mkEvent('MetaLeft', { metaKey: false }));
	assert(!kb.hasPendingPaste, 'MetaLeft up must flush awaitingPaste');
	for (const u of flushed) oracle.apply(u, 'meta-flush-up');
	assert(oracle.held.size === 0, 'KeyV and MetaLeft both released cleanly');

	// Bounded flushAwaitingPaste timer safety fallback:
	for (const u of kb.keyDown(mkEvent('MetaLeft', { metaKey: true })).ups) {
		oracle.apply(u, 'timer-meta');
	}
	kb.keyDown(mkEvent('KeyV', { metaKey: true, key: 'v' }));
	const gen = kb.pasteGeneration;
	const timerFlush = kb.flushAwaitingPaste(gen);
	assert(
		!kb.hasPendingPaste && timerFlush.length > 0,
		'timer flushes awaitingPaste'
	);
	for (const u of timerFlush) oracle.apply(u, 'timer-flush');
	assert(
		kb.flushAwaitingPaste(gen).length === 0,
		'second flushAwaitingPaste is a no-op'
	);
}

// 2i. Regression: explicitly held modifiers (not synthesized) are reconciled when OS swallows their keyup.
{
	const kb = new KeyboardState(false);
	const oracle = new DaemonInputOracle();
	for (const u of kb.keyDown(mkEvent('ControlLeft', { ctrlKey: true })).ups) {
		oracle.apply(u, 'explicit-ctrl-down');
	}
	assert(oracle.held.has('ControlLeft'), 'ControlLeft explicitly held');
	// OS swallows ControlLeft keyup; next KeyA reports ctrlKey: false.
	const aDown = kb.keyDown(mkEvent('KeyA', { ctrlKey: false, key: 'a' }));
	for (const u of aDown.ups) oracle.apply(u, 'explicit-ctrl-reconcile');
	assert(
		!oracle.held.has('ControlLeft'),
		'stuck explicit ControlLeft released'
	);
	assert(oracle.held.has('KeyA'), 'KeyA pressed');
}

// 2j. Regression: first-key CapsLock does not invert lock state in KeyboardEnter.
{
	// CapsLock was OFF, user presses CapsLock -> browser reports capsLock: true (post-toggle).
	const kb1 = new KeyboardState(false);
	const oracle1 = new DaemonInputOracle();
	const r1 = kb1.keyDown(mkEvent('CapsLock', { capsLock: true }));
	for (const u of r1.ups) oracle1.apply(u, 'first-caps-on');
	assert(
		r1.ups[0].kind === 'keyboardEnter' &&
			r1.ups[0].keyboardEnter.locked.length === 0,
		'first-key CapsLock turning ON must send locked:[] before Key(CapsLock, pressed)'
	);

	// CapsLock was ON, user presses CapsLock -> browser reports capsLock: false (post-toggle).
	const kb2 = new KeyboardState(false);
	const oracle2 = new DaemonInputOracle();
	const r2 = kb2.keyDown(mkEvent('CapsLock', { capsLock: false }));
	for (const u of r2.ups) oracle2.apply(u, 'first-caps-off');
	assert(
		r2.ups[0].kind === 'keyboardEnter' &&
			r2.ups[0].keyboardEnter.locked.join(',') === 'caps',
		'first-key CapsLock turning OFF must send locked:[caps] before Key(CapsLock, pressed)'
	);

	// keyUp while composing is ignored cleanly.
	assert(
		kb1.keyUp(mkEvent('KeyA', { isComposing: true })).length === 0,
		'composing keyUp must emit nothing'
	);
}

// 2f. TextCommit chunking (UTF-8 <= 4096 bytes, surrogate-safe, NUL stripped) & TextDelete.
{
	const kb = new KeyboardState(false);
	const emoji = '😀'.repeat(1500); // 6000 UTF-8 bytes
	const chunks = chunkTextCommit(`a\0b${emoji}`);
	assert(chunks.length === 2, `expected 2 chunks, got ${chunks.length}`);
	const ups = kb.textCommit(`a\0b${emoji}`);
	for (const u of ups) encodeUp(u);
	assert(kb.textDelete(0, 0).length === 0, 'zero delete skipped');
	const delBoth = kb.textDelete(5000, 3);
	assert(
		delBoth.length === 1 &&
			delBoth[0].kind === 'textDelete' &&
			delBoth[0].textDelete.is === 'both' &&
			delBoth[0].textDelete.before === 1024 &&
			delBoth[0].textDelete.after === 3,
		'both-sided delete clamped to 1024'
	);
	encodeUp(delBoth[0]);
	const delBefore = kb.textDelete(4, 0);
	assert(
		delBefore.length === 1 &&
			delBefore[0].kind === 'textDelete' &&
			delBefore[0].textDelete.is === 'before' &&
			delBefore[0].textDelete.count === 4,
		'before-only delete'
	);
	encodeUp(delBefore[0]);
	const delAfter = kb.textDelete(0, 2);
	assert(
		delAfter.length === 1 &&
			delAfter[0].kind === 'textDelete' &&
			delAfter[0].textDelete.is === 'after' &&
			delAfter[0].textDelete.count === 2,
		'after-only delete'
	);
	encodeUp(delAfter[0]);
}

// ---------------------------------------------------------------------------
// 3. Seeded property-based test (15,000 runs across Mac & non-Mac) vs DaemonInputOracle.

const SAMPLE_CODES: readonly string[] = [
	'ControlLeft',
	'ControlRight',
	'ShiftLeft',
	'ShiftRight',
	'AltLeft',
	'AltRight',
	'MetaLeft',
	'MetaRight',
	'KeyA',
	'KeyC',
	'KeyV',
	'KeyZ',
	'Enter',
	'Space',
	'ArrowLeft',
	'Escape',
	'UnmappedKey',
];

const RUNS = 15_000;
const EVENTS = 45;

const reached = {
	enterWithMods: 0,
	modFirstExcluded: 0,
	swallowedKeyup: 0,
	repeatUnheld: 0,
	repeatHeld: 0,
	macMetaReleasedNonMod: 0,
	pasteFlushedByRead: 0,
	pasteFlushedByTriggerUp: 0,
	pasteCancelledByLeave: 0,
	leave: 0,
};

for (let seed = 1; seed <= RUNS; seed++) {
	const draw = random(seed);
	const isMac = seed % 2 === 0;
	const kb = new KeyboardState(isMac);
	const oracle = new DaemonInputOracle();
	let pendingGen: number | undefined = undefined;

	for (let step = 0; step < EVENTS; step++) {
		const r = draw(100);
		if (r < 6 && pendingGen !== undefined) {
			const flushed = kb.finishPaste(pendingGen);
			pendingGen = undefined;
			if (flushed.length > 0) reached.pasteFlushedByRead++;
			for (const u of flushed) oracle.apply(u, `seed ${seed} finishPaste`);
			continue;
		}
		if (r < 14) {
			if (kb.hasPendingPaste) reached.pasteCancelledByLeave++;
			pendingGen = undefined;
			oracle.apply(kb.leave(), `seed ${seed} leave`);
			reached.leave++;
			continue;
		}
		const code = SAMPLE_CODES[draw(SAMPLE_CODES.length)];
		const e = mkEvent(code, {
			key: code === 'KeyV' ? 'v' : code,
			repeat: draw(5) === 0,
			isComposing: draw(12) === 0,
			ctrlKey: draw(3) === 0,
			shiftKey: draw(3) === 0,
			altKey: draw(4) === 0,
			metaKey: draw(3) === 0,
			capsLock: draw(5) === 0,
			numLock: draw(5) === 0,
		});
		const usage = keyFromDomCode(code);

		if (r < 62) {
			const wasFocused = oracle.focused;
			const wasHeld = usage !== undefined && oracle.held.has(usage);
			const res = kb.keyDown(e);
			if (!res.consumed && kb.hasPendingPaste && draw(2) === 0) {
				pendingGen = kb.beginClipboardRead();
			}
			for (const u of res.ups) {
				if (u.kind === 'keyboardEnter' && u.keyboardEnter.pressed.length > 0) {
					reached.enterWithMods++;
				}
				if (
					!wasFocused &&
					usage !== undefined &&
					isModifierKey(usage) &&
					u.kind === 'keyboardEnter'
				) {
					reached.modFirstExcluded++;
				}
				if (
					wasHeld &&
					!e.repeat &&
					u.kind === 'key' &&
					u.key.state === 'released'
				) {
					reached.swallowedKeyup++;
				}
				if (
					!wasHeld &&
					e.repeat &&
					u.kind === 'key' &&
					u.key.state === 'pressed'
				) {
					reached.repeatUnheld++;
				}
				if (
					wasHeld &&
					e.repeat &&
					u.kind === 'key' &&
					u.key.state === 'repeated'
				) {
					reached.repeatHeld++;
				}
				oracle.apply(u, `seed ${seed} step ${step} down ${code}`);
			}
		} else {
			const hasPending = (): boolean => kb.hasPendingPaste;
			const hadPendingNoRead = hasPending() && pendingGen === undefined;
			const heldNonModsBefore = [...oracle.held].filter(
				(u) => !isModifierKey(u)
			).length;
			const ups = kb.keyUp(e);
			if (hadPendingNoRead && !hasPending()) {
				reached.pasteFlushedByTriggerUp++;
			}
			if (
				isMac &&
				(usage === 'MetaLeft' || usage === 'MetaRight') &&
				heldNonModsBefore > 0 &&
				ups.some((u) => u.kind === 'key' && !isModifierKey(u.key.usage))
			) {
				reached.macMetaReleasedNonMod++;
			}
			for (const u of ups) {
				oracle.apply(u, `seed ${seed} step ${step} up ${code}`);
			}
		}
	}
}

for (const [clause, n] of Object.entries(reached)) {
	assert(n > 0, `keyboard.test: never reached ${clause}`);
}
console.log(`keyboard: ${RUNS} runs ok`, reached);
