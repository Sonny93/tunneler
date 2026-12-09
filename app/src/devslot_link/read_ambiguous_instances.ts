import type { DaemonCommandError } from '#/daemon/daemon_command_error';

export type AmbiguousInstances = {
	host: string;
	code: string;
	names: readonly string[];
};

const AMBIGUOUS_CODE = 'devslot_instance_code_ambiguous';

function readField(data: unknown, key: string): unknown {
	if (typeof data !== 'object' || data === null) return undefined;
	return Reflect.get(data, key);
}

function isTextArray(value: unknown): value is string[] {
	return (
		Array.isArray(value) && value.every((item) => typeof item === 'string')
	);
}

/** The instances a short link matched on a host, or null when the error is something else. */
export function readAmbiguousInstances(
	error: Readonly<DaemonCommandError>
): AmbiguousInstances | null {
	if (error.code !== AMBIGUOUS_CODE) return null;
	const host = readField(error.data, 'host');
	const code = readField(error.data, 'code');
	const names = readField(error.data, 'names');
	if (typeof host !== 'string' || typeof code !== 'string') return null;
	if (!isTextArray(names)) return null;
	return { host, code, names };
}
