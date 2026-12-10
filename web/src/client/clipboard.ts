// Browser clipboard integration for canonical bare-MIME Selection messages.
// Supports text/plain, text/html, and image/png (converting other pasted images via OffscreenCanvas).

import { MAX_SELECTION_BYTES } from '../wire/errors.ts';
import type { Representation, Selection } from '../wire/types.ts';
import { buildSelection, selectionsEqual } from './clipboard-codec.ts';

const WEB_WRITABLE_MIMES = new Set(['text/plain', 'text/html', 'image/png']);
const MAX_IMAGE_DIM = 8192;

async function fileToPngBytes(file: File): Promise<Uint8Array> {
	if (file.type === 'image/png') {
		if (file.size > MAX_SELECTION_BYTES) {
			throw new Error(
				`skiff: pasted PNG (${file.size} bytes) exceeds ${MAX_SELECTION_BYTES} bytes`
			);
		}
		return new Uint8Array(await file.arrayBuffer());
	}
	const bmp = await createImageBitmap(file);
	try {
		if (bmp.width > MAX_IMAGE_DIM || bmp.height > MAX_IMAGE_DIM) {
			throw new Error(
				`skiff: pasted image ${bmp.width}x${bmp.height} exceeds ${MAX_IMAGE_DIM}x${MAX_IMAGE_DIM}`
			);
		}
		const canvas = new OffscreenCanvas(bmp.width, bmp.height);
		const ctx = canvas.getContext('2d');
		if (ctx === null) {
			throw new Error('skiff: OffscreenCanvas without 2D context');
		}
		ctx.drawImage(bmp, 0, 0);
		const blob = await canvas.convertToBlob({ type: 'image/png' });
		return new Uint8Array(await blob.arrayBuffer());
	} finally {
		bmp.close();
	}
}

/** Reads a browser paste event's DataTransfer into a canonical <= 16 MiB Selection. */
export async function readPasteSelection(
	dt: DataTransfer
): Promise<Selection | undefined> {
	const candidates: Representation[] = [];

	const plain = dt.getData('text/plain');
	if (plain.length > 0) {
		candidates.push({ kind: 'text', mime: 'text/plain', text: plain });
	}
	const html = dt.getData('text/html');
	if (html.length > 0) {
		candidates.push({ kind: 'text', mime: 'text/html', text: html });
	}

	const imageItem = [...dt.items].find(
		(item) => item.kind === 'file' && item.type.startsWith('image/')
	);
	if (imageItem !== undefined) {
		const file = imageItem.getAsFile();
		if (file !== null) {
			try {
				const png = await fileToPngBytes(file);
				candidates.push({ kind: 'bytes', mime: 'image/png', data: png });
			} catch (err) {
				console.warn('[skiff] image paste conversion failed', err);
			}
		}
	}

	return buildSelection(candidates);
}

export interface ClipboardController {
	flush(): void;
	onRemote(selection: Selection): void;
	noteLocal(selection: Selection): void;
	onClosed(): void;
}

type WriteTrigger = 'remote' | 'focus' | 'gesture';
type RetryMode = 'none' | 'focusOrGesture' | 'gestureOnly';

export function createClipboard(): ClipboardController {
	let last: Selection | undefined = undefined;
	let pending: Selection | undefined = undefined;
	let inFlight = false;
	let retryMode: RetryMode = 'none';

	async function runWrite(trigger: WriteTrigger): Promise<void> {
		if (inFlight || pending === undefined) return;
		const selection = pending;
		inFlight = true;
		try {
			const items: Record<string, Blob> = {};
			let plainText: string | undefined = undefined;
			let count = 0;

			for (const rep of selection.representations) {
				if (!WEB_WRITABLE_MIMES.has(rep.mime)) continue;
				if (rep.kind === 'text') {
					if (rep.mime === 'text/plain') plainText = rep.text;
					items[rep.mime] = new Blob([rep.text], { type: rep.mime });
					count++;
				} else {
					items[rep.mime] = new Blob([new Uint8Array(rep.data)], {
						type: rep.mime,
					});
					count++;
				}
			}

			if (count === 0) {
				if (pending === selection) {
					pending = undefined;
					retryMode = 'none';
				}
				return;
			}

			try {
				if (count === 1 && plainText !== undefined) {
					await navigator.clipboard.writeText(plainText);
				} else {
					await navigator.clipboard.write([new ClipboardItem(items)]);
				}
				if (pending === selection) {
					pending = undefined;
					retryMode = 'none';
				}
			} catch (err) {
				if (err instanceof DOMException && err.name === 'NotAllowedError') {
					if (pending === selection) {
						// If a gesture-triggered write was denied, permission is blocked: drop pending
						// so subsequent keystrokes never allocate multi-MiB Blobs in a tight loop.
						if (trigger === 'gesture') {
							pending = undefined;
							retryMode = 'none';
						} else if (trigger === 'focus') {
							retryMode = 'gestureOnly';
						} else {
							retryMode = document.hasFocus()
								? 'gestureOnly'
								: 'focusOrGesture';
						}
					}
				} else {
					console.warn('[skiff] clipboard write failed', err);
					if (pending === selection) {
						pending = undefined;
						retryMode = 'none';
					}
				}
			}
		} finally {
			inFlight = false;
			if (pending !== undefined && pending !== selection) {
				void runWrite('remote');
			}
		}
	}

	function flush(): void {
		if (retryMode === 'none' || pending === undefined || inFlight) return;
		retryMode = 'none';
		void runWrite('gesture');
	}

	window.addEventListener('focus', () => {
		if (retryMode !== 'focusOrGesture' || pending === undefined || inFlight) {
			return;
		}
		retryMode = 'none';
		void runWrite('focus');
	});

	return {
		flush,
		onRemote(selection: Selection) {
			if (selectionsEqual(selection, last)) return;
			last = selection;
			pending = selection;
			retryMode = 'none';
			void runWrite('remote');
		},
		noteLocal(selection: Selection) {
			last = selection;
		},
		onClosed() {
			last = undefined;
			pending = undefined;
			retryMode = 'none';
		},
	};
}
