import type { I18n, MessageDescriptor } from '@lingui/core';
import { msg } from '@lingui/core/macro';
import type { Theme } from '@minimalstuff/ui';

const SWITCH_THEME_LABELS: Readonly<Record<Theme, MessageDescriptor>> = {
	system: msg`Switch to system theme`,
	light: msg`Switch to light theme`,
	dark: msg`Switch to dark theme`,
};

export function getSwitchThemeLabel(nextTheme: Theme, i18n: I18n): string {
	return i18n._(SWITCH_THEME_LABELS[nextTheme]);
}
