// Desktop 48 kHz Opus audio playback controller.
// Sets up the AudioContext + AudioWorklet + direct worker MessageChannel, syncs StreamWish
// with browser autoplay unlock and the toolbar speaker toggle, and reflects AudioStatus.

import {
	AUDIO_SAMPLE_RATE,
	type PlayerControlMsg,
	type PlayerOptions,
} from '../audio-format.ts';
import type { AudioStatus, StreamWish } from '../wire/types.ts';
import { button, type ClientHost } from './app.ts';

type PlayerState =
	| { readonly s: 'idle' }
	| { readonly s: 'starting' }
	| {
			readonly s: 'ready';
			readonly ac: AudioContext;
			readonly node: AudioWorkletNode;
	  }
	| { readonly s: 'unavailable'; readonly detail: string };

export interface AudioController {
	/** Attempts to unlock playback (safe to call on load and on every user gesture). */
	unlock(): void;
	/** Reflects daemon Down.audioStatus in the toolbar. */
	onStatus(status: AudioStatus): void;
	/** Resets remote status on session end while preserving the user's mute preference. */
	onClosed(): void;
	/** Current effective StreamWish to send on initial worker init. */
	initialWish(): StreamWish;
}

export function createAudio(host: ClientHost): AudioController {
	const btn = button('audio-btn');
	let player: PlayerState = { s: 'idle' };
	let desired: StreamWish = 'on';
	let sentWish: StreamWish = 'off';
	let remoteStatus: AudioStatus = { kind: 'off' };

	function resetWorklet(): void {
		if (player.s !== 'ready') return;
		const msg: PlayerControlMsg = { t: 'reset' };
		player.node.port.postMessage(msg, []);
	}

	function syncWish(): void {
		const effective: StreamWish =
			desired === 'on' && player.s === 'ready' && player.ac.state === 'running'
				? 'on'
				: 'off';
		if (effective === sentWish) return;
		sentWish = effective;
		host.post({ t: 'audio', wish: effective }, []);
	}

	function renderButton(): void {
		const suspended =
			desired === 'on' && player.s === 'ready' && player.ac.state !== 'running';
		const on = desired === 'on' && !suspended;
		btn.classList.toggle('on', on);
		btn.setAttribute('aria-pressed', String(on));

		if (player.s === 'unavailable') {
			btn.classList.add('err');
			btn.title = player.detail;
			return;
		}
		if (remoteStatus.kind === 'unavailable') {
			btn.classList.add('err');
			btn.title = `Desktop audio unavailable: ${remoteStatus.detail}`;
			return;
		}
		btn.classList.remove('err');
		if (suspended) {
			btn.title = 'Click to enable desktop audio';
		} else if (!on) {
			btn.title = 'Unmute desktop audio';
		} else {
			btn.title = 'Mute desktop audio';
		}
	}

	async function resumeContext(ac: AudioContext): Promise<void> {
		try {
			await ac.resume();
		} catch (err) {
			console.warn('[skiff] audio resume failed', err);
		}
		syncWish();
		renderButton();
	}

	async function suspendContext(ac: AudioContext): Promise<void> {
		try {
			await ac.suspend();
		} catch (err) {
			console.warn('[skiff] audio suspend failed', err);
		}
		syncWish();
		renderButton();
	}

	async function startPlayer(): Promise<void> {
		player = { s: 'starting' };
		const ac = new AudioContext({
			latencyHint: 'interactive',
			sampleRate: AUDIO_SAMPLE_RATE,
		});
		try {
			await ac.audioWorklet.addModule('audio.js');
		} catch (err) {
			ac.close().catch(() => {});
			player = {
				s: 'unavailable',
				detail: `Desktop audio worklet unavailable: ${String(err)}`,
			};
			syncWish();
			renderButton();
			return;
		}

		const baseLatency =
			Number.isFinite(ac.baseLatency) && ac.baseLatency > 0
				? ac.baseLatency
				: 0;
		const options: PlayerOptions = {
			deviceFrames: Math.round(baseLatency * ac.sampleRate),
		};
		const node = new AudioWorkletNode(ac, 'pcm-player', {
			outputChannelCount: [2],
			processorOptions: options,
		});
		node.connect(ac.destination);
		const ch = new MessageChannel();
		const portMsg: PlayerControlMsg = { t: 'port', port: ch.port2 };
		node.port.postMessage(portMsg, [ch.port2]);
		host.post({ t: 'audioPort', port: ch.port1 }, [ch.port1]);

		ac.addEventListener('statechange', () => {
			syncWish();
			renderButton();
		});

		player = { s: 'ready', ac, node };
		if (desired === 'on' && ac.state !== 'running') {
			await resumeContext(ac);
		} else if (desired === 'off' && ac.state === 'running') {
			resetWorklet();
			await suspendContext(ac);
		} else {
			syncWish();
			renderButton();
		}
	}

	function unlock(): void {
		if (desired !== 'on') return;
		switch (player.s) {
			case 'idle':
				void startPlayer();
				return;
			case 'ready':
				if (player.ac.state !== 'running') void resumeContext(player.ac);
				else syncWish();
				return;
			case 'starting':
			case 'unavailable':
				return;
		}
	}

	btn.addEventListener('click', () => {
		if (
			desired === 'on' &&
			player.s === 'ready' &&
			player.ac.state !== 'running'
		) {
			unlock();
			return;
		}
		desired = desired === 'on' ? 'off' : 'on';
		if (desired === 'on') {
			unlock();
		} else {
			resetWorklet();
			if (player.s === 'ready' && player.ac.state === 'running') {
				void suspendContext(player.ac);
			}
		}
		syncWish();
		renderButton();
	});

	renderButton();

	return {
		unlock,
		onStatus(status: AudioStatus) {
			remoteStatus = status;
			renderButton();
		},
		onClosed() {
			remoteStatus = { kind: 'off' };
			resetWorklet();
			renderButton();
		},
		initialWish() {
			return sentWish;
		},
	};
}
