// Minimal stub for buf/validate/validate_pb.js used by build.rs via esbuild --alias
// so production worker.js omits the 83 KB protovalidate descriptor (hand-written
// validators in web/src/wire/validate.ts enforce all rules at runtime, while
// web/src/wire.test.ts still tests against the full @bufbuild/protovalidate oracle).

import { fileDesc } from '@bufbuild/protobuf/codegenv2';

export const file_buf_validate_validate = /*@__PURE__*/ fileDesc(
	'ChtidWYvdmFsaWRhdGUvdmFsaWRhdGUucHJvdG8='
);
