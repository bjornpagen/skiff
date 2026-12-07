// Writes apple/Fixtures/page.jsonl: what the page says to the daemon, from the page's own
// modules, over generated cases. The Apple viewer's tests (apple/Tests) read the file and
// hold the viewer's input code to it: the same events must come to the same commands.
//   node apple/Fixtures/page.mjs          writes the file
//   node apple/Fixtures/page.mjs --check  fails if the file is not what this writes
//
// The modules run as they are: web/src/protocol.ts's `cmd`, and web/src/client's keyboard,
// clipboard, pointer and resize, each set up on a fake of the few things of a browser it
// touches (an element that keeps its listeners, a window, the frame callbacks, the
// clipboard), and driven by events. The page's modules are bundled, so they import each
// other with no extension: a resolve hook adds it. pointer.ts's touch gestures need a
// document and are no part of this: they are replaced by one that does nothing, and no
// touch event is made.
//
// A line is a case. Text is said as its UTF-8 in hex and a float by its bits in hex, so no
// reader of JSON stands between a case and its bytes.
import { readFileSync, writeFileSync } from 'node:fs';
import { registerHooks } from 'node:module';

const TOUCH = 'voxl-fixture:touch';

registerHooks({
	resolve(specifier, context, nextResolve) {
		if (specifier === './touch' && context.parentURL?.endsWith('/pointer.ts'))
			return { url: TOUCH, shortCircuit: true };
		const bare = /^\.{1,2}\//.test(specifier) && !/\.[a-z]+$/.test(specifier);
		return nextResolve(bare ? `${specifier}.ts` : specifier, context);
	},
	load(url, context, nextLoad) {
		if (url !== TOUCH) return nextLoad(url, context);
		const nothing = '{ move() {}, down() {}, up() {}, cancel() {} }';
		return {
			format: 'module',
			source: `export const createTouch = () => (${nothing});`,
			shortCircuit: true,
		};
	},
});

/** Something that keeps its listeners, as an element or a window does. */
function target(more) {
	const listeners = new Map();
	return {
		addEventListener(type, heard) {
			listeners.set(type, [...(listeners.get(type) ?? []), heard]);
		},
		dispatch(type, event) {
			for (const heard of listeners.get(type) ?? []) heard(event);
		},
		/** Nothing listens any more: what listened was a case's that is over. */
		forget() {
			listeners.clear();
		},
		...more,
	};
}

// The browser, as far as the modules touch it.
const window = target({ innerWidth: 0, innerHeight: 0 });
let frames = [];
/** What the page wrote to the viewer's clipboard. */
let wrote = [];
Object.defineProperty(globalThis, 'window', { value: window });
Object.defineProperty(globalThis, 'requestAnimationFrame', {
	value: (callback) => frames.push(callback),
});
/** An input event, as far as the page reads one. */
class InputEvent {
	inputType = '';
	data = null;
	isComposing = false;
}
Object.defineProperty(globalThis, 'InputEvent', { value: InputEvent });
Object.defineProperty(globalThis, 'navigator', {
	value: {
		clipboard: {
			writeText(written) {
				wrote.push(written);
				return Promise.resolve();
			},
		},
	},
});

/** A frame of the display: the callbacks asked for run, and those they ask for wait for
 * the next. */
function frame() {
	const due = frames;
	frames = [];
	for (const callback of due) callback();
}

/** The page's promises settle, as they do between a browser's events. */
const settled = () => new Promise((resolve) => setImmediate(resolve));

const { cmd } = await import('../../web/src/protocol.ts');
const { setupKeyboard } = await import('../../web/src/client/keyboard.ts');
const { createClipboard } = await import('../../web/src/client/clipboard.ts');
const { setupPointer } = await import('../../web/src/client/pointer.ts');
const { createResize } = await import('../../web/src/client/resize.ts');

/** A small seeded generator (mulberry32, as web/src/keyboard.test.ts has it): the cases
 * repeat from their seed alone. */
function random(seed) {
	let a = seed >>> 0;
	const next = () => {
		a = (a + 0x6d2b79f5) >>> 0;
		let t = a;
		t = Math.imul(t ^ (t >>> 15), t | 1);
		t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
		return (t ^ (t >>> 14)) >>> 0;
	};
	const below = (n) => next() % n;
	return {
		next,
		below,
		pick: (of) => of[below(of.length)],
		once: (n) => below(n) === 0,
		/** A float from 0 to 1, of 53 bits. */
		unit: () => (next() * 2 ** 21 + (next() >>> 11)) / 2 ** 53,
	};
}

const hex = (said) => Buffer.from(said, 'utf8').toString('hex');
const float = new DataView(new ArrayBuffer(8));
/** A float by its bits. */
function bits(x) {
	float.setFloat64(0, x);
	return float.getBigUint64(0).toString(16).padStart(16, '0');
}

/** Text of any characters: ASCII, commas and controls among it, and the planes above. */
function text(rng, most) {
	let out = '';
	for (let i = rng.below(most + 1); i > 0; i--)
		out += String.fromCodePoint(
			rng.pick([
				() => rng.below(0x80),
				() => 0x80 + rng.below(0x780),
				() => 0x800 + rng.below(0xd000),
				() => 0x10000 + rng.below(0x100000),
			])()
		);
	return out;
}

/** A distance a scroll might say: near a tenth's half, where rounding decides; a whole
 * number; small either way of zero; or anything up to the daemon's bound. */
function distance(rng) {
	const sign = rng.once(2) ? -1 : 1;
	const tenths = rng.below(rng.pick([40, 4000, 10_485_760]));
	const nudge = (rng.below(5) - 2) * 2 ** -rng.pick([52, 44, 36, 30]);
	return rng.pick([
		() => sign * (tenths / 10 + 0.05 + nudge * Math.max(1, tenths / 10)),
		() => sign * (tenths / 10 + 0.05),
		() => (sign * tenths) / 10,
		() => sign * rng.below(1_048_577),
		() => sign * rng.unit() * 2 ** -rng.below(60),
		() => sign * rng.unit() * 2 ** rng.below(21),
		() => (sign < 0 ? -0 : 0),
		// At the daemon's bound, and past it, where it reads no distance.
		() => sign * (1_048_576 + (rng.below(41) - 20) / 100),
		() => sign * 2 ** (20 + rng.below(60)),
		() => rng.pick([NaN, Infinity, -Infinity]),
	])();
}

/** Every command, as `cmd` writes it, with what it was written from. */
function commands(rng) {
	const cases = [];
	const said = (command, textOf) =>
		cases.push({ kind: 'command', command, text: hex(textOf) });
	const coordinate = () => rng.below(65536) - 32768;
	for (let i = 0; i < 40; i++) {
		const [x, y] = [coordinate(), coordinate()];
		said({ move: { x, y } }, cmd.move(x, y));
		const button = rng.pick([1, 2, 3, 8, 9]);
		const down = rng.once(2);
		said({ button: { button, down } }, cmd.button(button, down));
		const keysym = rng.next() >>> rng.below(32);
		const act = rng.pick(['down', 'repeat', 'up']);
		said({ key: { keysym, act } }, cmd.key(keysym, act));
		const clipboard = text(rng, 12);
		said({ clipboard: hex(clipboard) }, cmd.clipboard(clipboard));
		const [w, h] = [rng.next() >>> rng.below(32), rng.next() >>> rng.below(32)];
		said({ resize: { w, h } }, cmd.resize(w, h));
	}
	for (let i = 0; i < 500; i++) {
		const [dx, dy] = [distance(rng), distance(rng)];
		said({ scrollPx: { dx: bits(dx), dy: bits(dy) } }, cmd.scrollPx(dx, dy));
	}
	said('releaseAll', cmd.releaseAll);
	for (const on of [true, false]) {
		said({ video: on }, cmd.video(on));
		said({ audio: on }, cmd.audio(on));
		said({ mic: on }, cmd.mic(on));
	}
	return cases;
}

const MODIFIER_KEYS = [
	['ControlLeft', 'Control', 'ctrl'],
	['ControlRight', 'Control', 'ctrl'],
	['MetaLeft', 'Meta', 'meta'],
	['MetaRight', 'Meta', 'meta'],
	['OSLeft', 'OS', 'meta'],
	['OSRight', 'Meta', 'meta'],
	['ShiftLeft', 'Shift', 'shift'],
	['ShiftRight', 'Shift', 'shift'],
	['AltLeft', 'Alt', 'alt'],
	['AltRight', 'Alt', 'alt'],
];
const OTHER_KEYS = [
	['KeyA', 'a'],
	['KeyX', 'X'],
	['KeyV', 'v'],
	['KeyV', 'V'],
	['Digit2', '@'],
	['Digit5', 'é'],
	['KeyE', '€'],
	['KeyO', 'ø'],
	['KeyG', '😀'],
	['Space', ' '],
	['Enter', 'Enter'],
	['NumpadEnter', 'Enter'],
	['Tab', 'Tab'],
	['Backspace', 'Backspace'],
	['Delete', 'Delete'],
	['Escape', 'Escape'],
	['ArrowLeft', 'ArrowLeft'],
	['ArrowDown', 'ArrowDown'],
	['Home', 'Home'],
	['PageUp', 'PageUp'],
	['F5', 'F5'],
	['F24', 'F24'],
	['F25', 'F25'],
	['CapsLock', 'CapsLock'],
	['ContextMenu', 'ContextMenu'],
	['AltRight', 'AltGraph'],
	['Quote', 'Dead'],
	['KeyN', 'Unidentified'],
	['', 'Process'],
	['IntlBackslash', '§'],
	['Numpad1', '1'],
	['Minus', '́'],
];
const EDITS = [
	'insertText',
	'deleteContentBackward',
	'deleteContentForward',
	'insertLineBreak',
	'insertParagraph',
	'historyUndo',
];

/** The letters a key event's flags are said by, in a case. */
const FLAGS = {
	ctrl: 'c',
	meta: 'm',
	shift: 's',
	alt: 'a',
	altGraph: 'g',
	repeat: 'r',
	composing: 'i',
};

/** A key event: as a case says it (its code, its key, and the letters of the flags that
 * are set), and as the page is given it. */
function pressed(code, key, flags) {
	return {
		said: {
			code,
			key: hex(key),
			flags: Object.entries(FLAGS)
				.map(([flag, letter]) => (flags[flag] ? letter : ''))
				.join(''),
		},
		dom: {
			code,
			key,
			repeat: flags.repeat,
			isComposing: flags.composing,
			ctrlKey: flags.ctrl,
			metaKey: flags.meta,
			shiftKey: flags.shift,
			altKey: flags.alt,
			getModifierState: (state) => state === 'AltGraph' && flags.altGraph,
			preventDefault() {},
		},
	};
}

/** The keyboard and the clipboard over a run of events: what the page said to the daemon
 * and wrote to the viewer's clipboard at each. */
async function keyboard(rng, isMac) {
	window.forget();
	const kbd = target({ value: '', dataset: {}, focus() {} });
	const surface = target({ focus() {} });
	let says = [];
	const app = {
		kbd,
		surface,
		isMac,
		inIframe: false,
		send: (command) => says.push(hex(command)),
		sendBin: (type, bytes) =>
			says.push({ binary: Buffer.from([type, ...bytes]).toString('hex') }),
	};
	const clipboard = createClipboard(app);
	setupKeyboard(app, clipboard, () => clipboard.flush());
	// What the viewer holds: the keys down, by code, and the modifiers the flags say are
	// held though no key of theirs went down here (focus came with them held).
	const down = new Map();
	const phantom = new Set();
	const steps = [];
	for (let i = rng.below(40) + 1; i > 0; i--) {
		if (rng.once(6)) {
			const m = rng.pick(['ctrl', 'meta', 'shift', 'alt']);
			if (!phantom.delete(m)) phantom.add(m);
		}
		const key = () => {
			// A key: one of those down, pressed again or let go; a modifier's; or any other.
			const [code, name, mod] =
				down.size > 0 && rng.once(3)
					? rng.pick([...down.values()])
					: rng.once(3)
						? rng.pick(MODIFIER_KEYS)
						: rng.pick(OTHER_KEYS);
			const held = new Set([...down.values()].map((k) => k[2]));
			// The flags: as the keys held say, or anything (a keyup was lost).
			const flag = (m) =>
				rng.once(8) ? rng.once(2) : held.has(m) || phantom.has(m);
			const altGraph = name === 'AltGraph' || rng.once(12);
			return {
				key: [code, name, mod],
				event: pressed(code, name, {
					repeat: down.has(code) && rng.once(2),
					composing: rng.once(15),
					ctrl: altGraph || flag('ctrl'),
					meta: flag('meta'),
					shift: flag('shift'),
					alt: altGraph || flag('alt'),
					altGraph,
				}),
			};
		};
		const keydown = () => {
			const pressing = key();
			down.set(pressing.event.said.code, pressing.key);
			kbd.dispatch('keydown', pressing.event.dom);
			return { keydown: pressing.event.said };
		};
		const does = rng.pick([
			keydown,
			keydown,
			() => {
				const { event } = key();
				down.delete(event.said.code);
				kbd.dispatch('keyup', event.dom);
				return { keyup: event.said };
			},
			() => {
				// The shortcut key and V: the paste shortcut, which the page holds back.
				const event = pressed('KeyV', rng.pick(['v', 'V']), {
					repeat: rng.once(8),
					composing: false,
					ctrl: !isMac || rng.once(4),
					meta: isMac || rng.once(4),
					shift: rng.once(4),
					alt: rng.once(8),
					altGraph: false,
				});
				down.set('KeyV', ['KeyV', 'v', undefined]);
				kbd.dispatch('keydown', event.dom);
				return { keydown: event.said };
			},
			() => {
				const pasted = rng.pick([
					() => null,
					() => text(rng, 0),
					() => text(rng, 8) + 'p',
					() => rng.pick(['same', 'again']),
				])();
				kbd.dispatch('paste', {
					preventDefault() {},
					clipboardData:
						pasted === null ? null : { getData: () => pasted, items: [] },
				});
				return { paste: pasted === null ? 'nothing' : { text: hex(pasted) } };
			},
			() => {
				const remote = rng.pick([
					() => text(rng, 8),
					() => rng.pick(['same', 'again']),
				])();
				clipboard.onRemoteText(remote);
				return { remote: hex(remote) };
			},
			() => {
				const composed = rng.pick([
					'',
					'é',
					'a\nb',
					'日本語',
					'😀~',
					' \u007f ',
				]);
				kbd.dispatch('compositionend', { data: composed });
				return { composed: hex(composed) };
			},
			() => {
				const edit = Object.assign(new InputEvent(), {
					inputType: rng.pick(EDITS),
					data: rng.pick([null, 'x', 'ñ\n', '']),
					isComposing: rng.once(10),
				});
				kbd.dispatch('input', edit);
				return {
					edit: {
						type: edit.inputType,
						data: edit.data === null ? null : hex(edit.data),
						composing: edit.isComposing,
					},
				};
			},
			() => {
				// Seldom: it lets go of everything.
				if (!rng.once(3)) return keydown();
				down.clear();
				phantom.clear();
				window.dispatch('blur', {});
				return 'blur';
			},
		])();
		// The page's promises settle, as between a browser's events: a clipboard write done
		// is no longer pending.
		// oxlint-disable-next-line no-await-in-loop
		await settled();
		steps.push({
			does,
			says: [...says, ...wrote.map((w) => ({ wrote: hex(w) }))],
		});
		says = [];
		wrote = [];
	}
	return { kind: 'keyboard', shortcut: isMac ? 'command' : 'control', steps };
}

/** The pointer and the wheel over a run of events, on a desktop drawn somewhere in the
 * window. */
function pointer(rng) {
	window.forget();
	const desk = {
		s: 'shown',
		w: rng.pick([1, 2, 640, 1920, 3024, 32768, 1 + rng.below(4000)]),
		h: rng.pick([1, 3, 480, 1080, 1898, 32768, 1 + rng.below(3000)]),
	};
	const fraction = () => (rng.once(2) ? 0 : rng.below(16) / 16);
	const rect = {
		left: rng.below(200) - 50 + fraction(),
		top: rng.below(200) - 50 + fraction(),
		width: rng.pick([1, 800, 1512, desk.w, 1 + rng.below(2000)]) + fraction(),
		height: rng.pick([1, 600, 949, desk.h, 1 + rng.below(1500)]) + fraction(),
	};
	let says = [];
	const surface = target({
		getBoundingClientRect: () => rect,
		setPointerCapture() {},
	});
	const app = {
		surface,
		kbd: { focus() {} },
		desk,
		send: (command) => says.push(hex(command)),
	};
	setupPointer(app, {}, {}, () => {});
	const steps = [];
	// The pointer stays near a place for a while, so that it is often told nowhere new.
	let near = [rect.left, rect.top];
	for (let i = rng.below(40) + 1; i > 0; i--) {
		if (rng.once(4))
			near = [
				rect.left + (rng.unit() * 1.2 - 0.1) * rect.width,
				rect.top + (rng.unit() * 1.2 - 0.1) * rect.height,
			];
		const at = rng.pick([
			() => near,
			() => [near[0] + rng.below(5) / 4, near[1] + rng.below(5) / 4],
			() => [Math.round(near[0]), Math.round(near[1])],
		])();
		const mouse = {
			pointerType: 'mouse',
			pointerId: 1,
			clientX: at[0],
			clientY: at[1],
			button: rng.pick([0, 0, 0, 1, 2, 3, 4, 5, -1]),
			preventDefault() {},
		};
		const where = { x: bits(at[0]), y: bits(at[1]) };
		const does = rng.pick([
			() => {
				surface.dispatch('pointermove', mouse);
				return { move: where };
			},
			() => {
				surface.dispatch('pointermove', mouse);
				return { move: where };
			},
			() => {
				surface.dispatch('pointerdown', mouse);
				return { down: { ...where, button: mouse.button } };
			},
			() => {
				surface.dispatch('pointerup', mouse);
				return { up: { ...where, button: mouse.button } };
			},
			() => {
				surface.dispatch('pointercancel', mouse);
				return 'cancel';
			},
			() => {
				const [dx, dy] = [0, 0].map(() =>
					rng.pick([
						() => 0,
						() => (rng.below(9) - 4) / 8,
						() => rng.below(241) - 120,
						() => (rng.unit() - 0.5) * 2 ** rng.below(12),
					])()
				);
				const mode = rng.pick([0, 0, 0, 1, 2]);
				surface.dispatch('wheel', {
					...mouse,
					deltaX: dx,
					deltaY: dy,
					deltaMode: mode,
				});
				return { wheel: { ...where, dx: bits(dx), dy: bits(dy), mode } };
			},
			() => {
				frame();
				return 'frame';
			},
			() => {
				frame();
				return 'frame';
			},
		])();
		steps.push({ does, says });
		says = [];
	}
	frames = [];
	return {
		kind: 'pointer',
		desk: { w: desk.w, h: desk.h },
		surface: {
			left: bits(rect.left),
			top: bits(rect.top),
			width: bits(rect.width),
			height: bits(rect.height),
		},
		steps,
	};
}

/** The desktop's size a window asks for, over a run: windows that change before the
 * session's hello and after it, frames, and the session's end, after which the next
 * begins. A session has one hello. */
function resize(rng) {
	window.forget();
	[window.innerWidth, window.innerHeight] = [0, 0];
	let says = [];
	const resizing = createResize({ send: (command) => says.push(hex(command)) });
	const steps = [];
	const side = () =>
		rng.pick([
			() => 0,
			() => 1 + rng.below(4000),
			() => rng.below(1600) + rng.below(4) / 4,
			() => 800,
		])();
	let greeted = false;
	for (let i = rng.below(30) + 1; i > 0; i--) {
		const does = rng.pick([
			() => {
				[window.innerWidth, window.innerHeight] = [side(), side()];
				window.dispatch('resize', {});
				return {
					window: { w: bits(window.innerWidth), h: bits(window.innerHeight) },
				};
			},
			() => {
				[window.innerWidth, window.innerHeight] = [side(), side()];
				window.dispatch('resize', {});
				return {
					window: { w: bits(window.innerWidth), h: bits(window.innerHeight) },
				};
			},
			() => {
				frame();
				return 'frame';
			},
			() => {
				frame();
				return 'frame';
			},
			() => {
				if (greeted) {
					frame();
					return 'frame';
				}
				greeted = true;
				const scale = rng.pick([
					() => 1,
					() => 2,
					() => 0.5 + rng.below(8) / 4,
					() => rng.unit() * 4,
				])();
				resizing.setup({ scale });
				return { hello: bits(scale) };
			},
			() => {
				if (!rng.once(4)) {
					frame();
					return 'frame';
				}
				greeted = false;
				resizing.closed();
				return 'closed';
			},
		])();
		steps.push({ does, says });
		says = [];
	}
	// A frame asked for and not yet come is this run's alone.
	frames = [];
	return { kind: 'resize', steps };
}

const rng = random(0x51ed270b);
const cases = commands(rng);
for (let run = 0; run < 110; run++)
	// A run after the one before: the browser's fake is one, and each run leaves it clean.
	// oxlint-disable-next-line no-await-in-loop
	cases.push(await keyboard(rng, run % 2 === 0));
for (let run = 0; run < 80; run++) cases.push(pointer(rng));
for (let run = 0; run < 80; run++) cases.push(resize(rng));

const written = cases.map((c) => `${JSON.stringify(c)}\n`).join('');
const file = new URL('page.jsonl', import.meta.url);
if (process.argv.includes('--check')) {
	if (readFileSync(file, 'utf8') !== written) {
		console.error(
			'apple/Fixtures/page.jsonl is not what the page says now: `node apple/Fixtures/page.mjs` writes it again'
		);
		process.exit(1);
	}
	console.log(`ok: apple/Fixtures/page.jsonl is the page's (${cases.length})`);
} else {
	writeFileSync(file, written);
}
