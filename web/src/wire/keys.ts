// Physical USB HID Keyboard/Keypad usages (usage page 0x07).
// Exactly the 144 usages in 0x04..0xE7 matching proto/skiff.proto KeyUsage and
// Chromium ui/events/keycodes/dom/dom_code_data.inc.

const KEY_ENTRIES = [
	['KeyA', 0x04],
	['KeyB', 0x05],
	['KeyC', 0x06],
	['KeyD', 0x07],
	['KeyE', 0x08],
	['KeyF', 0x09],
	['KeyG', 0x0a],
	['KeyH', 0x0b],
	['KeyI', 0x0c],
	['KeyJ', 0x0d],
	['KeyK', 0x0e],
	['KeyL', 0x0f],
	['KeyM', 0x10],
	['KeyN', 0x11],
	['KeyO', 0x12],
	['KeyP', 0x13],
	['KeyQ', 0x14],
	['KeyR', 0x15],
	['KeyS', 0x16],
	['KeyT', 0x17],
	['KeyU', 0x18],
	['KeyV', 0x19],
	['KeyW', 0x1a],
	['KeyX', 0x1b],
	['KeyY', 0x1c],
	['KeyZ', 0x1d],
	['Digit1', 0x1e],
	['Digit2', 0x1f],
	['Digit3', 0x20],
	['Digit4', 0x21],
	['Digit5', 0x22],
	['Digit6', 0x23],
	['Digit7', 0x24],
	['Digit8', 0x25],
	['Digit9', 0x26],
	['Digit0', 0x27],
	['Enter', 0x28],
	['Escape', 0x29],
	['Backspace', 0x2a],
	['Tab', 0x2b],
	['Space', 0x2c],
	['Minus', 0x2d],
	['Equal', 0x2e],
	['BracketLeft', 0x2f],
	['BracketRight', 0x30],
	['Backslash', 0x31],
	['Semicolon', 0x33],
	['Quote', 0x34],
	['Backquote', 0x35],
	['Comma', 0x36],
	['Period', 0x37],
	['Slash', 0x38],
	['CapsLock', 0x39],
	['F1', 0x3a],
	['F2', 0x3b],
	['F3', 0x3c],
	['F4', 0x3d],
	['F5', 0x3e],
	['F6', 0x3f],
	['F7', 0x40],
	['F8', 0x41],
	['F9', 0x42],
	['F10', 0x43],
	['F11', 0x44],
	['F12', 0x45],
	['PrintScreen', 0x46],
	['ScrollLock', 0x47],
	['Pause', 0x48],
	['Insert', 0x49],
	['Home', 0x4a],
	['PageUp', 0x4b],
	['Delete', 0x4c],
	['End', 0x4d],
	['PageDown', 0x4e],
	['ArrowRight', 0x4f],
	['ArrowLeft', 0x50],
	['ArrowDown', 0x51],
	['ArrowUp', 0x52],
	['NumLock', 0x53],
	['NumpadDivide', 0x54],
	['NumpadMultiply', 0x55],
	['NumpadSubtract', 0x56],
	['NumpadAdd', 0x57],
	['NumpadEnter', 0x58],
	['Numpad1', 0x59],
	['Numpad2', 0x5a],
	['Numpad3', 0x5b],
	['Numpad4', 0x5c],
	['Numpad5', 0x5d],
	['Numpad6', 0x5e],
	['Numpad7', 0x5f],
	['Numpad8', 0x60],
	['Numpad9', 0x61],
	['Numpad0', 0x62],
	['NumpadDecimal', 0x63],
	['IntlBackslash', 0x64],
	['ContextMenu', 0x65],
	['Power', 0x66],
	['NumpadEqual', 0x67],
	['F13', 0x68],
	['F14', 0x69],
	['F15', 0x6a],
	['F16', 0x6b],
	['F17', 0x6c],
	['F18', 0x6d],
	['F19', 0x6e],
	['F20', 0x6f],
	['F21', 0x70],
	['F22', 0x71],
	['F23', 0x72],
	['F24', 0x73],
	['Open', 0x74],
	['Help', 0x75],
	['Select', 0x77],
	['Again', 0x79],
	['Undo', 0x7a],
	['Cut', 0x7b],
	['Copy', 0x7c],
	['Paste', 0x7d],
	['Find', 0x7e],
	['AudioVolumeMute', 0x7f],
	['AudioVolumeUp', 0x80],
	['AudioVolumeDown', 0x81],
	['NumpadComma', 0x85],
	['IntlRo', 0x87],
	['KanaMode', 0x88],
	['IntlYen', 0x89],
	['Convert', 0x8a],
	['NonConvert', 0x8b],
	['Lang1', 0x90],
	['Lang2', 0x91],
	['Lang3', 0x92],
	['Lang4', 0x93],
	['Lang5', 0x94],
	['NumpadParenLeft', 0xb6],
	['NumpadParenRight', 0xb7],
	['ControlLeft', 0xe0],
	['ShiftLeft', 0xe1],
	['AltLeft', 0xe2],
	['MetaLeft', 0xe3],
	['ControlRight', 0xe4],
	['ShiftRight', 0xe5],
	['AltRight', 0xe6],
	['MetaRight', 0xe7],
] as const;

/** A physical key on USB HID usage page 0x07, named by its W3C KeyboardEvent.code. */
export type KeyUsage = (typeof KEY_ENTRIES)[number][0];

/** All 144 physical keys in ascending USB HID usage order. */
export const KEY_USAGES: readonly KeyUsage[] = KEY_ENTRIES.map(
	([code]) => code
);

const DOM_TO_KEY = new Map<string, KeyUsage>();
const HID_TO_KEY = new Map<number, KeyUsage>();
const KEY_TO_HID = new Map<KeyUsage, number>();

for (const [code, hid] of KEY_ENTRIES) {
	DOM_TO_KEY.set(code, code);
	HID_TO_KEY.set(hid, code);
	KEY_TO_HID.set(code, hid);
}

/** Returns the USB HID usage page 0x07 number (0x04..0xE7) for a KeyUsage. */
export function hidOfKey(usage: KeyUsage): number {
	const hid = KEY_TO_HID.get(usage);
	if (hid === undefined) {
		throw new Error(`unknown key usage: ${usage}`);
	}
	return hid;
}

/** Looks up a KeyUsage by its USB HID usage page 0x07 number. */
export function keyFromHid(hid: number): KeyUsage | undefined {
	return HID_TO_KEY.get(hid);
}

/** Returns the canonical W3C KeyboardEvent.code string for a KeyUsage. */
export function domCodeOfKey(usage: KeyUsage): string {
	return usage;
}

/** Looks up a KeyUsage by its W3C KeyboardEvent.code string. */
export function keyFromDomCode(code: string): KeyUsage | undefined {
	return DOM_TO_KEY.get(code);
}
