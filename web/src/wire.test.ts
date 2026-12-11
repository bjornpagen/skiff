// Conformance suite for web/src/wire/ against canonical Rust-generated fixtures:
//   - apple/Fixtures/keys.binpb (144 KeyRow bijection)
//   - apple/Fixtures/av1.binpb (6 recorded AV1 streams)
//   - apple/Fixtures/wire.binpb (WireCase vectors covering all 26 RefusalRules)
// Run: node web/src/wire.test.ts

import { readFileSync } from 'node:fs';
import {
	create,
	fromBinary,
	isFieldSet,
	toBinary,
	type DescMessage,
	type MessageShape,
} from '@bufbuild/protobuf';
import {
	isReflectMessage,
	reflect,
	type ReflectMessage,
} from '@bufbuild/protobuf/reflect';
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
	validateUrl,
	type OpenTarget,
	type RefusalRule,
	type SurfaceShow,
	type TabletPose,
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

// ---------------------------------------------------------------------------
// Independent recursive $unknown + closed-enum checker for fixtures.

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
		case fpb.RefusalRule.URL_SCHEME:
			return 'URL_SCHEME';
		case fpb.RefusalRule.URL_INVALID:
			return 'URL_INVALID';
		case fpb.RefusalRule.URL_WITHOUT_HOST:
			return 'URL_WITHOUT_HOST';
		case fpb.RefusalRule.POINTER_BUTTONS_UNIQUE:
			return 'POINTER_BUTTONS_UNIQUE';
		case fpb.RefusalRule.SCROLL_MOVE_EMPTY:
			return 'SCROLL_MOVE_EMPTY';
		case fpb.RefusalRule.DISCRETE_SCROLL_EMPTY:
			return 'DISCRETE_SCROLL_EMPTY';
		case fpb.RefusalRule.TEXT_COMMIT_NUL:
			return 'TEXT_COMMIT_NUL';
		case fpb.RefusalRule.AUDIO_SAMPLES:
			return 'AUDIO_SAMPLES';
		case fpb.RefusalRule.TABLET_BUTTONS_UNIQUE:
			return 'TABLET_BUTTONS_UNIQUE';
		case fpb.RefusalRule.DELIVER_TEXT_NUL:
			return 'DELIVER_TEXT_NUL';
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

function validateFixture<Desc extends DescMessage>(
	schema: Desc,
	msg: MessageShape<Desc>,
	label: string
): void {
	assert(
		!hasUnknownsRecursive(reflect(schema, msg)),
		`${label}: unexpected unknown fields`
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
// Test 3: Streaming Framer, URL validator, OpenTarget, & schema round-trips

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

function wrapSurfaceShowDown(show: pb.SurfaceShow): Uint8Array {
	return toBinary(
		pb.DownSchema,
		create(pb.DownSchema, {
			is: {
				case: 'openTarget',
				value: create(pb.OpenTargetSchema, {
					kind: {
						case: 'surface',
						value: create(pb.SurfaceActionSchema, {
							is: { case: 'show', value: show },
						}),
					},
				}),
			},
		})
	);
}

function wrapSurfaceShowOpening(show: pb.SurfaceShow): Uint8Array {
	return toBinary(
		pb.OpeningSchema,
		create(pb.OpeningSchema, {
			is: {
				case: 'open',
				value: create(pb.OpenTargetSchema, {
					kind: {
						case: 'surface',
						value: create(pb.SurfaceActionSchema, {
							is: { case: 'show', value: show },
						}),
					},
				}),
			},
		})
	);
}

function testUrlValidationAndOpenTarget(): void {
	const validUrls = [
		'https://example.com',
		'http://localhost:8080/a?x=1&y=2#frag',
		'https://[::1]:443/path%20encoded',
		'https://user:pass@example.com/ok',
	];
	for (const url of validUrls) {
		assert(validateUrl(url) === url, `valid url failed: ${url}`);
	}

	expectRule(() => validateUrl(''), 'INVALID_LENGTH', 'empty url');
	expectRule(
		() => validateUrl(`https://example.com/${'a'.repeat(8192)}`),
		'INVALID_LENGTH',
		'url > 8192 bytes'
	);
	expectRule(
		() => validateUrl('ftp://example.com/file'),
		'URL_SCHEME',
		'ftp scheme'
	);
	expectRule(
		() => validateUrl('javascript:alert(1)'),
		'URL_SCHEME',
		'javascript scheme'
	);
	expectRule(
		() => validateUrl('HTTPS://example.com'),
		'URL_SCHEME',
		'uppercase HTTPS scheme'
	);
	expectRule(
		() => validateUrl('https://example.com/a b'),
		'URL_INVALID',
		'space in url'
	);
	expectRule(
		() => validateUrl('https://[::1/path'),
		'URL_INVALID',
		'unclosed ipv6'
	);
	expectRule(
		() => validateUrl('http://example.com/%ZZ'),
		'URL_INVALID',
		'bad percent escape'
	);
	expectRule(
		() => validateUrl('https://example.com/é'),
		'URL_INVALID',
		'non-ascii url'
	);
	expectRule(
		() => validateUrl('https://'),
		'URL_WITHOUT_HOST',
		'empty authority'
	);
	expectRule(
		() => validateUrl('https:///path'),
		'URL_WITHOUT_HOST',
		'triple slash'
	);
	expectRule(
		() => validateUrl('http://:8080/path'),
		'URL_WITHOUT_HOST',
		'port only'
	);
	expectRule(
		() => validateUrl('https://user@/path'),
		'URL_WITHOUT_HOST',
		'userinfo only'
	);

	// OpenTarget round-trips on both Opening and Down:
	const targets: readonly OpenTarget[] = [
		{ kind: 'external', url: 'https://example.com/ext' },
		{
			kind: 'surface',
			action: { is: 'show', show: { url: 'https://example.com/surf' } },
		},
		{
			kind: 'surface',
			action: {
				is: 'show',
				show: { url: 'https://example.com/surf', target: 1n },
			},
		},
		{
			kind: 'surface',
			action: {
				is: 'show',
				show: {
					url: 'https://example.com/surf',
					target: 0xffff_ffff_ffff_ffffn,
				},
			},
		},
		{
			kind: 'surface',
			action: {
				is: 'show',
				show: { url: 'https://example.com/surf', origin: 'Ghostty — zsh' },
			},
		},
		{
			kind: 'surface',
			action: {
				is: 'show',
				show: { url: 'https://example.com/surf', origin: 'é'.repeat(64) },
			},
		},
		{
			kind: 'surface',
			action: {
				is: 'show',
				show: {
					url: 'https://example.com/surf',
					target: 42n,
					origin: 'Terminal',
				},
			},
		},
		{ kind: 'surface', action: { is: 'dismiss' } },
	];
	for (let i = 0; i < targets.length; i++) {
		const target = targets[i];
		const openBytes = encodeOpening({ kind: 'open', target });
		const decodedOpen = decodeOpening(openBytes);
		assert(
			bytesEqual(openBytes, encodeOpening(decodedOpen)),
			`Opening.open[${i}] round-trip`
		);
		const downBytes = encodeDown({ kind: 'openTarget', target });
		const decodedDown = decodeDown(downBytes);
		assert(
			bytesEqual(downBytes, encodeDown(decodedDown)),
			`Down.openTarget[${i}] round-trip`
		);
		if (
			target.kind === 'surface' &&
			target.action.is === 'show' &&
			decodedDown.kind === 'openTarget' &&
			decodedDown.target.kind === 'surface' &&
			decodedDown.target.action.is === 'show'
		) {
			const want = target.action.show;
			const got = decodedDown.target.action.show;
			assert(got.url === want.url, `SurfaceShow[${i}]: url mismatch`);
			assert(got.target === want.target, `SurfaceShow[${i}]: target mismatch`);
			assert(got.origin === want.origin, `SurfaceShow[${i}]: origin mismatch`);
			assert(
				Object.hasOwn(got, 'target') === (want.target !== undefined),
				`SurfaceShow[${i}]: unexpected target own property`
			);
			assert(
				Object.hasOwn(got, 'origin') === (want.origin !== undefined),
				`SurfaceShow[${i}]: unexpected origin own property`
			);
		}
	}

	// SurfaceShow encode-side refusals:
	const badShows: readonly [string, SurfaceShow, RefusalRule][] = [
		[
			'encode SurfaceShow bad url scheme',
			{ url: 'ftp://example.com/surf' },
			'URL_SCHEME',
		],
		[
			'encode SurfaceShow target == 0n',
			{ url: 'https://example.com/surf', target: 0n },
			'OUT_OF_RANGE',
		],
		[
			'encode SurfaceShow negative target',
			{ url: 'https://example.com/surf', target: -1n },
			'OUT_OF_RANGE',
		],
		[
			'encode SurfaceShow target > max u64',
			{ url: 'https://example.com/surf', target: 0x1_0000_0000_0000_0000n },
			'OUT_OF_RANGE',
		],
		[
			'encode SurfaceShow empty origin',
			{ url: 'https://example.com/surf', origin: '' },
			'INVALID_LENGTH',
		],
		[
			'encode SurfaceShow >128 ASCII bytes origin',
			{ url: 'https://example.com/surf', origin: 'a'.repeat(129) },
			'INVALID_LENGTH',
		],
		[
			'encode SurfaceShow >128 UTF-8 bytes origin',
			{ url: 'https://example.com/surf', origin: 'é'.repeat(65) },
			'INVALID_LENGTH',
		],
		[
			'encode SurfaceShow NUL control char in origin',
			{ url: 'https://example.com/surf', origin: 'term\0bad' },
			'INVALID_LENGTH',
		],
		[
			'encode SurfaceShow LF control char in origin',
			{ url: 'https://example.com/surf', origin: 'term\nbad' },
			'INVALID_LENGTH',
		],
		[
			'encode SurfaceShow US control char in origin',
			{ url: 'https://example.com/surf', origin: 'term\x1fbad' },
			'INVALID_LENGTH',
		],
		[
			'encode SurfaceShow DEL control char in origin',
			{ url: 'https://example.com/surf', origin: 'term\x7fbad' },
			'INVALID_LENGTH',
		],
		[
			'encode SurfaceShow C1 NEL control char in origin',
			{ url: 'https://example.com/surf', origin: 'term\u0085bad' },
			'INVALID_LENGTH',
		],
		[
			'encode SurfaceShow C1 APC control char in origin',
			{ url: 'https://example.com/surf', origin: 'term\u009fbad' },
			'INVALID_LENGTH',
		],
	];
	for (const [label, show, wantRule] of badShows) {
		expectRule(
			() =>
				encodeDown({
					kind: 'openTarget',
					target: { kind: 'surface', action: { is: 'show', show } },
				}),
			wantRule,
			label
		);
	}

	// SurfaceShow decode-side wire refusals:
	// Build raw Down.openTarget containing unknown field 99 (varint 1) on SurfaceShow:
	const validShowWire = toBinary(
		pb.SurfaceShowSchema,
		create(pb.SurfaceShowSchema, {
			url: create(pb.UrlSchema, { raw: 'https://example.com/surf' }),
		})
	);
	const showWithUnknown = new Uint8Array(validShowWire.byteLength + 3);
	showWithUnknown.set(validShowWire, 0);
	// Field 99, wire type 0 (varint): (99 << 3) | 0 = 792 -> varint [0x98, 0x06], value 0x01
	showWithUnknown[validShowWire.byteLength] = 0x98;
	showWithUnknown[validShowWire.byteLength + 1] = 0x06;
	showWithUnknown[validShowWire.byteLength + 2] = 0x01;
	// SurfaceAction.show = field 1, wire type 2 (LEN): (1 << 3) | 2 = 0x0a
	const surfaceActionWire = new Uint8Array(2 + showWithUnknown.byteLength);
	surfaceActionWire[0] = 0x0a;
	surfaceActionWire[1] = showWithUnknown.byteLength;
	surfaceActionWire.set(showWithUnknown, 2);
	// OpenTarget.surface = field 2, wire type 2 (LEN): (2 << 3) | 2 = 0x12
	const openTargetWire = new Uint8Array(2 + surfaceActionWire.byteLength);
	openTargetWire[0] = 0x12;
	openTargetWire[1] = surfaceActionWire.byteLength;
	openTargetWire.set(surfaceActionWire, 2);
	// Down.open_target = field 5, wire type 2 (LEN): (5 << 3) | 2 = 0x2a
	const downShowUnknown = new Uint8Array(2 + openTargetWire.byteLength);
	downShowUnknown[0] = 0x2a;
	downShowUnknown[1] = openTargetWire.byteLength;
	downShowUnknown.set(openTargetWire, 2);

	const validUrl = create(pb.UrlSchema, { raw: 'https://example.com/surf' });
	const badShowProtos: readonly [string, pb.SurfaceShow, RefusalRule][] = [
		[
			'missing surface_show.url (empty)',
			create(pb.SurfaceShowSchema),
			'MISSING_REQUIRED',
		],
		[
			'missing surface_show.url (target + origin set)',
			create(pb.SurfaceShowSchema, { target: 7n, origin: 'Ghostty' }),
			'MISSING_REQUIRED',
		],
		[
			'surface_show.target == 0n on wire',
			create(pb.SurfaceShowSchema, { url: validUrl, target: 0n }),
			'OUT_OF_RANGE',
		],
		[
			'empty surface_show.origin on wire',
			create(pb.SurfaceShowSchema, { url: validUrl, origin: '' }),
			'INVALID_LENGTH',
		],
		[
			'oversized surface_show.origin on wire',
			create(pb.SurfaceShowSchema, { url: validUrl, origin: 'é'.repeat(65) }),
			'INVALID_LENGTH',
		],
		[
			'control char LF in surface_show.origin on wire',
			create(pb.SurfaceShowSchema, { url: validUrl, origin: 'term\nbad' }),
			'INVALID_LENGTH',
		],
		[
			'control char DEL in surface_show.origin on wire',
			create(pb.SurfaceShowSchema, { url: validUrl, origin: 'term\x7fbad' }),
			'INVALID_LENGTH',
		],
		[
			'control char C1 NEL in surface_show.origin on wire',
			create(pb.SurfaceShowSchema, { url: validUrl, origin: 'term\u0085bad' }),
			'INVALID_LENGTH',
		],
	];
	for (const [label, show, wantRule] of badShowProtos) {
		expectRule(
			() => decodeDown(wrapSurfaceShowDown(show)),
			wantRule,
			`Down ${label}`
		);
		expectRule(
			() => decodeOpening(wrapSurfaceShowOpening(show)),
			wantRule,
			`Opening ${label}`
		);
	}
	expectRule(
		() => decodeDown(downShowUnknown),
		'UNKNOWN_FIELD',
		'unknown field on SurfaceShow'
	);
}

function testFramerAndEncodeValidation(): void {
	const msgs = [
		encodeOpening({ kind: 'join' }),
		encodeOpening({ kind: 'stats' }),
		encodeOpening({
			kind: 'open',
			target: { kind: 'external', url: 'https://example.com/a?x=1' },
		}),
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

	// Encode-side invariant checks across new representation-first types:
	expectRule(
		() =>
			encodeOpening({
				kind: 'open',
				target: { kind: 'external', url: 'https://[::1]/a b' },
			}),
		'URL_INVALID',
		'encode bad URL'
	);
	expectRule(
		() =>
			encodeOpening({
				kind: 'open',
				target: { kind: 'external', url: 'https://' },
			}),
		'URL_WITHOUT_HOST',
		'encode hostless URL'
	);
	expectRule(
		() =>
			encodeUp({
				kind: 'pointer',
				pointer: { is: 'buttons', buttons: [] },
			}),
		'INVALID_LENGTH',
		'encode empty PointerButtons'
	);
	expectRule(
		() =>
			encodeUp({
				kind: 'pointer',
				pointer: {
					is: 'scroll',
					scroll: {
						kind: 'continuous',
						continuous: { is: 'move', dx: 0, dy: 0 },
					},
				},
			}),
		'SCROLL_MOVE_EMPTY',
		'encode zero-delta ScrollMove'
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
	expectRule(
		() =>
			encodeUp({
				kind: 'textDelete',
				textDelete: { is: 'before', count: 0 },
			}),
		'OUT_OF_RANGE',
		'encode zero TextDelete.before'
	);
	expectRule(
		() =>
			encodeUp({
				kind: 'textDelete',
				textDelete: { is: 'both', before: 1, after: 1025 },
			}),
		'OUT_OF_RANGE',
		'encode >1024 TextDelete.both'
	);

	// Round-trips for WatchState, StreamWish, ContinuousScroll (move + stop), PointerEvent, TextDelete:
	const roundTripUps: readonly Up[] = [
		{ kind: 'watch', watch: { is: 'off' } },
		{
			kind: 'watch',
			watch: { is: 'watching', holds: { kind: 'nothing' } },
		},
		{
			kind: 'watch',
			watch: { is: 'watching', holds: { kind: 'through', version: 42 } },
		},
		{ kind: 'audio', audio: 'on' },
		{ kind: 'audio', audio: 'off' },
		{ kind: 'mic', mic: 'on' },
		{ kind: 'mic', mic: 'off' },
		{
			kind: 'pointer',
			pointer: {
				is: 'scroll',
				scroll: {
					kind: 'continuous',
					continuous: { is: 'move', dx: 0, dy: -256, phase: 'began' },
				},
			},
		},
		{
			kind: 'pointer',
			pointer: {
				is: 'scroll',
				scroll: {
					kind: 'continuous',
					continuous: { is: 'stop', stop: 'ended' },
				},
			},
		},
		{
			kind: 'pointer',
			pointer: {
				is: 'scroll',
				scroll: {
					kind: 'continuous',
					continuous: { is: 'stop', stop: 'cancelled' },
				},
			},
		},
		{ kind: 'textDelete', textDelete: { is: 'before', count: 3 } },
		{ kind: 'textDelete', textDelete: { is: 'after', count: 2 } },
		{ kind: 'textDelete', textDelete: { is: 'both', before: 1, after: 4 } },
	];
	for (let i = 0; i < roundTripUps.length; i++) {
		const bytes = encodeUp(roundTripUps[i]);
		assert(
			bytesEqual(bytes, encodeUp(decodeUp(bytes))),
			`roundTripUps[${i}] mismatch`
		);
	}

	assert(SCHEMA_DIGEST.byteLength === 32, 'SCHEMA_DIGEST must be 32 bytes');
}

// ---------------------------------------------------------------------------
// Test 4: Up.tablet (TabletFrame) round-trips & wire refusals

function testTabletWire(): void {
	const hoverPose: TabletPose = {
		state: 'hover',
		at: { x: 12_800, y: 25_600 },
		distance: 1024,
		tiltX256: -11_520,
		tiltY256: 23_040,
		rotation256: 92_159,
		dtUs: 0,
	};
	const contactPose: TabletPose = {
		state: 'contact',
		at: { x: 12_800, y: 25_600 },
		pressure: 32_768,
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
				proximityIn: { tool: 'pen', pose: hoverPose },
			},
		},
		{
			kind: 'tablet',
			tablet: {
				kind: 'proximityIn',
				proximityIn: {
					tool: 'eraser',
					pose: { ...contactPose, dtUs: 0 },
				},
			},
		},
		{
			kind: 'tablet',
			tablet: {
				kind: 'update',
				update: {
					is: 'poses',
					poses: [hoverPose, contactPose],
					buttons: [
						{ button: 'stylus', state: 'pressed' },
						{ button: 'stylus2', state: 'released' },
						{ button: 'stylus3', state: 'pressed' },
					],
				},
			},
		},
		{
			kind: 'tablet',
			tablet: {
				kind: 'update',
				update: {
					is: 'buttons',
					buttons: [{ button: 'stylus', state: 'released' }],
				},
			},
		},
		{
			kind: 'tablet',
			tablet: { kind: 'proximityOut' },
		},
		{
			kind: 'tablet',
			tablet: { kind: 'gesture', gesture: 'double_tap' },
		},
	];

	for (let i = 0; i < validUps.length; i++) {
		const bytes = encodeUp(validUps[i]);
		const decoded = decodeUp(bytes);
		const reencoded = encodeUp(decoded);
		assert(
			bytesEqual(bytes, reencoded),
			`tablet valid[${i}]: round-trip mismatch`
		);
	}

	// Encode-side refusal checks:
	expectRule(
		() =>
			encodeUp({
				kind: 'tablet',
				tablet: {
					kind: 'update',
					update: { is: 'poses', poses: [], buttons: [] },
				},
			}),
		'INVALID_LENGTH',
		'encode empty TabletPoses'
	);

	expectRule(
		() =>
			encodeUp({
				kind: 'tablet',
				tablet: {
					kind: 'update',
					update: { is: 'buttons', buttons: [] },
				},
			}),
		'INVALID_LENGTH',
		'encode empty TabletButtons'
	);

	expectRule(
		() =>
			encodeUp({
				kind: 'tablet',
				tablet: {
					kind: 'update',
					update: {
						is: 'buttons',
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
					kind: 'update',
					update: {
						is: 'poses',
						poses: Array.from({ length: 65 }, () => hoverPose),
						buttons: [],
					},
				},
			}),
		'INVALID_LENGTH',
		'encode >64 tablet poses'
	);

	expectRule(
		() =>
			encodeUp({
				kind: 'tablet',
				tablet: {
					kind: 'proximityIn',
					proximityIn: {
						tool: 'pen',
						pose: { ...contactPose, pressure: 65_536 },
					},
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
					proximityIn: {
						tool: 'pen',
						pose: { ...hoverPose, distance: 65_536 },
					},
				},
			}),
		'OUT_OF_RANGE',
		'encode distance > 65535'
	);

	expectRule(
		() =>
			encodeUp({
				kind: 'tablet',
				tablet: {
					kind: 'proximityIn',
					proximityIn: {
						tool: 'pen',
						pose: { ...hoverPose, tiltX256: 23_041 },
					},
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
					proximityIn: {
						tool: 'pen',
						pose: { ...hoverPose, tiltY256: -23_041 },
					},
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
						pose: { ...hoverPose, rotation256: 92_160 },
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
					proximityIn: {
						tool: 'pen',
						pose: { ...hoverPose, dtUs: 100_001 },
					},
				},
			}),
		'OUT_OF_RANGE',
		'encode dtUs > 100000'
	);

	// Decode-side wire refusal cases:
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
			'missing tablet_update.is oneof on wire',
			toBinary(
				pb.UpSchema,
				create(pb.UpSchema, {
					is: {
						case: 'tablet',
						value: create(pb.TabletFrameSchema, {
							event: { case: 'update', value: create(pb.TabletUpdateSchema) },
						}),
					},
				})
			),
			'MISSING_ONEOF',
		],
		[
			'empty TabletPoses on wire',
			toBinary(
				pb.UpSchema,
				create(pb.UpSchema, {
					is: {
						case: 'tablet',
						value: create(pb.TabletFrameSchema, {
							event: {
								case: 'update',
								value: create(pb.TabletUpdateSchema, {
									is: { case: 'poses', value: create(pb.TabletPosesSchema) },
								}),
							},
						}),
					},
				})
			),
			'INVALID_LENGTH',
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
								case: 'update',
								value: create(pb.TabletUpdateSchema, {
									is: {
										case: 'buttons',
										value: create(pb.TabletButtonsSchema, {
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
	}
}

// ---------------------------------------------------------------------------
// Test 5: Up.deliver (Deliver) round-trips & wire refusals

function testDeliverWire(): void {
	const samplePng = new Uint8Array([
		0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a,
	]);
	const validUps: readonly Up[] = [
		{
			kind: 'deliver',
			deliver: {
				payload: { kind: 'text', text: 'hello world' },
				submit: false,
			},
		},
		{
			kind: 'deliver',
			deliver: {
				payload: { kind: 'text', text: 'line 1\nline 2 — café 🚀' },
				submit: true,
			},
		},
		{
			kind: 'deliver',
			deliver: {
				payload: { kind: 'png', png: samplePng },
				submit: false,
			},
		},
		{
			kind: 'deliver',
			deliver: {
				payload: { kind: 'png', png: samplePng },
				submit: true,
			},
		},
		{
			kind: 'deliver',
			deliver: {
				payload: { kind: 'text', text: 'routed reply' },
				submit: false,
				target: 1n,
			},
		},
		{
			kind: 'deliver',
			deliver: {
				payload: { kind: 'text', text: 'max target reply' },
				submit: true,
				target: 0xffff_ffff_ffff_ffffn,
			},
		},
		{
			kind: 'deliver',
			deliver: {
				payload: { kind: 'png', png: samplePng },
				submit: true,
				target: 0xdead_beef_cafe_baben,
			},
		},
	];

	for (let i = 0; i < validUps.length; i++) {
		const up = validUps[i];
		const bytes = encodeUp(up);
		const decoded = decodeUp(bytes);
		assert(
			decoded.kind === 'deliver' && up.kind === 'deliver',
			`deliver valid[${i}]: expected Up.deliver`
		);
		if (decoded.kind === 'deliver' && up.kind === 'deliver') {
			assert(
				decoded.deliver.submit === up.deliver.submit,
				`deliver valid[${i}]: submit mismatch`
			);
			assert(
				decoded.deliver.target === up.deliver.target,
				`deliver valid[${i}]: target mismatch`
			);
			assert(
				Object.hasOwn(decoded.deliver, 'target') ===
					(up.deliver.target !== undefined),
				`deliver valid[${i}]: unexpected target own property`
			);
			assert(
				decoded.deliver.payload.kind === up.deliver.payload.kind,
				`deliver valid[${i}]: payload kind mismatch`
			);
			if (
				decoded.deliver.payload.kind === 'text' &&
				up.deliver.payload.kind === 'text'
			) {
				assert(
					decoded.deliver.payload.text === up.deliver.payload.text,
					`deliver valid[${i}]: text mismatch`
				);
			} else if (
				decoded.deliver.payload.kind === 'png' &&
				up.deliver.payload.kind === 'png'
			) {
				assert(
					bytesEqual(decoded.deliver.payload.png, up.deliver.payload.png),
					`deliver valid[${i}]: png mismatch`
				);
			}
		}
		assert(
			bytesEqual(bytes, encodeUp(decoded)),
			`deliver valid[${i}]: round-trip mismatch`
		);

		const pageBytes = encodeFromPage({ kind: 'up', up });
		assert(
			bytesEqual(pageBytes, encodeFromPage(decodeFromPage(pageBytes))),
			`deliver valid[${i}]: FromPage round-trip mismatch`
		);
	}

	// Encode-side refusal checks:
	const oversizedUtf8Text = 'é'.repeat(MAX_SELECTION_BYTES / 2 + 1);
	const oversizedPng = new Uint8Array(MAX_SELECTION_BYTES + 1);

	expectRule(
		() =>
			encodeUp({
				kind: 'deliver',
				deliver: { payload: { kind: 'text', text: '' }, submit: false },
			}),
		'INVALID_LENGTH',
		'encode empty Deliver.text'
	);
	expectRule(
		() =>
			encodeUp({
				kind: 'deliver',
				deliver: {
					payload: { kind: 'text', text: oversizedUtf8Text },
					submit: false,
				},
			}),
		'INVALID_LENGTH',
		'encode >16 MiB UTF-8 Deliver.text'
	);
	expectRule(
		() =>
			encodeUp({
				kind: 'deliver',
				deliver: {
					payload: { kind: 'text', text: 'bad\0nul' },
					submit: true,
				},
			}),
		'DELIVER_TEXT_NUL',
		'encode NUL Deliver.text'
	);
	expectRule(
		() =>
			encodeUp({
				kind: 'deliver',
				deliver: {
					payload: { kind: 'png', png: new Uint8Array(0) },
					submit: true,
				},
			}),
		'INVALID_LENGTH',
		'encode empty Deliver.png'
	);
	expectRule(
		() =>
			encodeUp({
				kind: 'deliver',
				deliver: {
					payload: { kind: 'png', png: oversizedPng },
					submit: false,
				},
			}),
		'INVALID_LENGTH',
		'encode >16 MiB Deliver.png'
	);
	expectRule(
		() =>
			encodeUp({
				kind: 'deliver',
				deliver: {
					payload: { kind: 'text', text: 'ok' },
					submit: false,
					target: 0n,
				},
			}),
		'OUT_OF_RANGE',
		'encode Deliver.target == 0n'
	);
	expectRule(
		() =>
			encodeUp({
				kind: 'deliver',
				deliver: {
					payload: { kind: 'text', text: 'ok' },
					submit: false,
					target: -1n,
				},
			}),
		'OUT_OF_RANGE',
		'encode negative Deliver.target'
	);
	expectRule(
		() =>
			encodeUp({
				kind: 'deliver',
				deliver: {
					payload: { kind: 'text', text: 'ok' },
					submit: false,
					target: 0x1_0000_0000_0000_0000n,
				},
			}),
		'OUT_OF_RANGE',
		'encode Deliver.target > max u64'
	);

	// Build raw Up.deliver containing unknown field 99 (varint 1) on Deliver:
	const validDeliverWire = toBinary(
		pb.DeliverSchema,
		create(pb.DeliverSchema, {
			payload: { case: 'text', value: 'ok' },
			submit: false,
		})
	);
	const deliverWithUnknown = new Uint8Array(validDeliverWire.byteLength + 3);
	deliverWithUnknown.set(validDeliverWire, 0);
	// Field 99, wire type 0 (varint): (99 << 3) | 0 = 792 -> varint [0x98, 0x06], value 0x01
	deliverWithUnknown[validDeliverWire.byteLength] = 0x98;
	deliverWithUnknown[validDeliverWire.byteLength + 1] = 0x06;
	deliverWithUnknown[validDeliverWire.byteLength + 2] = 0x01;
	// Up.deliver = field 15, wire type 2 (LEN): (15 << 3) | 2 = 0x7a
	const upDeliverUnknown = new Uint8Array(2 + deliverWithUnknown.byteLength);
	upDeliverUnknown[0] = 0x7a;
	upDeliverUnknown[1] = deliverWithUnknown.byteLength;
	upDeliverUnknown.set(deliverWithUnknown, 2);

	// Decode-side wire refusal checks:
	const badWireCases: readonly [string, Uint8Array, RefusalRule][] = [
		[
			'missing deliver.payload (empty Deliver)',
			toBinary(
				pb.UpSchema,
				create(pb.UpSchema, {
					is: { case: 'deliver', value: create(pb.DeliverSchema) },
				})
			),
			'MISSING_ONEOF',
		],
		[
			'missing deliver.payload (submit set)',
			toBinary(
				pb.UpSchema,
				create(pb.UpSchema, {
					is: {
						case: 'deliver',
						value: create(pb.DeliverSchema, { submit: true }),
					},
				})
			),
			'MISSING_ONEOF',
		],
		[
			'missing deliver.submit (text set)',
			toBinary(
				pb.UpSchema,
				create(pb.UpSchema, {
					is: {
						case: 'deliver',
						value: create(pb.DeliverSchema, {
							payload: { case: 'text', value: 'hello' },
						}),
					},
				})
			),
			'MISSING_REQUIRED',
		],
		[
			'missing deliver.submit (png set)',
			toBinary(
				pb.UpSchema,
				create(pb.UpSchema, {
					is: {
						case: 'deliver',
						value: create(pb.DeliverSchema, {
							payload: { case: 'png', value: samplePng },
						}),
					},
				})
			),
			'MISSING_REQUIRED',
		],
		[
			'empty deliver.text on wire',
			toBinary(
				pb.UpSchema,
				create(pb.UpSchema, {
					is: {
						case: 'deliver',
						value: create(pb.DeliverSchema, {
							payload: { case: 'text', value: '' },
							submit: false,
						}),
					},
				})
			),
			'INVALID_LENGTH',
		],
		[
			'oversized deliver.text on wire',
			toBinary(
				pb.UpSchema,
				create(pb.UpSchema, {
					is: {
						case: 'deliver',
						value: create(pb.DeliverSchema, {
							payload: { case: 'text', value: oversizedUtf8Text },
							submit: false,
						}),
					},
				})
			),
			'INVALID_LENGTH',
		],
		[
			'NUL in deliver.text on wire',
			toBinary(
				pb.UpSchema,
				create(pb.UpSchema, {
					is: {
						case: 'deliver',
						value: create(pb.DeliverSchema, {
							payload: { case: 'text', value: 'hello\0world' },
							submit: true,
						}),
					},
				})
			),
			'DELIVER_TEXT_NUL',
		],
		[
			'empty deliver.png on wire',
			toBinary(
				pb.UpSchema,
				create(pb.UpSchema, {
					is: {
						case: 'deliver',
						value: create(pb.DeliverSchema, {
							payload: { case: 'png', value: new Uint8Array(0) },
							submit: true,
						}),
					},
				})
			),
			'INVALID_LENGTH',
		],
		[
			'oversized deliver.png on wire',
			toBinary(
				pb.UpSchema,
				create(pb.UpSchema, {
					is: {
						case: 'deliver',
						value: create(pb.DeliverSchema, {
							payload: { case: 'png', value: oversizedPng },
							submit: false,
						}),
					},
				})
			),
			'INVALID_LENGTH',
		],
		[
			'deliver.target == 0n on wire (text)',
			toBinary(
				pb.UpSchema,
				create(pb.UpSchema, {
					is: {
						case: 'deliver',
						value: create(pb.DeliverSchema, {
							payload: { case: 'text', value: 'hello' },
							submit: false,
							target: 0n,
						}),
					},
				})
			),
			'OUT_OF_RANGE',
		],
		[
			'deliver.target == 0n on wire (png)',
			toBinary(
				pb.UpSchema,
				create(pb.UpSchema, {
					is: {
						case: 'deliver',
						value: create(pb.DeliverSchema, {
							payload: { case: 'png', value: samplePng },
							submit: true,
							target: 0n,
						}),
					},
				})
			),
			'OUT_OF_RANGE',
		],
		['unknown field on Deliver', upDeliverUnknown, 'UNKNOWN_FIELD'],
	];

	for (const [label, payload, wantRule] of badWireCases) {
		expectRule(() => decodeUp(payload), wantRule, label);
	}
}

// ---------------------------------------------------------------------------
// Test 6: apple/Fixtures/wire.binpb conformance vectors (all 26 RefusalRules)

interface WireCounts {
	total: number;
	valid: number;
	refused: number;
	rulesCovered: number;
}

function testWireFixture(): WireCounts {
	const suite = fromBinary(fpb.WireCasesSchema, readFixture('wire.binpb'), {
		readUnknownFields: true,
	});
	validateFixture(fpb.WireCasesSchema, suite, 'wire.binpb');

	const names = new Set<string>();
	const rulesSeen = new Set<RefusalRule>();
	let valid = 0;
	let refused = 0;

	for (const c of suite.cases) {
		assert(!names.has(c.name), `duplicate case name: ${c.name}`);
		names.add(c.name);

		if (c.input.case === 'message' && c.verdict.case === 'canonical') {
			valid++;
			const { kind, payload } = c.input.value;
			const got = decodeAndReencode(kind, payload);
			assert(bytesEqual(got, c.verdict.value), `${c.name}: canonical mismatch`);
			const again = decodeAndReencode(kind, got);
			assert(bytesEqual(again, got), `${c.name}: not idempotent`);
		} else if (c.input.case === 'message' && c.verdict.case === 'refused') {
			refused++;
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

	assert(valid > 0, `expected > 0 valid cases, got ${valid}`);
	assert(refused > 0, `expected > 0 refused cases, got ${refused}`);
	for (const rule of REFUSAL_RULES) {
		assert(rulesSeen.has(rule), `wire.binpb missing coverage for ${rule}`);
	}

	return {
		total: suite.cases.length,
		valid,
		refused,
		rulesCovered: rulesSeen.size,
	};
}

const keyCount = testKeysFixture();
const av1Count = testAv1Fixture();
testUrlValidationAndOpenTarget();
testFramerAndEncodeValidation();
testTabletWire();
testDeliverWire();
const wireStats = testWireFixture();

console.log(
	`wire: keys=${keyCount}/144, av1=${av1Count}/6, ` +
		`wire=${wireStats.total} (${wireStats.valid} valid + ${wireStats.refused} refused, ` +
		`${wireStats.rulesCovered}/${REFUSAL_RULES.length} rules)`
);
