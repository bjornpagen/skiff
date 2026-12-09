// Binary WebSocket transport for the page <-> relay protobuf wire (FromPage / ToPage).

import {
	ProtocolError,
	decodeToPage,
	encodeFromPage,
	type FromPage,
	type RefusalRule,
	type ToPage,
} from '../wire/index.ts';

export interface SocketCallbacks {
	readonly onMessage: (at: number, msg: ToPage) => void;
	readonly onWireError: (rule: RefusalRule, detail: string) => void;
	readonly onClose: () => void;
}

export class RelaySocket {
	readonly #ws: WebSocket;
	#closed = false;

	constructor(url: string, now: () => number, cb: SocketCallbacks) {
		const ws = new WebSocket(url);
		ws.binaryType = 'arraybuffer';
		this.#ws = ws;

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
		this.#ws.send(encodeFromPage(msg));
	}

	close(): void {
		if (this.#closed) return;
		this.#closed = true;
		this.#ws.close();
	}
}
