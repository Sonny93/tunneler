import { i18n } from '@lingui/core';
import { describe, expect, it } from 'vitest';

import { getSwitchThemeLabel } from '#/header/switch_theme_label';

describe('getSwitchThemeLabel', () => {
	it.each([
		['system', 'Switch to system theme'],
		['light', 'Switch to light theme'],
		['dark', 'Switch to dark theme'],
	] as const)(
		'should say it switches to the %s theme when it is next',
		(theme, label) => {
			expect(getSwitchThemeLabel(theme, i18n)).toBe(label);
		}
	);
});
