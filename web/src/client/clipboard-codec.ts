// Pure canonical bare lowercase MIME Selection builder & equality check.
// Enforces proto/skiff.proto Selection invariants: unique canonical bare type/subtype,
// text/* <-> UTF-8 string, non-text/* <-> bytes, max 32 items, max 16 MiB total payload.

import { MAX_SELECTION_BYTES } from '../wire/errors.ts';
import type { Representation, Selection } from '../wire/types.ts';

const MIME_RE = /^[a-z0-9][a-z0-9!#$&^_.+-]*\/[a-z0-9][a-z0-9!#$&^_.+-]*$/;
const MAX_MIME_LEN = 255;
const MAX_SELECTION_ITEMS = 32;

/** Normalizes a MIME string to bare lowercase `type/subtype` (stripping parameters), or undefined if invalid. */
export function canonicalizeMime(raw: string): string | undefined {
	const semi = raw.indexOf(';');
	const bare = (semi === -1 ? raw : raw.slice(0, semi)).trim().toLowerCase();
	if (bare.length === 0 || bare.length > MAX_MIME_LEN) return undefined;
	if (!MIME_RE.test(bare)) return undefined;
	return bare;
}

/** Computes UTF-8 byte length without allocating an encoded buffer. */
export function utf8ByteLen(s: string): number {
	let bytes = 0;
	for (let i = 0; i < s.length; i++) {
		const c = s.charCodeAt(i);
		if (c < 0x80) {
			bytes += 1;
		} else if (c < 0x800) {
			bytes += 2;
		} else if (c >= 0xd800 && c <= 0xdbff && i + 1 < s.length) {
			const next = s.charCodeAt(i + 1);
			if (next >= 0xdc00 && next <= 0xdfff) {
				bytes += 4;
				i++;
			} else {
				bytes += 3;
			}
		} else {
			bytes += 3;
		}
	}
	return bytes;
}

export function representationByteLen(rep: Representation): number {
	return rep.kind === 'text' ? utf8ByteLen(rep.text) : rep.data.byteLength;
}

/**
 * Builds a schema-valid Selection from candidate representations.
 * Canonicalizes MIME types, deduplicates (first wins), filters empty or mismatched items,
 * and stops adding items that would exceed the 16 MiB total payload or 32-item limit.
 */
export function buildSelection(
	candidates: readonly Representation[]
): Selection | undefined {
	const accepted: Representation[] = [];
	const seen = new Set<string>();
	let totalBytes = 0;

	for (const candidate of candidates) {
		if (accepted.length >= MAX_SELECTION_ITEMS) break;
		const mime = canonicalizeMime(candidate.mime);
		if (mime === undefined || seen.has(mime)) continue;
		const isText = mime.startsWith('text/');
		if (isText !== (candidate.kind === 'text')) continue;
		const size = representationByteLen(candidate);
		if (size === 0 || totalBytes + size > MAX_SELECTION_BYTES) continue;

		seen.add(mime);
		totalBytes += size;
		accepted.push(
			candidate.kind === 'text'
				? { kind: 'text', mime, text: candidate.text }
				: { kind: 'bytes', mime, data: candidate.data }
		);
	}

	return accepted.length > 0 ? { representations: accepted } : undefined;
}

function bytesEqual(a: Uint8Array, b: Uint8Array): boolean {
	if (a.byteLength !== b.byteLength) return false;
	for (let i = 0; i < a.byteLength; i++) {
		if (a[i] !== b[i]) return false;
	}
	return true;
}

export function selectionsEqual(
	a: Selection | undefined,
	b: Selection | undefined
): boolean {
	if (a === undefined || b === undefined) return a === b;
	if (a.representations.length !== b.representations.length) return false;
	for (let i = 0; i < a.representations.length; i++) {
		const ra = a.representations[i];
		const rb = b.representations[i];
		if (ra.kind !== rb.kind || ra.mime !== rb.mime) return false;
		if (ra.kind === 'text' && rb.kind === 'text') {
			if (ra.text !== rb.text) return false;
		} else if (ra.kind === 'bytes' && rb.kind === 'bytes') {
			if (!bytesEqual(ra.data, rb.data)) return false;
		}
	}
	return true;
}
