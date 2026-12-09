import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeEach, describe, expect, it } from 'vitest';
import { axe } from 'vitest-axe';

import { DaemonCommandError } from '#/daemon/daemon_command_error';
import { SettingsTrustedHosts } from '#/settings/settings_trusted_hosts';
import { useDaemonStore } from '#/state/daemon_store';
import { createFakeGateway } from '#/testing/fake_gateway';
import { renderWithGateway } from '#/testing/render_with_gateway';
import { getShownToasts } from '#/testing/shown_toasts';

describe('SettingsTrustedHosts', () => {
	beforeEach(() => {
		useDaemonStore.setState({ devslotTrustedHosts: ['nova', 'vega'] });
	});

	it('should name the host in each Remove button', () => {
		renderWithGateway(<SettingsTrustedHosts />);

		expect(
			screen.getAllByRole('button').map((button) => button.textContent)
		).toEqual(['Remove nova', 'Remove vega']);
	});

	it('should revoke the host at once and move focus to the next button', async () => {
		const { gateway } = renderWithGateway(<SettingsTrustedHosts />);

		await userEvent.click(screen.getByRole('button', { name: 'Remove nova' }));

		await waitFor(() =>
			expect(screen.getByRole('button', { name: 'Remove vega' })).toHaveFocus()
		);
		expect(gateway.untrustDevslotHost).toHaveBeenCalledWith('nova');
		expect(screen.queryByText('nova')).not.toBeInTheDocument();
	});

	it('should move focus to the empty message when the last host goes', async () => {
		useDaemonStore.setState({ devslotTrustedHosts: ['nova'] });
		renderWithGateway(<SettingsTrustedHosts />);

		await userEvent.click(screen.getByRole('button', { name: 'Remove nova' }));

		await waitFor(() =>
			expect(
				screen.getByText('No host is trusted: every devslot link asks first.')
			).toHaveFocus()
		);
	});

	it('should keep the host and toast when the daemon refuses', async () => {
		const gateway = createFakeGateway();
		gateway.untrustDevslotHost.mockRejectedValue(
			new DaemonCommandError('internal', 'disk full')
		);
		renderWithGateway(<SettingsTrustedHosts />, gateway);

		await userEvent.click(screen.getByRole('button', { name: 'Remove nova' }));

		await waitFor(() => expect(getShownToasts()).toHaveLength(1));
		expect(screen.getByText('nova')).toBeInTheDocument();
	});

	it('should show an explicit empty state', () => {
		useDaemonStore.setState({ devslotTrustedHosts: [] });
		renderWithGateway(<SettingsTrustedHosts />);

		expect(
			screen.getByText('No host is trusted: every devslot link asks first.')
		).toBeInTheDocument();
	});

	it('should have no accessibility violation', async () => {
		const { container } = renderWithGateway(<SettingsTrustedHosts />);

		expect(await axe(container)).toHaveNoViolations();
	});
});
