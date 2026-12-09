// Minimal Node built-in declarations for standalone `node web/src/*.test.ts` checks.

declare module 'node:fs' {
	export function readFileSync(path: string | URL): Uint8Array;
}

declare module 'node:url' {
	export function fileURLToPath(url: string | URL): string;
}
