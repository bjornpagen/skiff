// Protocol error codes and wire boundary constants matching proto/skiff.proto
// and skiff.fixtures.RefusalRule.

export { SCHEMA_DIGEST } from '../gen/digest.ts';

/** Maximum wire message or framed payload size in bytes (64 MiB). */
export const MAX_MESSAGE = 64 * 1024 * 1024;

/** Maximum combined payload bytes across all representations in a Selection (16 MiB). */
export const MAX_SELECTION_BYTES = 16 * 1024 * 1024;

/** Capability byte length (256 bits). */
export const CAPABILITY_LEN = 32;

/** SHA-256 schema digest byte length. */
export const SCHEMA_DIGEST_LEN = 32;

/** All 28 wire refusal rules, 1-to-1 with skiff.fixtures.RefusalRule. */
export const REFUSAL_RULES = [
	'TRUNCATED',
	'OVERLONG_VARINT',
	'OVER_MAX_MESSAGE',
	'WIRE_DECODE',
	'UNKNOWN_FIELD',
	'MISSING_ONEOF',
	'MISSING_REQUIRED',
	'OUT_OF_RANGE',
	'INVALID_LENGTH',
	'INVALID_PATTERN',
	'DUPLICATE_ITEM',
	'CURSOR_PIXELS',
	'CURSOR_HOT',
	'SELECTION_UNIQUE',
	'SELECTION_TOO_LARGE',
	'REPRESENTATION_TEXT',
	'LINK_SCHEME',
	'LINK_URI',
	'LINK_WITHOUT_HOST',
	'POINTER_EMPTY',
	'POINTER_BUTTONS_UNIQUE',
	'CONTINUOUS_SCROLL_EMPTY',
	'DISCRETE_SCROLL_EMPTY',
	'TEXT_COMMIT_NUL',
	'TEXT_DELETE_EMPTY',
	'AUDIO_SAMPLES',
	'TABLET_MOTION_EMPTY',
	'TABLET_BUTTONS_UNIQUE',
] as const;

export type RefusalRule = (typeof REFUSAL_RULES)[number];

/** Thrown when wire bytes or domain inputs violate the protobuf boundary contract. */
export class ProtocolError extends Error {
	readonly rule: RefusalRule;
	readonly detail: string;

	constructor(rule: RefusalRule, detail: string) {
		super(`${rule}: ${detail}`);
		this.name = 'ProtocolError';
		this.rule = rule;
		this.detail = detail;
	}
}
