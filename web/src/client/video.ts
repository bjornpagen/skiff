// Video track presentation and Fit-based layout of #surface.

import { computeFit, type Fit, type Size } from './fit.ts';

export interface VideoPresenter {
	readonly track: WritableStream<VideoFrame>;
	layout(desk: Size | undefined): Fit | undefined;
	setActive(active: boolean): void;
}

export function createVideo(
	surface: HTMLElement,
	onFit: (fit: Fit | undefined) => void
): VideoPresenter {
	const gen = new MediaStreamTrackGenerator({ kind: 'video' });
	const video = document.createElement('video');
	video.className = 'stream inactive';
	video.muted = true;
	video.autoplay = true;
	video.playsInline = true;
	video.disablePictureInPicture = true;
	video.srcObject = new MediaStream([gen]);
	surface.appendChild(video);

	function ensurePlaying(): void {
		if (!document.hidden && video.paused) {
			video.play().catch((err: unknown) => console.warn('[skiff] video:', err));
		}
	}

	video.addEventListener('pause', ensurePlaying);
	document.addEventListener('visibilitychange', ensurePlaying);
	ensurePlaying();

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

	function setActive(active: boolean): void {
		video.classList.toggle('inactive', !active);
		if (active) ensurePlaying();
	}

	return { track: gen.writable, layout, setActive };
}
