// Canonical unsigned base-128 varint length-prefixed framing for byte streams.
// Rejects overlong/non-canonical varints, truncated inputs, and lengths > MAX_MESSAGE.

import { MAX_MESSAGE, ProtocolError } from './errors.ts';

const MAX_U64 = 0xffff_ffff_ffff_ffffn;
const MAX_MESSAGE_BIG = BigInt(MAX_MESSAGE);

/** Encodes a non-negative integer (0..=2^64-1) as a canonical base-128 varint. */
export function encodeVarint(value: number | bigint): Uint8Array {
	let n: bigint;
	if (typeof value === 'bigint') {
		n = value;
	} else {
		if (!Number.isSafeInteger(value) || value < 0) {
			throw new ProtocolError('OUT_OF_RANGE', 'varint value');
		}
		n = BigInt(value);
	}
	if (n < 0n || n > MAX_U64) {
		throw new ProtocolError('OUT_OF_RANGE', 'varint value');
	}
	const out: number[] = [];
	while (n >= 0x80n) {
		out.push(Number((n & 0x7fn) | 0x80n));
		n >>= 7n;
	}
	out.push(Number(n));
	return Uint8Array.from(out);
}

/** Prefixes payload with its canonical varint byte length, enforcing MAX_MESSAGE. */
export function frameBytes(payload: Uint8Array): Uint8Array {
	if (payload.byteLength > MAX_MESSAGE) {
		throw new ProtocolError(
			'OVER_MAX_MESSAGE',
			`message length ${payload.byteLength} exceeds max ${MAX_MESSAGE}`
		);
	}
	const prefix = encodeVarint(payload.byteLength);
	const out = new Uint8Array(prefix.byteLength + payload.byteLength);
	out.set(prefix, 0);
	out.set(payload, prefix.byteLength);
	return out;
}

type VarintStep =
	| { readonly kind: 'needMore' }
	| {
			readonly kind: 'ready';
			readonly value: bigint;
			readonly consumed: number;
	  };

function parseCanonicalVarint(buf: Uint8Array): VarintStep {
	let value = 0n;
	for (let i = 0; i < buf.byteLength; i++) {
		const byte = buf[i];
		if (i === 9) {
			// 10th byte of a u64 varint can only carry bit 63 (0x01); 0x00 is non-canonical,
			// >= 0x02 overflows u64 or sets the continuation bit (>10 bytes).
			if (byte !== 0x01) {
				throw new ProtocolError('OVERLONG_VARINT', 'varint exceeds u64');
			}
			value |= 1n << 63n;
			return { kind: 'ready', value, consumed: 10 };
		}
		if (byte < 0x80) {
			if (i > 0 && byte === 0) {
				throw new ProtocolError('OVERLONG_VARINT', 'non-canonical varint');
			}
			value |= BigInt(byte) << BigInt(i * 7);
			return { kind: 'ready', value, consumed: i + 1 };
		}
		value |= BigInt(byte & 0x7f) << BigInt(i * 7);
	}
	return { kind: 'needMore' };
}

export interface DecodedFrame {
	readonly payload: Uint8Array;
	readonly rest: Uint8Array;
}

/** Decodes one canonical varint-framed payload from the front of input. */
export function decodeFramed(input: Uint8Array): DecodedFrame {
	if (input.byteLength === 0) {
		throw new ProtocolError('TRUNCATED', 'empty framed input');
	}
	const step = parseCanonicalVarint(input);
	if (step.kind === 'needMore') {
		throw new ProtocolError('TRUNCATED', 'truncated length varint');
	}
	if (step.value > MAX_MESSAGE_BIG) {
		throw new ProtocolError(
			'OVER_MAX_MESSAGE',
			`framed length ${step.value} exceeds max ${MAX_MESSAGE}`
		);
	}
	const len = Number(step.value);
	const bodyEnd = step.consumed + len;
	if (input.byteLength < bodyEnd) {
		throw new ProtocolError('TRUNCATED', 'truncated frame body');
	}
	return {
		payload: input.subarray(step.consumed, bodyEnd),
		rest: input.subarray(bodyEnd),
	};
}

/** Decodes a single complete varint-framed payload covering all of input. */
export function unframeExact(input: Uint8Array): Uint8Array {
	const { payload, rest } = decodeFramed(input);
	if (rest.byteLength > 0) {
		throw new ProtocolError('WIRE_DECODE', 'trailing bytes after frame');
	}
	return payload;
}

/**
 * Streaming incremental varint-length-prefixed framer for byte streams.
 * Rejects overlong varints and lengths exceeding MAX_MESSAGE as soon as header bytes arrive.
 */
export class Framer {
	private buf: Uint8Array = new Uint8Array(0);
	private used = 0;

	/** Appends newly arrived bytes from the stream. */
	push(bytes: Uint8Array): void {
		if (bytes.byteLength === 0) {
			return;
		}
		this.compact();
		const next = new Uint8Array(this.buf.byteLength + bytes.byteLength);
		next.set(this.buf, 0);
		next.set(bytes, this.buf.byteLength);
		this.buf = next;
	}

	/**
	 * Returns the next whole frame payload if buffered, undefined if more bytes are needed,
	 * or throws ProtocolError if the stream violates framing rules.
	 */
	nextFrame(): Uint8Array | undefined {
		this.compact();
		if (this.buf.byteLength === 0) {
			return undefined;
		}
		const step = parseCanonicalVarint(this.buf);
		if (step.kind === 'needMore') {
			return undefined;
		}
		if (step.value > MAX_MESSAGE_BIG) {
			throw new ProtocolError(
				'OVER_MAX_MESSAGE',
				`framed length ${step.value} exceeds max ${MAX_MESSAGE}`
			);
		}
		const end = step.consumed + Number(step.value);
		if (this.buf.byteLength < end) {
			return undefined;
		}
		this.used = end;
		return this.buf.slice(step.consumed, end);
	}

	/** Call on stream EOF: succeeds iff no partial frame bytes remain buffered. */
	finish(): void {
		this.compact();
		if (this.buf.byteLength > 0) {
			throw new ProtocolError('TRUNCATED', 'partial frame at EOF');
		}
	}

	/** Whether no unread bytes remain buffered. */
	isEmpty(): boolean {
		return this.used >= this.buf.byteLength;
	}

	private compact(): void {
		if (this.used > 0) {
			this.buf =
				this.used >= this.buf.byteLength
					? new Uint8Array(0)
					: this.buf.slice(this.used);
			this.used = 0;
		}
	}
}
