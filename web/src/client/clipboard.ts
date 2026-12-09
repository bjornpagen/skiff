// Browser clipboard integration for canonical bare-MIME Selection messages.
// Supports text/plain, text/html, and image/png (converting other pasted images via OffscreenCanvas).

import type { Representation, Selection } from '../wire/index.ts';
import { buildSelection, selectionsEqual } from './clipboard-codec.ts';

const WEB_WRITABLE_MIMES = new Set(['text/plain', 'text/html', 'image/png']);

async function fileToPngBytes(file: File): Promise<Uint8Array> {
	if (file.type === 'image/png') {
		return new Uint8Array(await file.arrayBuffer());
	}
	const bmp = await createImageBitmap(file);
	try {
		const canvas = new OffscreenCanvas(bmp.width, bmp.height);
		const ctx = canvas.getContext('2d');
		if (ctx === null)
			throw new Error('voxl: OffscreenCanvas without 2D context');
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
				console.warn('[voxl] image paste conversion failed', err);
			}
		}
	}

	return buildSelection(candidates);
}

export interface ClipboardController {
	flush(): void;
	onRemote(selection: Selection): void;
	noteLocal(selection: Selection): void;
}

export function createClipboard(): ClipboardController {
	let last: Selection | undefined = undefined;
	let pending: Selection | undefined = undefined;

	async function write(selection: Selection): Promise<void> {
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
			if (pending === selection) pending = undefined;
			return;
		}

		try {
			if (count === 1 && plainText !== undefined) {
				await navigator.clipboard.writeText(plainText);
			} else {
				await navigator.clipboard.write([new ClipboardItem(items)]);
			}
			if (pending === selection) pending = undefined;
		} catch (err) {
			// Browsers refuse clipboard writes without document focus; retry on next focus/gesture.
			if (!(err instanceof DOMException && err.name === 'NotAllowedError')) {
				console.warn('[voxl] clipboard write failed', err);
				if (pending === selection) pending = undefined;
			}
		}
	}

	function flush(): void {
		if (pending === undefined) return;
		void write(pending);
	}

	window.addEventListener('focus', flush);

	return {
		flush,
		onRemote(selection: Selection) {
			if (selectionsEqual(selection, last)) return;
			last = selection;
			pending = selection;
			flush();
		},
		noteLocal(selection: Selection) {
			last = selection;
		},
	};
}
