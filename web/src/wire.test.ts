// Conformance suite for web/src/wire/ against canonical Rust-generated fixtures:
//   - apple/Fixtures/keys.binpb (144 KeyRow bijection)
//   - apple/Fixtures/av1.binpb (6 recorded AV1 streams)
//   - apple/Fixtures/wire.binpb (WireCase vectors covering all 28 RefusalRules)
//   - independent @bufbuild/protovalidate oracle over every message case
// Run: node web/src/wire.test.ts

import { readFileSync } from 'node:fs';
import {
	create,
	fromBinary,
	isFieldSet,
	toBinary,
	type DescMessage,
	type Message,
	type MessageShape,
} from '@bufbuild/protobuf';
import {
	isReflectMessage,
	reflect,
	type ReflectMessage,
} from '@bufbuild/protobuf/reflect';
import { createValidator } from '@bufbuild/protovalidate';
import * as fpb from './gen/fixtures_pb.js';
import * as pb from './gen/skiff_pb.js';
import { encodeKeyUsage } from './wire/enums.ts';
import {
	Framer,
	KEY_USAGES,
	MAX_MESSAGE,
	MAX_SELECTION_BYTES,
	ProtocolError,
	REFUSAL_RULES,
	SCHEMA_DIGEST,
	decodeAnswer,
	decodeDown,
	decodeFrame,
	decodeFramed,
	decodeFromPage,
	decodeLaneOpening,
	decodeOpening,
	decodeToPage,
	decodeUp,
	domCodeOfKey,
	encodeAnswer,
	encodeDown,
	encodeFrame,
	encodeFromPage,
	encodeLaneOpening,
	encodeOpening,
	encodeToPage,
	encodeUp,
	encodeVarint,
	frameBytes,
	hidOfKey,
	keyFromDomCode,
	keyFromHid,
	unframeExact,
	type RefusalRule,
	type TabletSample,
	type Up,
} from './wire/index.ts';

function readFixture(name: string): Uint8Array {
	const url = new URL(`../../apple/Fixtures/${name}`, import.meta.url);
	return new Uint8Array(readFileSync(url));
}

function bytesEqual(a: Uint8Array, b: Uint8Array): boolean {
	if (a.byteLength !== b.byteLength) return false;
	for (let i = 0; i < a.byteLength; i++) {
		if (a[i] !== b[i]) return false;
	}
	return true;
}

function assert(cond: boolean, msg: string): void {
	if (!cond) throw new Error(msg);
}

const UTF8_ENCODER = new TextEncoder();

// ---------------------------------------------------------------------------
// Independent recursive $unknown + closed-enum + boundary checker for oracle.

function hasUnknownsRecursive(rm: ReflectMessage): boolean {
	const unknown = rm.getUnknown();
	if (unknown !== undefined && unknown.length > 0) {
		return true;
	}
	for (const field of rm.fields) {
		if (!rm.isSet(field)) continue;
		switch (field.fieldKind) {
			case 'message':
				if (hasUnknownsRecursive(rm.get(field))) return true;
				break;
			case 'enum':
				if (!field.enum.open) {
					const val = rm.get(field);
					if (!Object.hasOwn(field.enum.value, val)) return true;
				}
				break;
			case 'list': {
				const list = rm.get(field);
				if (field.listKind === 'message') {
					for (const item of list) {
						if (isReflectMessage(item) && hasUnknownsRecursive(item)) {
							return true;
						}
					}
				} else if (field.listKind === 'enum' && !field.enum.open) {
					for (const item of list) {
						if (
							typeof item !== 'number' ||
							!Object.hasOwn(field.enum.value, item)
						) {
							return true;
						}
					}
				}
				break;
			}
			case 'scalar':
			case 'map':
				break;
		}
	}
	return false;
}

/** Independent boundary checks documented in proto/skiff.proto comments outside buf.validate. */
function checkDocumentedBoundaryCaps(rm: ReflectMessage): string | undefined {
	if (rm.desc.typeName === 'skiff.Selection') {
		const repsField = rm.desc.fields.find(
			(f) => f.localName === 'representations'
		);
		if (repsField?.fieldKind === 'list') {
			const list = rm.get(repsField);
			let total = 0;
			for (const item of list) {
				if (!isReflectMessage(item)) {
					continue;
				}
				const textField = item.desc.fields.find((f) => f.localName === 'text');
				const dataField = item.desc.fields.find((f) => f.localName === 'data');
				if (textField?.fieldKind === 'scalar' && item.isSet(textField)) {
					const s = item.get(textField);
					if (typeof s === 'string') total += UTF8_ENCODER.encode(s).byteLength;
				} else if (dataField?.fieldKind === 'scalar' && item.isSet(dataField)) {
					const b = item.get(dataField);
					if (b instanceof Uint8Array) total += b.byteLength;
				}
			}
			if (total > MAX_SELECTION_BYTES) {
				return 'SELECTION_TOO_LARGE';
			}
		}
	}
	if (rm.desc.typeName === 'skiff.Link') {
		const urlField = rm.desc.fields.find((f) => f.localName === 'url');
		if (urlField?.fieldKind === 'scalar' && rm.isSet(urlField)) {
			const url = rm.get(urlField);
			if (typeof url === 'string') {
				const afterScheme = url.startsWith('https://')
					? url.slice(8)
					: url.startsWith('http://')
						? url.slice(7)
						: undefined;
				if (afterScheme !== undefined) {
					const authEnd = afterScheme.search(/[/?#]/);
					const authority =
						authEnd === -1 ? afterScheme : afterScheme.slice(0, authEnd);
					const atIdx = authority.lastIndexOf('@');
					const hostPort =
						atIdx === -1 ? authority : authority.slice(atIdx + 1);
					const host = hostPort.startsWith('[')
						? hostPort.slice(0, hostPort.indexOf(']') + 1)
						: hostPort.split(':')[0];
					if (host.length === 0) {
						return 'LINK_WITHOUT_HOST';
					}
				}
			}
		}
	}
	for (const field of rm.fields) {
		if (!rm.isSet(field)) continue;
		if (field.fieldKind === 'message') {
			const err = checkDocumentedBoundaryCaps(rm.get(field));
			if (err !== undefined) return err;
		} else if (field.fieldKind === 'list' && field.listKind === 'message') {
			for (const item of rm.get(field)) {
				if (!isReflectMessage(item)) continue;
				const err = checkDocumentedBoundaryCaps(item);
				if (err !== undefined) return err;
			}
		}
	}
	return undefined;
}

function fixtureRuleToRule(rule: fpb.RefusalRule): RefusalRule {
	switch (rule) {
		case fpb.RefusalRule.TRUNCATED:
			return 'TRUNCATED';
		case fpb.RefusalRule.OVERLONG_VARINT:
			return 'OVERLONG_VARINT';
		case fpb.RefusalRule.OVER_MAX_MESSAGE:
			return 'OVER_MAX_MESSAGE';
		case fpb.RefusalRule.WIRE_DECODE:
			return 'WIRE_DECODE';
		case fpb.RefusalRule.UNKNOWN_FIELD:
			return 'UNKNOWN_FIELD';
		case fpb.RefusalRule.MISSING_ONEOF:
			return 'MISSING_ONEOF';
		case fpb.RefusalRule.MISSING_REQUIRED:
			return 'MISSING_REQUIRED';
		case fpb.RefusalRule.OUT_OF_RANGE:
			return 'OUT_OF_RANGE';
		case fpb.RefusalRule.INVALID_LENGTH:
			return 'INVALID_LENGTH';
		case fpb.RefusalRule.INVALID_PATTERN:
			return 'INVALID_PATTERN';
		case fpb.RefusalRule.DUPLICATE_ITEM:
			return 'DUPLICATE_ITEM';
		case fpb.RefusalRule.CURSOR_PIXELS:
			return 'CURSOR_PIXELS';
		case fpb.RefusalRule.CURSOR_HOT:
			return 'CURSOR_HOT';
		case fpb.RefusalRule.SELECTION_UNIQUE:
			return 'SELECTION_UNIQUE';
		case fpb.RefusalRule.SELECTION_TOO_LARGE:
			return 'SELECTION_TOO_LARGE';
		case fpb.RefusalRule.REPRESENTATION_TEXT:
			return 'REPRESENTATION_TEXT';
		case fpb.RefusalRule.LINK_SCHEME:
			return 'LINK_SCHEME';
		case fpb.RefusalRule.LINK_URI:
			return 'LINK_URI';
		case fpb.RefusalRule.LINK_WITHOUT_HOST:
			return 'LINK_WITHOUT_HOST';
		case fpb.RefusalRule.POINTER_EMPTY:
			return 'POINTER_EMPTY';
		case fpb.RefusalRule.POINTER_BUTTONS_UNIQUE:
			return 'POINTER_BUTTONS_UNIQUE';
		case fpb.RefusalRule.CONTINUOUS_SCROLL_EMPTY:
			return 'CONTINUOUS_SCROLL_EMPTY';
		case fpb.RefusalRule.DISCRETE_SCROLL_EMPTY:
			return 'DISCRETE_SCROLL_EMPTY';
		case fpb.RefusalRule.TEXT_COMMIT_NUL:
			return 'TEXT_COMMIT_NUL';
		case fpb.RefusalRule.TEXT_DELETE_EMPTY:
			return 'TEXT_DELETE_EMPTY';
		case fpb.RefusalRule.AUDIO_SAMPLES:
			return 'AUDIO_SAMPLES';
		case fpb.RefusalRule.TABLET_MOTION_EMPTY:
			return 'TABLET_MOTION_EMPTY';
		case fpb.RefusalRule.TABLET_BUTTONS_UNIQUE:
			return 'TABLET_BUTTONS_UNIQUE';
	}
}

function schemaForKind(kind: fpb.MessageKind): DescMessage {
	switch (kind) {
		case fpb.MessageKind.OPENING:
			return pb.OpeningSchema;
		case fpb.MessageKind.ANSWER:
			return pb.AnswerSchema;
		case fpb.MessageKind.DOWN:
			return pb.DownSchema;
		case fpb.MessageKind.UP:
			return pb.UpSchema;
		case fpb.MessageKind.LANE_OPENING:
			return pb.LaneOpeningSchema;
		case fpb.MessageKind.FRAME:
			return pb.FrameSchema;
		case fpb.MessageKind.FROM_PAGE:
			return pb.FromPageSchema;
		case fpb.MessageKind.TO_PAGE:
			return pb.ToPageSchema;
	}
}

function decodeAndReencode(
	kind: fpb.MessageKind,
	payload: Uint8Array
): Uint8Array {
	switch (kind) {
		case fpb.MessageKind.OPENING:
			return encodeOpening(decodeOpening(payload));
		case fpb.MessageKind.ANSWER:
			return encodeAnswer(decodeAnswer(payload));
		case fpb.MessageKind.DOWN:
			return encodeDown(decodeDown(payload));
		case fpb.MessageKind.UP:
			return encodeUp(decodeUp(payload));
		case fpb.MessageKind.LANE_OPENING:
			return encodeLaneOpening(decodeLaneOpening(payload));
		case fpb.MessageKind.FRAME:
			return encodeFrame(decodeFrame(payload));
		case fpb.MessageKind.FROM_PAGE:
			return encodeFromPage(decodeFromPage(payload));
		case fpb.MessageKind.TO_PAGE:
			return encodeToPage(decodeToPage(payload));
	}
}

const validator = createValidator();

function validateFixture<Desc extends DescMessage>(
	schema: Desc,
	msg: MessageShape<Desc>,
	label: string
): void {
	assert(
		!hasUnknownsRecursive(reflect(schema, msg)),
		`${label}: unexpected unknown fields`
	);
	const res = validator.validate(schema, msg);
	assert(
		res.kind === 'valid',
		`${label}: protovalidate failed: ${res.kind === 'invalid' ? res.error.message : res.kind}`
	);
}

// ---------------------------------------------------------------------------
// Test 1: apple/Fixtures/keys.binpb (144 KeyRow bijection)

function testKeysFixture(): number {
	const table = fromBinary(fpb.KeyTableSchema, readFixture('keys.binpb'), {
		readUnknownFields: true,
	});
	validateFixture(fpb.KeyTableSchema, table, 'keys.binpb');
	assert(
		table.rows.length === 144,
		`expected 144 keys, got ${table.rows.length}`
	);
	assert(
		KEY_USAGES.length === 144,
		`expected 144 KEY_USAGES, got ${KEY_USAGES.length}`
	);

	for (let i = 0; i < table.rows.length; i++) {
		const row = table.rows[i];
		const usage = KEY_USAGES[i];
		assert(
			domCodeOfKey(usage) === row.domCode,
			`keys[${i}]: expected ${row.domCode}, got ${domCodeOfKey(usage)}`
		);
		assert(
			encodeKeyUsage(usage) === row.usage,
			`keys[${i}] ${usage}: expected HID ${row.usage}, got ${encodeKeyUsage(usage)}`
		);
		assert(
			keyFromHid(hidOfKey(usage)) === usage,
			`hidOfKey(${usage}) round-trip failed`
		);
		assert(
			keyFromHid(row.usage) === usage,
			`keyFromHid(${row.usage}) !== ${usage}`
		);
		assert(
			keyFromDomCode(row.domCode) === usage,
			`keyFromDomCode(${row.domCode}) !== ${usage}`
		);
		// Sanity-check explicit presence on macVirtualKey: KeyA (0x04) has macVirtualKey = 0 set!
		if (row.domCode === 'KeyA') {
			const macField = fpb.KeyRowSchema.fields.find(
				(f) => f.localName === 'macVirtualKey'
			);
			assert(
				macField !== undefined &&
					isFieldSet(row, macField) &&
					row.macVirtualKey === 0,
				'KeyA must have macVirtualKey = 0 set'
			);
		}
	}

	// Reject gaps & prototype keys.
	assert(keyFromHid(0x00) === undefined, 'HID 0x00 must be undefined');
	assert(keyFromHid(0x32) === undefined, 'HID 0x32 gap must be undefined');
	assert(keyFromHid(0xff) === undefined, 'HID 0xFF must be undefined');
	assert(keyFromDomCode('') === undefined, 'empty code must be undefined');
	assert(
		keyFromDomCode('toString') === undefined,
		'prototype key toString must be undefined'
	);
	assert(
		keyFromDomCode('KeyUnknown') === undefined,
		'unknown code must be undefined'
	);
	return table.rows.length;
}

// ---------------------------------------------------------------------------
// Test 2: apple/Fixtures/av1.binpb (6 Av1Stream entries)

function testAv1Fixture(): number {
	const clip = fromBinary(fpb.Av1ClipSchema, readFixture('av1.binpb'), {
		readUnknownFields: true,
	});
	validateFixture(fpb.Av1ClipSchema, clip, 'av1.binpb');
	assert(
		clip.streams.length === 6,
		`expected 6 AV1 streams, got ${clip.streams.length}`
	);
	for (let i = 0; i < clip.streams.length; i++) {
		const stream = clip.streams[i];
		validateFixture(fpb.Av1StreamSchema, stream, `av1.binpb[${i}]`);
		assert(
			stream.key[0] === 0x12 && stream.key[1] === 0x00,
			`av1[${i}]: key missing temporal delimiter`
		);
		assert(
			stream.delta[0] === 0x12 && stream.delta[1] === 0x00,
			`av1[${i}]: delta missing temporal delimiter`
		);
		// Codec string round-trips cleanly through Down.open boundary.
		const openBytes = encodeDown({
			kind: 'open',
			open: {
				capability: new Uint8Array(32).fill(0x22),
				codec: stream.codec,
				schema: SCHEMA_DIGEST,
			},
		});
		const decoded = decodeDown(openBytes);
		assert(
			decoded.kind === 'open' && decoded.open.codec === stream.codec,
			`av1[${i}]: Open codec round-trip failed`
		);
	}
	return clip.streams.length;
}

// ---------------------------------------------------------------------------
// Test 3 & 4: apple/Fixtures/wire.binpb (181 cases) + independent protovalidate oracle

interface OracleCounts {
	total: number;
	valid: number;
	refused: number;
	oracleChecked: number;
	protovalidateValid: number;
	protovalidateInvalid: number;
	rulesCovered: number;
}

function runOracle(
	schema: DescMessage,
	payload: Uint8Array
): { readonly ok: boolean; readonly source: string } {
	if (payload.byteLength > MAX_MESSAGE) {
		return { ok: false, source: 'max_message' };
	}
	let msg: Message;
	try {
		msg = fromBinary(schema, payload, { readUnknownFields: true });
	} catch {
		return { ok: false, source: 'wire_decode' };
	}
	const rm = reflect(schema, msg);
	if (hasUnknownsRecursive(rm)) {
		return { ok: false, source: 'unknown_field' };
	}
	const result = validator.validate(schema, msg);
	if (result.kind === 'invalid') {
		return { ok: false, source: 'protovalidate' };
	}
	if (result.kind === 'error') {
		throw new Error(`protovalidate runtime error: ${result.error.message}`);
	}
	const boundaryErr = checkDocumentedBoundaryCaps(rm);
	if (boundaryErr !== undefined) {
		return { ok: false, source: boundaryErr };
	}
	return { ok: true, source: 'valid' };
}

function testWireFixtureAndOracle(): OracleCounts {
	const suite = fromBinary(fpb.WireCasesSchema, readFixture('wire.binpb'), {
		readUnknownFields: true,
	});
	validateFixture(fpb.WireCasesSchema, suite, 'wire.binpb');

	const names = new Set<string>();
	const rulesSeen = new Set<RefusalRule>();
	let valid = 0;
	let refused = 0;
	let oracleChecked = 0;
	let protovalidateValid = 0;
	let protovalidateInvalid = 0;

	const protoOnlyExcluded = new Set<RefusalRule>([
		'WIRE_DECODE',
		'UNKNOWN_FIELD',
		'SELECTION_TOO_LARGE',
		'LINK_WITHOUT_HOST',
	]);

	for (const c of suite.cases) {
		assert(!names.has(c.name), `duplicate case name: ${c.name}`);
		names.add(c.name);

		if (c.input.case === 'message' && c.verdict.case === 'canonical') {
			valid++;
			oracleChecked++;
			const { kind, payload } = c.input.value;
			const got = decodeAndReencode(kind, payload);
			assert(bytesEqual(got, c.verdict.value), `${c.name}: canonical mismatch`);
			const again = decodeAndReencode(kind, got);
			assert(bytesEqual(again, got), `${c.name}: not idempotent`);

			const oracle = runOracle(schemaForKind(kind), payload);
			assert(
				oracle.ok,
				`${c.name}: oracle disagreed on valid case (source=${oracle.source})`
			);
			protovalidateValid++;
		} else if (c.input.case === 'message' && c.verdict.case === 'refused') {
			refused++;
			oracleChecked++;
			const wantRule = fixtureRuleToRule(c.verdict.value);
			rulesSeen.add(wantRule);
			const { kind, payload } = c.input.value;

			let caught: ProtocolError | undefined;
			try {
				decodeAndReencode(kind, payload);
			} catch (err) {
				if (err instanceof ProtocolError) {
					caught = err;
				} else {
					throw err;
				}
			}
			assert(
				caught !== undefined,
				`${c.name}: expected refusal ${wantRule}, but decoded ok`
			);
			assert(
				caught?.rule === wantRule,
				`${c.name}: expected ${wantRule}, got ${caught?.rule}`
			);

			const oracle = runOracle(schemaForKind(kind), payload);
			assert(
				!oracle.ok,
				`${c.name}: oracle unexpectedly accepted refused case (${wantRule})`
			);
			if (!protoOnlyExcluded.has(wantRule)) {
				assert(
					oracle.source === 'protovalidate',
					`${c.name}: expected protovalidate rejection for ${wantRule}, got ${oracle.source}`
				);
				protovalidateInvalid++;
			}
		} else if (c.input.case === 'framed' && c.verdict.case === 'canonical') {
			valid++;
			const unframed = unframeExact(c.input.value);
			assert(
				bytesEqual(unframed, c.verdict.value),
				`${c.name}: unframed payload mismatch`
			);
			assert(
				bytesEqual(frameBytes(c.verdict.value), c.input.value),
				`${c.name}: re-framed bytes mismatch`
			);
		} else if (c.input.case === 'framed' && c.verdict.case === 'refused') {
			refused++;
			const wantRule = fixtureRuleToRule(c.verdict.value);
			rulesSeen.add(wantRule);

			let caught: ProtocolError | undefined;
			try {
				decodeFramed(c.input.value);
			} catch (err) {
				if (err instanceof ProtocolError) {
					caught = err;
				} else {
					throw err;
				}
			}
			assert(
				caught !== undefined,
				`${c.name}: expected framed refusal ${wantRule}, but succeeded`
			);
			assert(
				caught?.rule === wantRule,
				`${c.name}: expected ${wantRule}, got ${caught?.rule}`
			);
		} else {
			throw new Error(`${c.name}: unexpected input/verdict combination`);
		}
	}

	assert(
		suite.cases.length >= 181,
		`expected >= 181 cases, got ${suite.cases.length}`
	);
	assert(valid >= 89, `expected >= 89 valid cases, got ${valid}`);
	assert(refused >= 92, `expected >= 92 refused cases, got ${refused}`);
	for (const rule of REFUSAL_RULES) {
		assert(rulesSeen.has(rule), `wire.binpb missing coverage for ${rule}`);
	}

	return {
		total: suite.cases.length,
		valid,
		refused,
		oracleChecked,
		protovalidateValid,
		protovalidateInvalid,
		rulesCovered: rulesSeen.size,
	};
}

// ---------------------------------------------------------------------------
// Test 5: Streaming Framer, edge cases, and encode-side validation

function expectRule(fn: () => void, want: RefusalRule, label: string): void {
	try {
		fn();
	} catch (err) {
		if (err instanceof ProtocolError) {
			assert(
				err.rule === want,
				`${label}: expected ${want}, got ${err.rule} (${err.detail})`
			);
			return;
		}
		throw err;
	}
	throw new Error(`${label}: expected ProtocolError(${want}), did not throw`);
}

function testFramerAndEncodeValidation(): void {
	const msgs = [
		encodeOpening({ kind: 'join' }),
		encodeOpening({ kind: 'stats' }),
		encodeOpening({ kind: 'open', url: 'https://example.com/a?x=1' }),
		new Uint8Array(300).fill(0xab),
	];
	const framedParts = msgs.map(frameBytes);
	const totalLen = framedParts.reduce((n, p) => n + p.byteLength, 0);
	const stream = new Uint8Array(totalLen);
	let offset = 0;
	for (const part of framedParts) {
		stream.set(part, offset);
		offset += part.byteLength;
	}

	const framer = new Framer();
	const got: Uint8Array[] = [];
	for (let i = 0; i < stream.byteLength; i++) {
		framer.push(stream.subarray(i, i + 1));
		for (;;) {
			const frame = framer.nextFrame();
			if (frame === undefined) break;
			got.push(frame);
		}
	}
	framer.finish();
	assert(framer.isEmpty(), 'framer should be empty after finish');
	assert(got.length === msgs.length, 'framer frame count mismatch');
	for (let i = 0; i < msgs.length; i++) {
		assert(bytesEqual(got[i], msgs[i]), `framer frame[${i}] mismatch`);
	}

	// Partial frame at EOF throws TRUNCATED.
	const partial = new Framer();
	partial.push(new Uint8Array([0x05, 0x01, 0x02]));
	assert(partial.nextFrame() === undefined, 'partial frame should wait');
	expectRule(() => partial.finish(), 'TRUNCATED', 'partial EOF');

	// Overlong varint fails immediately on 10 bytes.
	const overlong = new Framer();
	overlong.push(new Uint8Array(10).fill(0x80));
	expectRule(() => overlong.nextFrame(), 'OVERLONG_VARINT', 'overlong framer');

	// Over-max length fails immediately as soon as varint completes.
	const huge = new Framer();
	huge.push(encodeVarint(MAX_MESSAGE + 1));
	expectRule(() => huge.nextFrame(), 'OVER_MAX_MESSAGE', 'over-max framer');

	// Empty input & trailing bytes.
	expectRule(
		() => decodeFramed(new Uint8Array(0)),
		'TRUNCATED',
		'empty framed'
	);
	expectRule(
		() => unframeExact(new Uint8Array([0x01, 0xaa, 0xbb])),
		'WIRE_DECODE',
		'trailing bytes'
	);

	// Wire-type mismatch with non-zero payload (would slip past unchecked fromBinary).
	expectRule(
		() =>
			decodeFrame(
				new Uint8Array([
					0x09, 1, 0, 0, 0, 0, 0, 0, 0, 0x10, 1, 0x18, 0, 0x22, 1, 1,
				])
			),
		'WIRE_DECODE',
		'non-zero wire type mismatch'
	);

	// Encode-side invariant checks.
	expectRule(
		() => encodeOpening({ kind: 'open', url: 'https://[::1]/a b' }),
		'LINK_URI',
		'encode bad URI'
	);
	expectRule(
		() => encodeOpening({ kind: 'open', url: 'https://' }),
		'LINK_WITHOUT_HOST',
		'encode hostless link'
	);
	expectRule(
		() =>
			encodeUp({
				kind: 'pointer',
				pointer: { buttons: [] },
			}),
		'POINTER_EMPTY',
		'encode empty pointer'
	);
	expectRule(
		() =>
			encodeUp({
				kind: 'textCommit',
				textCommit: { text: 'bad\0nul' },
			}),
		'TEXT_COMMIT_NUL',
		'encode NUL textCommit'
	);
	assert(SCHEMA_DIGEST.byteLength === 32, 'SCHEMA_DIGEST must be 32 bytes');
}

// ---------------------------------------------------------------------------
// Test 6: Up.tablet (TabletFrame) round-trips, refusals, & protovalidate oracle

function testTabletWireAndOracle(): void {
	const sample: TabletSample = {
		at: { x: 12_800, y: 25_600 },
		pressure: 32_768,
		distance: 1024,
		tiltX256: -11_520,
		tiltY256: 23_040,
		rotation256: 92_159,
		dtUs: 4167,
	};

	const validUps: readonly Up[] = [
		{
			kind: 'tablet',
			tablet: {
				kind: 'proximityIn',
				proximityIn: { tool: 'pen', pose: { ...sample, dtUs: 0 } },
			},
		},
		{
			kind: 'tablet',
			tablet: {
				kind: 'proximityIn',
				proximityIn: {
					tool: 'eraser',
					pose: { ...sample, pressure: 0, dtUs: 0 },
				},
			},
		},
		{
			kind: 'tablet',
			tablet: {
				kind: 'motion',
				motion: {
					samples: [{ ...sample, dtUs: 0 }, sample],
					tip: 'down',
					buttons: [
						{ button: 'stylus', state: 'pressed' },
						{ button: 'stylus2', state: 'released' },
						{ button: 'stylus3', state: 'pressed' },
					],
				},
			},
		},
		// Explicit presence on TABLET_TIP_UP (enum value 0) with empty samples & buttons:
		{
			kind: 'tablet',
			tablet: {
				kind: 'motion',
				motion: { samples: [], tip: 'up', buttons: [] },
			},
		},
		{
			kind: 'tablet',
			tablet: { kind: 'proximityOut' },
		},
	];

	for (let i = 0; i < validUps.length; i++) {
		const bytes = encodeUp(validUps[i]);
		const oracle = runOracle(pb.UpSchema, bytes);
		assert(
			oracle.ok,
			`tablet valid[${i}]: protovalidate oracle rejected (${oracle.source})`
		);
		const decoded = decodeUp(bytes);
		const reencoded = encodeUp(decoded);
		assert(
			bytesEqual(bytes, reencoded),
			`tablet valid[${i}]: round-trip mismatch`
		);
		if (
			i === 3 &&
			decoded.kind === 'tablet' &&
			decoded.tablet.kind === 'motion'
		) {
			assert(
				decoded.tablet.motion.tip === 'up',
				'TABLET_TIP_UP (0) explicit presence lost on round-trip'
			);
		}
	}

	// Encode-side & decode-side refusal checks verified against protovalidate oracle:
	expectRule(
		() =>
			encodeUp({
				kind: 'tablet',
				tablet: {
					kind: 'motion',
					motion: { samples: [], buttons: [] },
				},
			}),
		'TABLET_MOTION_EMPTY',
		'encode empty TabletMotion'
	);

	expectRule(
		() =>
			encodeUp({
				kind: 'tablet',
				tablet: {
					kind: 'motion',
					motion: {
						samples: [],
						buttons: [
							{ button: 'stylus', state: 'pressed' },
							{ button: 'stylus', state: 'released' },
						],
					},
				},
			}),
		'TABLET_BUTTONS_UNIQUE',
		'encode duplicate tablet button'
	);

	expectRule(
		() =>
			encodeUp({
				kind: 'tablet',
				tablet: {
					kind: 'motion',
					motion: {
						samples: Array.from({ length: 65 }, () => ({ ...sample, dtUs: 0 })),
						buttons: [],
					},
				},
			}),
		'INVALID_LENGTH',
		'encode >64 tablet samples'
	);

	expectRule(
		() =>
			encodeUp({
				kind: 'tablet',
				tablet: {
					kind: 'proximityIn',
					proximityIn: { tool: 'pen', pose: { ...sample, pressure: 65_536 } },
				},
			}),
		'OUT_OF_RANGE',
		'encode pressure > 65535'
	);

	expectRule(
		() =>
			encodeUp({
				kind: 'tablet',
				tablet: {
					kind: 'proximityIn',
					proximityIn: { tool: 'pen', pose: { ...sample, tiltX256: 23_041 } },
				},
			}),
		'OUT_OF_RANGE',
		'encode tiltX256 > 23040'
	);

	expectRule(
		() =>
			encodeUp({
				kind: 'tablet',
				tablet: {
					kind: 'proximityIn',
					proximityIn: { tool: 'pen', pose: { ...sample, tiltY256: -23_041 } },
				},
			}),
		'OUT_OF_RANGE',
		'encode tiltY256 < -23040'
	);

	expectRule(
		() =>
			encodeUp({
				kind: 'tablet',
				tablet: {
					kind: 'proximityIn',
					proximityIn: {
						tool: 'pen',
						pose: { ...sample, rotation256: 92_160 },
					},
				},
			}),
		'OUT_OF_RANGE',
		'encode rotation256 >= 92160'
	);

	expectRule(
		() =>
			encodeUp({
				kind: 'tablet',
				tablet: {
					kind: 'proximityIn',
					proximityIn: { tool: 'pen', pose: { ...sample, dtUs: 100_001 } },
				},
			}),
		'OUT_OF_RANGE',
		'encode dtUs > 100000'
	);

	// Decode-side wire refusal cases cross-checked with protovalidate oracle:
	const badWireCases: readonly [string, Uint8Array, RefusalRule][] = [
		[
			'missing tablet_frame.event oneof',
			toBinary(
				pb.UpSchema,
				create(pb.UpSchema, {
					is: { case: 'tablet', value: create(pb.TabletFrameSchema) },
				})
			),
			'MISSING_ONEOF',
		],
		[
			'empty TabletMotion on wire',
			toBinary(
				pb.UpSchema,
				create(pb.UpSchema, {
					is: {
						case: 'tablet',
						value: create(pb.TabletFrameSchema, {
							event: { case: 'motion', value: create(pb.TabletMotionSchema) },
						}),
					},
				})
			),
			'TABLET_MOTION_EMPTY',
		],
		[
			'duplicate TabletButton on wire',
			toBinary(
				pb.UpSchema,
				create(pb.UpSchema, {
					is: {
						case: 'tablet',
						value: create(pb.TabletFrameSchema, {
							event: {
								case: 'motion',
								value: create(pb.TabletMotionSchema, {
									buttons: [
										create(pb.TabletButtonChangeSchema, {
											button: pb.TabletButton.STYLUS,
											state: pb.ButtonState.PRESSED,
										}),
										create(pb.TabletButtonChangeSchema, {
											button: pb.TabletButton.STYLUS,
											state: pb.ButtonState.RELEASED,
										}),
									],
								}),
							},
						}),
					},
				})
			),
			'TABLET_BUTTONS_UNIQUE',
		],
		[
			'missing TabletProximityIn.pose on wire',
			toBinary(
				pb.UpSchema,
				create(pb.UpSchema, {
					is: {
						case: 'tablet',
						value: create(pb.TabletFrameSchema, {
							event: {
								case: 'proximityIn',
								value: create(pb.TabletProximityInSchema, {
									tool: pb.TabletTool.PEN,
								}),
							},
						}),
					},
				})
			),
			'MISSING_REQUIRED',
		],
	];

	for (const [label, payload, wantRule] of badWireCases) {
		expectRule(() => decodeUp(payload), wantRule, label);
		const oracle = runOracle(pb.UpSchema, payload);
		assert(
			!oracle.ok && oracle.source === 'protovalidate',
			`${label}: protovalidate oracle should reject, got ${oracle.source}`
		);
	}
}

const keyCount = testKeysFixture();
const av1Count = testAv1Fixture();
testFramerAndEncodeValidation();
testTabletWireAndOracle();
const wireStats = testWireFixtureAndOracle();

console.log(
	`wire: keys=${keyCount}/144, av1=${av1Count}/6, ` +
		`wire=${wireStats.total} (${wireStats.valid} valid + ${wireStats.refused} refused, ` +
		`${wireStats.rulesCovered}/${REFUSAL_RULES.length} rules), ` +
		`oracle=${wireStats.oracleChecked} checked ` +
		`(${wireStats.protovalidateValid} protovalidate-valid, ${wireStats.protovalidateInvalid} protovalidate-invalid)`
);
