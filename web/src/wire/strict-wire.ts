// Strict binary wire pre-validation and explicit presence helpers for @bufbuild/protobuf.

import {
	fromBinary,
	isFieldSet,
	ScalarType,
	type DescField,
	type DescMessage,
	type Message,
	type MessageShape,
} from '@bufbuild/protobuf';
import { BinaryReader, WireType } from '@bufbuild/protobuf/wire';
import { MAX_MESSAGE, ProtocolError } from './errors.ts';

const RECURSION_LIMIT = 100;
const FIELD_MAPS = new WeakMap<DescMessage, Map<number, DescField>>();

function fieldsByNumber(schema: DescMessage): Map<number, DescField> {
	let map = FIELD_MAPS.get(schema);
	if (map === undefined) {
		map = new Map<number, DescField>();
		for (const field of schema.fields) {
			map.set(field.number, field);
		}
		FIELD_MAPS.set(schema, map);
	}
	return map;
}

function scalarWireType(scalar: ScalarType): WireType {
	switch (scalar) {
		case ScalarType.DOUBLE:
		case ScalarType.FIXED64:
		case ScalarType.SFIXED64:
			return WireType.Bit64;
		case ScalarType.FLOAT:
		case ScalarType.FIXED32:
		case ScalarType.SFIXED32:
			return WireType.Bit32;
		case ScalarType.STRING:
		case ScalarType.BYTES:
			return WireType.LengthDelimited;
		case ScalarType.INT32:
		case ScalarType.INT64:
		case ScalarType.UINT32:
		case ScalarType.UINT64:
		case ScalarType.SINT32:
		case ScalarType.SINT64:
		case ScalarType.BOOL:
			return WireType.Varint;
	}
}

function skipWireValue(reader: BinaryReader, wireType: WireType): void {
	switch (wireType) {
		case WireType.Varint:
			reader.uint64();
			return;
		case WireType.Bit64:
			reader.fixed64();
			return;
		case WireType.LengthDelimited:
			reader.bytes();
			return;
		case WireType.Bit32:
			reader.fixed32();
			return;
		case WireType.StartGroup:
		case WireType.EndGroup:
			throw new ProtocolError('WIRE_DECODE', 'unsupported group wire type');
	}
}

function validateWireRecords(
	schema: DescMessage,
	bytes: Uint8Array,
	depth: number
): void {
	if (depth > RECURSION_LIMIT) {
		throw new ProtocolError('WIRE_DECODE', 'recursion limit exceeded');
	}
	const reader = new BinaryReader(bytes);
	const byNo = fieldsByNumber(schema);
	while (reader.pos < reader.len) {
		let fieldNo: number;
		let wireType: WireType;
		try {
			[fieldNo, wireType] = reader.tag();
		} catch (err) {
			throw new ProtocolError(
				'WIRE_DECODE',
				err instanceof Error ? err.message : String(err)
			);
		}
		const field = byNo.get(fieldNo);
		if (field === undefined) {
			try {
				reader.skip(wireType, fieldNo, RECURSION_LIMIT - depth);
			} catch (err) {
				throw new ProtocolError(
					'WIRE_DECODE',
					err instanceof Error ? err.message : String(err)
				);
			}
			throw new ProtocolError(
				'UNKNOWN_FIELD',
				`unknown field ${fieldNo} on ${schema.typeName}`
			);
		}
		try {
			validateFieldWireValue(field, wireType, reader, depth);
		} catch (err) {
			if (err instanceof ProtocolError) {
				throw err;
			}
			throw new ProtocolError(
				'WIRE_DECODE',
				err instanceof Error ? err.message : String(err)
			);
		}
	}
}

function validateFieldWireValue(
	field: DescField,
	wireType: WireType,
	reader: BinaryReader,
	depth: number
): void {
	switch (field.fieldKind) {
		case 'scalar': {
			const expected = scalarWireType(field.scalar);
			if (wireType !== expected) {
				throw new ProtocolError(
					'WIRE_DECODE',
					`wire type mismatch on ${field.name}`
				);
			}
			skipWireValue(reader, wireType);
			return;
		}
		case 'enum': {
			if (wireType !== WireType.Varint) {
				throw new ProtocolError(
					'WIRE_DECODE',
					`wire type mismatch on ${field.name}`
				);
			}
			reader.uint64();
			return;
		}
		case 'message': {
			if (wireType !== WireType.LengthDelimited) {
				throw new ProtocolError(
					'WIRE_DECODE',
					`wire type mismatch on ${field.name}`
				);
			}
			const sub = reader.bytes();
			validateWireRecords(field.message, sub, depth + 1);
			return;
		}
		case 'list': {
			if (field.listKind === 'message') {
				if (wireType !== WireType.LengthDelimited) {
					throw new ProtocolError(
						'WIRE_DECODE',
						`wire type mismatch on ${field.name}`
					);
				}
				const sub = reader.bytes();
				validateWireRecords(field.message, sub, depth + 1);
				return;
			}
			const elemWire =
				field.listKind === 'enum'
					? WireType.Varint
					: scalarWireType(field.scalar);
			const packable = elemWire !== WireType.LengthDelimited;
			if (packable && wireType === WireType.LengthDelimited) {
				const packed = reader.bytes();
				const sub = new BinaryReader(packed);
				while (sub.pos < sub.len) {
					skipWireValue(sub, elemWire);
				}
				return;
			}
			if (wireType !== elemWire) {
				throw new ProtocolError(
					'WIRE_DECODE',
					`wire type mismatch on ${field.name}`
				);
			}
			skipWireValue(reader, wireType);
			return;
		}
		case 'map': {
			if (wireType !== WireType.LengthDelimited) {
				throw new ProtocolError(
					'WIRE_DECODE',
					`wire type mismatch on ${field.name}`
				);
			}
			reader.bytes();
		}
	}
}

/** Decodes raw protobuf bytes strictly: checks MAX_MESSAGE, wire types, tags, and UTF-8. */
export function decodeProto<Desc extends DescMessage>(
	schema: Desc,
	bytes: Uint8Array
): MessageShape<Desc> {
	if (bytes.byteLength > MAX_MESSAGE) {
		throw new ProtocolError(
			'OVER_MAX_MESSAGE',
			`message length ${bytes.byteLength} exceeds max ${MAX_MESSAGE}`
		);
	}
	validateWireRecords(schema, bytes, 0);
	try {
		return fromBinary(schema, bytes, { readUnknownFields: true });
	} catch (err) {
		throw new ProtocolError(
			'WIRE_DECODE',
			err instanceof Error ? err.message : String(err)
		);
	}
}

/** Rejects any message carrying unknown fields or unknown closed-enum tags. */
export function checkUnknown(msg: Message): void {
	if (msg.$unknown !== undefined && msg.$unknown.length > 0) {
		throw new ProtocolError('UNKNOWN_FIELD', msg.$typeName);
	}
}

/** Asserts an explicit-presence field was present on the wire. */
export function requireField(
	schema: DescMessage,
	msg: Message,
	localName: string,
	label: string
): void {
	if (
		!Object.hasOwn(schema.field, localName) ||
		!isFieldSet(msg, schema.field[localName])
	) {
		throw new ProtocolError('MISSING_REQUIRED', label);
	}
}

/** Returns whether an explicit-presence field was present on the wire. */
export function hasField(
	schema: DescMessage,
	msg: Message,
	localName: string
): boolean {
	return (
		Object.hasOwn(schema.field, localName) &&
		isFieldSet(msg, schema.field[localName])
	);
}
