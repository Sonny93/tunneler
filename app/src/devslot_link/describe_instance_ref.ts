import type { I18n } from '@lingui/core';
import { msg } from '@lingui/core/macro';

import type { DevslotInstanceRefDto } from '#/daemon/protocol';

/**
 * How a sentence names the instance of a link: its name, or, for a short link, the only thing
 * known before the SSH connection (the end of the name). The resolved name replaces it in the result.
 */
export function describeInstanceRef(
	instance: Readonly<DevslotInstanceRefDto>,
	i18n: I18n
): string {
	if ('name' in instance) return instance.name;
	const { code } = instance;
	return i18n._(msg`the instance whose name ends with ${code}`);
}
