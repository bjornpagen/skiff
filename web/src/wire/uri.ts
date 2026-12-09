// Strict RFC 3986 (+ RFC 6874 IPv6 zone identifier) URI parser matching
// src/protocol/uri.rs and protovalidate string.uri.

import { ProtocolError } from './errors.ts';

const LINK_MAX_LEN = 8192;
const H16_RE = /^[0-9a-fA-F]{1,4}$/;
const DEC_OCTET_RE = /^(?:0|[1-9][0-9]?|1[0-9]{2}|2[0-4][0-9]|25[0-5])$/;
const UTF8_FATAL = new TextDecoder('utf-8', { fatal: true });

export type ParsedUri =
	| { readonly ok: false }
	| { readonly ok: true; readonly host: string | undefined };

/** Parses an RFC 3986 (+ RFC 6874) URI and returns its host if an authority was present. */
export function parseRfc3986Uri(input: string): ParsedUri {
	for (let i = 0; i < input.length; i++) {
		if (input.charCodeAt(i) > 0x7f) {
			return { ok: false };
		}
	}
	const parser = new UriParser(input);
	if (!parser.uri()) {
		return { ok: false };
	}
	return { ok: true, host: parser.hostSlice };
}

/** Validates a Link URL: <= 8192 chars, valid RFC 3986 URI, http:// or https://, non-empty host. */
export function validateLinkUrl(url: string): string {
	if (codePointCount(url) > LINK_MAX_LEN) {
		throw new ProtocolError('INVALID_LENGTH', 'link.url');
	}
	const parsed = parseRfc3986Uri(url);
	if (!parsed.ok) {
		throw new ProtocolError('LINK_URI', 'link.url');
	}
	if (!url.startsWith('https://') && !url.startsWith('http://')) {
		throw new ProtocolError('LINK_SCHEME', 'link.url');
	}
	if (parsed.host === undefined || parsed.host.length === 0) {
		throw new ProtocolError('LINK_WITHOUT_HOST', 'link.url');
	}
	return url;
}

function codePointCount(s: string): number {
	let count = 0;
	for (let i = 0; i < s.length; i++) {
		const c = s.charCodeAt(i);
		if (c >= 0xd800 && c <= 0xdbff && i + 1 < s.length) {
			const next = s.charCodeAt(i + 1);
			if (next >= 0xdc00 && next <= 0xdfff) {
				i++;
			}
		}
		count++;
	}
	return count;
}

class UriParser {
	private readonly s: string;
	private i = 0;
	private pctEncodedFound = false;
	hostSlice: string | undefined = undefined;

	constructor(s: string) {
		this.s = s;
	}

	private peek(): number {
		return this.i < this.s.length ? this.s.charCodeAt(this.i) : -1;
	}

	private take(code: number): boolean {
		if (this.peek() === code) {
			this.i++;
			return true;
		}
		return false;
	}

	private alpha(): boolean {
		const c = this.peek();
		if ((c >= 0x41 && c <= 0x5a) || (c >= 0x61 && c <= 0x7a)) {
			this.i++;
			return true;
		}
		return false;
	}

	private digit(): boolean {
		const c = this.peek();
		if (c >= 0x30 && c <= 0x39) {
			this.i++;
			return true;
		}
		return false;
	}

	private hexdig(): boolean {
		const c = this.peek();
		if (
			(c >= 0x30 && c <= 0x39) ||
			(c >= 0x41 && c <= 0x46) ||
			(c >= 0x61 && c <= 0x66)
		) {
			this.i++;
			return true;
		}
		return false;
	}

	private unreserved(): boolean {
		const c = this.peek();
		if (
			(c >= 0x41 && c <= 0x5a) ||
			(c >= 0x61 && c <= 0x7a) ||
			(c >= 0x30 && c <= 0x39) ||
			c === 0x2d || // -
			c === 0x2e || // .
			c === 0x5f || // _
			c === 0x7e // ~
		) {
			this.i++;
			return true;
		}
		return false;
	}

	private subDelims(): boolean {
		const c = this.peek();
		if (
			c === 0x21 || // !
			c === 0x24 || // $
			c === 0x26 || // &
			c === 0x27 || // '
			c === 0x28 || // (
			c === 0x29 || // )
			c === 0x2a || // *
			c === 0x2b || // +
			c === 0x2c || // ,
			c === 0x3b || // ;
			c === 0x3d // =
		) {
			this.i++;
			return true;
		}
		return false;
	}

	private pctEncoded(): boolean {
		const start = this.i;
		if (this.take(0x25) && this.hexdig() && this.hexdig()) {
			this.pctEncodedFound = true;
			return true;
		}
		this.i = start;
		return false;
	}

	private pchar(): boolean {
		return (
			this.unreserved() ||
			this.pctEncoded() ||
			this.subDelims() ||
			this.take(0x3a) || // :
			this.take(0x40) // @
		);
	}

	uri(): boolean {
		const start = this.i;
		if (!(this.scheme() && this.take(0x3a) && this.hierPart())) {
			this.i = start;
			return false;
		}
		if (this.take(0x3f) && !this.query()) {
			return false;
		}
		if (this.take(0x23) && !this.fragment()) {
			return false;
		}
		return this.i === this.s.length;
	}

	private scheme(): boolean {
		const start = this.i;
		if (this.alpha()) {
			while (
				this.alpha() ||
				this.digit() ||
				this.take(0x2b) || // +
				this.take(0x2d) || // -
				this.take(0x2e) // .
			) {
				// continue
			}
			if (this.peek() === 0x3a) {
				return true;
			}
		}
		this.i = start;
		return false;
	}

	private hierPart(): boolean {
		const start = this.i;
		if (
			this.take(0x2f) &&
			this.take(0x2f) &&
			this.authority() &&
			this.pathAbempty()
		) {
			return true;
		}
		this.i = start;
		this.hostSlice = undefined;
		return this.pathAbsolute() || this.pathRootless() || this.pathEmpty();
	}

	private isAuthorityEnd(): boolean {
		const c = this.peek();
		return c === -1 || c === 0x2f || c === 0x3f || c === 0x23;
	}

	private authority(): boolean {
		const start = this.i;
		if (this.userinfo() && !this.take(0x40)) {
			this.i = start;
			return false;
		}
		if (!this.host()) {
			this.i = start;
			return false;
		}
		if (this.take(0x3a) && !this.port()) {
			this.i = start;
			this.hostSlice = undefined;
			return false;
		}
		if (!this.isAuthorityEnd()) {
			this.i = start;
			this.hostSlice = undefined;
			return false;
		}
		return true;
	}

	private userinfo(): boolean {
		const start = this.i;
		for (;;) {
			if (
				this.unreserved() ||
				this.pctEncoded() ||
				this.subDelims() ||
				this.take(0x3a)
			) {
				continue;
			}
			if (this.peek() === 0x40) {
				return true;
			}
			this.i = start;
			return false;
		}
	}

	private resetPctEncoded(): void {
		this.pctEncodedFound = false;
	}

	private host(): boolean {
		const start = this.i;
		this.resetPctEncoded();
		const ok = this.peek() === 0x5b ? this.ipLiteral() : this.regName();
		if (!ok) {
			return false;
		}
		const slice = this.s.slice(start, this.i);
		if (this.pctEncodedFound && !validPctUtf8(slice)) {
			this.i = start;
			return false;
		}
		this.hostSlice = slice;
		return true;
	}

	private port(): boolean {
		const start = this.i;
		while (this.digit()) {
			// continue
		}
		if (this.isAuthorityEnd()) {
			return true;
		}
		this.i = start;
		return false;
	}

	private ipLiteral(): boolean {
		const start = this.i;
		if (this.take(0x5b)) {
			const j = this.i;
			if (this.ipv6Address() && this.take(0x5d)) {
				return true;
			}
			this.i = j;
			if (this.ipv6Addrz() && this.take(0x5d)) {
				return true;
			}
			this.i = j;
			if (this.ipvFuture() && this.take(0x5d)) {
				return true;
			}
		}
		this.i = start;
		return false;
	}

	private ipv6Address(): boolean {
		const start = this.i;
		while (this.hexdig() || this.take(0x3a) || this.take(0x2e)) {
			// continue
		}
		if (isValidIpv6(this.s.slice(start, this.i))) {
			return true;
		}
		this.i = start;
		return false;
	}

	private ipv6Addrz(): boolean {
		const start = this.i;
		if (
			this.ipv6Address() &&
			this.take(0x25) &&
			this.take(0x32) &&
			this.take(0x35) &&
			this.zoneId()
		) {
			return true;
		}
		this.i = start;
		return false;
	}

	private zoneId(): boolean {
		const start = this.i;
		while (this.unreserved() || this.pctEncoded()) {
			// continue
		}
		if (this.i > start) {
			return true;
		}
		this.i = start;
		return false;
	}

	private ipvFuture(): boolean {
		const start = this.i;
		if ((this.take(0x76) || this.take(0x56)) && this.hexdig()) {
			while (this.hexdig()) {
				// continue
			}
			if (this.take(0x2e)) {
				let count = 0;
				while (this.unreserved() || this.subDelims() || this.take(0x3a)) {
					count++;
				}
				if (count >= 1) {
					return true;
				}
			}
		}
		this.i = start;
		return false;
	}

	private regName(): boolean {
		const start = this.i;
		for (;;) {
			if (this.unreserved() || this.pctEncoded() || this.subDelims()) {
				continue;
			}
			if (this.peek() === 0x3a || this.isAuthorityEnd()) {
				return true;
			}
			this.i = start;
			return false;
		}
	}

	private isPathEnd(): boolean {
		const c = this.peek();
		return c === -1 || c === 0x3f || c === 0x23;
	}

	private pathAbempty(): boolean {
		const start = this.i;
		while (this.take(0x2f)) {
			this.segment();
		}
		if (this.isPathEnd()) {
			return true;
		}
		this.i = start;
		return false;
	}

	private pathAbsolute(): boolean {
		const start = this.i;
		if (this.take(0x2f)) {
			if (this.segmentNz()) {
				while (this.take(0x2f)) {
					this.segment();
				}
			}
			if (this.isPathEnd()) {
				return true;
			}
		}
		this.i = start;
		return false;
	}

	private pathRootless(): boolean {
		const start = this.i;
		if (this.segmentNz()) {
			while (this.take(0x2f)) {
				this.segment();
			}
			if (this.isPathEnd()) {
				return true;
			}
		}
		this.i = start;
		return false;
	}

	private pathEmpty(): boolean {
		return this.isPathEnd();
	}

	private segment(): void {
		while (this.pchar()) {
			// continue
		}
	}

	private segmentNz(): boolean {
		const start = this.i;
		if (this.pchar()) {
			while (this.pchar()) {
				// continue
			}
			return true;
		}
		this.i = start;
		return false;
	}

	private query(): boolean {
		const start = this.i;
		for (;;) {
			if (this.pchar() || this.take(0x2f) || this.take(0x3f)) {
				continue;
			}
			const c = this.peek();
			if (c === -1 || c === 0x23) {
				return true;
			}
			this.i = start;
			return false;
		}
	}

	private fragment(): boolean {
		const start = this.i;
		for (;;) {
			if (this.pchar() || this.take(0x2f) || this.take(0x3f)) {
				continue;
			}
			if (this.i === this.s.length) {
				return true;
			}
			this.i = start;
			return false;
		}
	}
}

function isValidIpv4(s: string): boolean {
	const parts = s.split('.');
	if (parts.length !== 4) {
		return false;
	}
	for (const part of parts) {
		if (!DEC_OCTET_RE.test(part)) {
			return false;
		}
	}
	return true;
}

function countIpv6Groups(
	part: string,
	allowIpv4Tail: boolean
): number | undefined {
	if (part.length === 0) {
		return 0;
	}
	const tokens = part.split(':');
	let groups = 0;
	for (let i = 0; i < tokens.length; i++) {
		const tok = tokens[i];
		if (allowIpv4Tail && i === tokens.length - 1 && tok.includes('.')) {
			if (!isValidIpv4(tok)) {
				return undefined;
			}
			groups += 2;
		} else if (H16_RE.test(tok)) {
			groups += 1;
		} else {
			return undefined;
		}
	}
	return groups;
}

function isValidIpv6(s: string): boolean {
	if (s.length < 2) {
		return false;
	}
	const halves = s.split('::');
	if (halves.length > 2) {
		return false;
	}
	if (halves.length === 1) {
		return countIpv6Groups(halves[0], true) === 8;
	}
	const left = countIpv6Groups(halves[0], false);
	const right = countIpv6Groups(halves[1], true);
	if (left === undefined || right === undefined) {
		return false;
	}
	return left + right <= 7;
}

function hexVal(c: number): number {
	if (c >= 0x30 && c <= 0x39) return c - 0x30;
	if (c >= 0x41 && c <= 0x46) return c - 0x41 + 10;
	if (c >= 0x61 && c <= 0x66) return c - 0x61 + 10;
	return -1;
}

function validPctUtf8(raw: string): boolean {
	const out: number[] = [];
	let i = 0;
	while (i < raw.length) {
		const c = raw.charCodeAt(i);
		if (c === 0x25) {
			if (i + 2 >= raw.length) {
				return false;
			}
			const hi = hexVal(raw.charCodeAt(i + 1));
			const lo = hexVal(raw.charCodeAt(i + 2));
			if (hi < 0 || lo < 0) {
				return false;
			}
			out.push((hi << 4) | lo);
			i += 3;
		} else {
			out.push(c);
			i++;
		}
	}
	try {
		UTF8_FATAL.decode(Uint8Array.from(out));
		return true;
	} catch {
		return false;
	}
}
