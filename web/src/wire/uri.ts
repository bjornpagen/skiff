// Concise URL boundary validator for proto/skiff.proto `Url`:
// 1..=8192 UTF-8 bytes, printable ASCII (0x21..0x7E), valid %XX escapes,
// lowercase http:// or https:// scheme, non-empty host, and valid WHATWG URL syntax.

import { ProtocolError } from './errors.ts';

const URL_MAX_BYTES = 8192;
const UTF8 = new TextEncoder();

function isHex(c: number): boolean {
	return (
		(c >= 0x30 && c <= 0x39) ||
		(c >= 0x41 && c <= 0x46) ||
		(c >= 0x61 && c <= 0x66)
	);
}

/** Validates a `skiff.Url` raw string against all boundary refusal rules. */
export function validateUrl(raw: string): string {
	const byteLen = UTF8.encode(raw).byteLength;
	if (byteLen === 0 || byteLen > URL_MAX_BYTES) {
		throw new ProtocolError('INVALID_LENGTH', 'url.raw');
	}
	for (let i = 0; i < raw.length; i++) {
		const c = raw.charCodeAt(i);
		if (c < 0x21 || c > 0x7e) {
			throw new ProtocolError('URL_INVALID', 'url.raw');
		}
		if (c === 0x25) {
			if (
				i + 2 >= raw.length ||
				!isHex(raw.charCodeAt(i + 1)) ||
				!isHex(raw.charCodeAt(i + 2))
			) {
				throw new ProtocolError('URL_INVALID', 'url.raw');
			}
			i += 2;
		}
	}
	const afterScheme = raw.startsWith('https://')
		? raw.slice(8)
		: raw.startsWith('http://')
			? raw.slice(7)
			: undefined;
	if (afterScheme !== undefined) {
		const authEnd = afterScheme.search(/[/?#]/);
		const authority =
			authEnd === -1 ? afterScheme : afterScheme.slice(0, authEnd);
		const atIdx = authority.lastIndexOf('@');
		const hostPort = atIdx === -1 ? authority : authority.slice(atIdx + 1);
		if (hostPort.length === 0 || hostPort.startsWith(':')) {
			throw new ProtocolError('URL_WITHOUT_HOST', 'url.raw');
		}
	}
	let parsed: URL;
	try {
		parsed = new URL(raw);
	} catch {
		throw new ProtocolError('URL_INVALID', 'url.raw');
	}
	if (afterScheme === undefined) {
		throw new ProtocolError('URL_SCHEME', 'url.raw');
	}
	if (parsed.hostname.length === 0) {
		throw new ProtocolError('URL_WITHOUT_HOST', 'url.raw');
	}
	return raw;
}
