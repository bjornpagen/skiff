// Binary WebSocket transport for the page <-> relay protobuf wire (FromPage / ToPage).

import { decodeToPage } from '../wire/decode.ts';
import { encodeFromPage } from '../wire/encode.ts';
import { ProtocolError, type RefusalRule } from '../wire/errors.ts';
import type { FromPage, ToPage } from '../wire/types.ts';

export interface SocketCallbacks {
	readonly onMessage: (at: number, msg: ToPage) => void;
	readonly onWireError: (rule: RefusalRule, detail: string) => void;
	readonly onClose: () => void;
}

export class RelaySocket {
	readonly #ws: WebSocket;
	readonly #cb: SocketCallbacks;
	#closed = false;

	constructor(url: string, now: () => number, cb: SocketCallbacks) {
		const ws = new WebSocket(url);
		ws.binaryType = 'arraybuffer';
		this.#ws = ws;
		this.#cb = cb;

		ws.addEventListener('message', (e: MessageEvent<unknown>) => {
			if (this.#closed) return;
			const at = now();
			if (!(e.data instanceof ArrayBuffer)) {
				cb.onWireError('WIRE_DECODE', 'relay sent non-binary WebSocket frame');
				return;
			}
			try {
				const msg = decodeToPage(new Uint8Array(e.data));
				cb.onMessage(at, msg);
			} catch (err) {
				if (err instanceof ProtocolError) {
					cb.onWireError(err.rule, err.detail);
				} else {
					cb.onWireError('WIRE_DECODE', String(err));
				}
			}
		});

		ws.addEventListener('close', () => {
			if (this.#closed) return;
			this.#closed = true;
			cb.onClose();
		});
	}

	send(msg: FromPage): void {
		if (this.#closed || this.#ws.readyState !== WebSocket.OPEN) return;
		let bytes: Uint8Array<ArrayBuffer>;
		try {
			bytes = encodeFromPage(msg);
		} catch (err) {
			this.#closed = true;
			try {
				this.#ws.close();
			} catch {
				// Ignore secondary close errors.
			}
			if (err instanceof ProtocolError) {
				this.#cb.onWireError(err.rule, err.detail);
			} else {
				this.#cb.onWireError('WIRE_DECODE', String(err));
			}
			return;
		}
		try {
			this.#ws.send(bytes);
		} catch {
			this.#closed = true;
			try {
				this.#ws.close();
			} catch {
				// Ignore secondary close errors.
			}
			this.#cb.onClose();
		}
	}

	close(): void {
		if (this.#closed) return;
		this.#closed = true;
		try {
			this.#ws.close();
		} catch {
			// Ignore close errors on already-closing sockets.
		}
	}
}
