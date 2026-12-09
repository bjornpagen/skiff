// Public protobuf wire boundary for proto/voxl.proto.
// No generated *_pb types are exported outside web/src/wire/.

export {
	CAPABILITY_LEN,
	MAX_MESSAGE,
	MAX_SELECTION_BYTES,
	ProtocolError,
	REFUSAL_RULES,
	SCHEMA_DIGEST,
	SCHEMA_DIGEST_LEN,
	type RefusalRule,
} from './errors.ts';

export {
	KEY_USAGES,
	domCodeOfKey,
	hidOfKey,
	keyFromDomCode,
	keyFromHid,
	type KeyUsage,
} from './keys.ts';

export {
	AUDIO_CHANNELS,
	AUDIO_SAMPLES,
	AUDIO_WISHES,
	BUTTONS,
	BUTTON_STATES,
	CODINGS,
	KEY_STATES,
	LOCKS,
	MIC_WISHES,
	SCROLL_PHASES,
	TOLD_VALUES,
	type Answer,
	type AudioChannels,
	type AudioPacket,
	type AudioSamples,
	type AudioStatus,
	type AudioWish,
	type Button,
	type ButtonChange,
	type ButtonState,
	type Coding,
	type Cursor,
	type CursorImage,
	type DisplayWish,
	type Down,
	type Ended,
	type Frame,
	type FromPage,
	type Holds,
	type Key,
	type KeyState,
	type KeyboardEnter,
	type LaneOpening,
	type Lock,
	type MicWish,
	type Open,
	type Opening,
	type Point,
	type PointerFrame,
	type RelayEnded,
	type Representation,
	type Scroll,
	type ScrollPhase,
	type Selection,
	type TextCommit,
	type TextDelete,
	type ToPage,
	type Told,
	type Took,
	type Up,
	type Watch,
} from './types.ts';

export {
	Framer,
	decodeFramed,
	encodeVarint,
	frameBytes,
	unframeExact,
	type DecodedFrame,
} from './framing.ts';

export { parseRfc3986Uri, validateLinkUrl, type ParsedUri } from './uri.ts';

export {
	decodeAnswer,
	decodeDown,
	decodeFrame,
	decodeFromPage,
	decodeLaneOpening,
	decodeOpening,
	decodeToPage,
	decodeUp,
} from './decode.ts';

export {
	encodeAnswer,
	encodeDown,
	encodeFrame,
	encodeFromPage,
	encodeLaneOpening,
	encodeOpening,
	encodeToPage,
	encodeUp,
} from './encode.ts';
