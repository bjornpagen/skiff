// Video track presentation and Fit-based layout of #surface.

import { computeFit, type Fit, type Size } from './fit.ts';

export interface VideoPresenter {
	readonly track: WritableStream<VideoFrame>;
	layout(desk: Size | undefined): Fit | undefined;
}

export function createVideo(
	surface: HTMLElement,
	onFit: (fit: Fit | undefined) => void
): VideoPresenter {
	const gen = new MediaStreamTrackGenerator({ kind: 'video' });
	const video = document.createElement('video');
	video.className = 'stream';
	video.muted = true;
	video.autoplay = true;
	video.playsInline = true;
	video.disablePictureInPicture = true;
	video.srcObject = new MediaStream([gen]);
	surface.appendChild(video);
	video.play().catch((err: unknown) => console.warn('[voxl] video:', err));

	function layout(desk: Size | undefined): Fit | undefined {
		if (desk === undefined) {
			onFit(undefined);
			return undefined;
		}
		const fit = computeFit(
			desk,
			{ width: window.innerWidth, height: window.innerHeight },
			window.devicePixelRatio
		);
		if (fit !== undefined) {
			surface.style.width = `${fit.surface.width}px`;
			surface.style.height = `${fit.surface.height}px`;
		}
		onFit(fit);
		return fit;
	}

	return { track: gen.writable, layout };
}
