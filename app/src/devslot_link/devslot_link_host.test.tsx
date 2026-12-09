import { ModalProvider } from '@minimalstuff/ui';
import { act, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { axe } from 'vitest-axe';

import { DaemonCommandError } from '#/daemon/daemon_command_error';
import type { DevslotLinkDto } from '#/daemon/protocol';
import { DevslotLinkHost } from '#/devslot_link/devslot_link_host';
import { useDevslotLinkListener } from '#/devslot_link/use_devslot_link_listener';
import { useDaemonStore } from '#/state/daemon_store';
import { useUiStore } from '#/state/ui_store';
import { buildDevslotUpResult } from '#/testing/factories';
import { createFakeGateway } from '#/testing/fake_gateway';
import { findFilledLiveRegion } from '#/testing/filled_live_region';
import { renderWithGateway } from '#/testing/render_with_gateway';
import { getShownToasts } from '#/testing/shown_toasts';

vi.mock('#/devslot_link/use_activation_delay', () => ({
	useActivationDelay: () => true,
}));

const VALID_LINK: DevslotLinkDto = {
	kind: 'devslotUp',
	host: 'vega',
	instance: { name: 'web-shop-098a' },
};

const SHORT_LINK: DevslotLinkDto = {
	kind: 'devslotUp',
	host: 'vega',
	instance: { code: 'add2' },
};

function Harness() {
	useDevslotLinkListener();
	return <DevslotLinkHost />;
}

function renderHost(gateway = createFakeGateway(), hosts = ['vega']) {
	useDaemonStore.setState({ hosts });
	return renderWithGateway(
		<>
			<ModalProvider />
			<Harness />
		</>,
		gateway
	);
}

const offer = (link: DevslotLinkDto) =>
	act(() => void useUiStore.getState().offerDevslotLink(link));

describe('DevslotLinkHost', () => {
	it('should ask for confirmation without calling the daemon', async () => {
		const { gateway } = renderHost();

		offer(VALID_LINK);

		const dialog = await screen.findByRole('alertdialog', {
			name: 'Open a devslot instance',
		});
		expect(dialog).toHaveTextContent('web-shop-098a');
		expect(dialog).toHaveTextContent('vega');
		expect(screen.getByRole('button', { name: 'Cancel' })).toHaveFocus();
		expect(gateway.devslotUp).not.toHaveBeenCalled();
	});

	it('should open the instance, toast and close when confirmed', async () => {
		const user = userEvent.setup();
		const { gateway } = renderHost();
		offer(VALID_LINK);

		await user.click(await screen.findByRole('button', { name: /^Open/ }));

		await waitFor(() =>
			expect(gateway.devslotUp).toHaveBeenCalledWith(
				'vega',
				{ name: 'web-shop-098a' },
				true
			)
		);
		await waitFor(() =>
			expect(getShownToasts()).toEqual([
				expect.objectContaining({ tone: 'success' }),
			])
		);
		expect(useUiStore.getState().devslotLinkRequest).toBeNull();
	});

	it('should do nothing on Cancel', async () => {
		const user = userEvent.setup();
		const { gateway } = renderHost();
		offer(VALID_LINK);

		await user.click(await screen.findByRole('button', { name: 'Cancel' }));

		await waitFor(() =>
			expect(useUiStore.getState().devslotLinkRequest).toBeNull()
		);
		expect(gateway.devslotUp).not.toHaveBeenCalled();
	});

	it('should do nothing on Escape', async () => {
		const user = userEvent.setup();
		const { gateway } = renderHost();
		offer(VALID_LINK);
		await screen.findByRole('alertdialog');

		await user.keyboard('{Escape}');

		await waitFor(() =>
			expect(useUiStore.getState().devslotLinkRequest).toBeNull()
		);
		expect(gateway.devslotUp).not.toHaveBeenCalled();
	});

	it('should show a busy state while the call runs', async () => {
		const user = userEvent.setup();
		const gateway = createFakeGateway();
		gateway.devslotUp.mockReturnValue(new Promise(() => undefined));
		renderHost(gateway);
		offer(VALID_LINK);

		await user.click(await screen.findByRole('button', { name: /^Open/ }));

		expect(screen.getByRole('button', { name: /^Open/ })).toHaveAttribute(
			'aria-busy',
			'true'
		);
		expect(screen.getByRole('button', { name: 'Cancel' })).toBeDisabled();
		expect(await axe(screen.getByRole('alertdialog'))).toHaveNoViolations();
	});

	it('should toast the outcome when the dialog was closed during the call', async () => {
		const user = userEvent.setup();
		let resolveCall: (
			value: ReturnType<typeof buildDevslotUpResult>
		) => void = () => undefined;
		const gateway = createFakeGateway();
		gateway.devslotUp.mockReturnValue(
			new Promise((resolve) => (resolveCall = resolve))
		);
		renderHost(gateway);
		offer(VALID_LINK);
		await user.click(await screen.findByRole('button', { name: /^Open/ }));

		await user.keyboard('{Escape}');
		await waitFor(() =>
			expect(useUiStore.getState().devslotLinkRequest).toBeNull()
		);
		act(() => resolveCall(buildDevslotUpResult()));

		await waitFor(() => expect(getShownToasts()).toHaveLength(1));
	});

	it('should lead the error with a sentence that names the problem', async () => {
		const user = userEvent.setup();
		const gateway = createFakeGateway();
		gateway.devslotUp.mockRejectedValue(
			new DaemonCommandError('internal', 'x')
		);
		renderHost(gateway);
		offer(VALID_LINK);

		await user.click(await screen.findByRole('button', { name: /^Open/ }));

		expect(await findFilledLiveRegion('alert')).toHaveTextContent(
			"Couldn't open web-shop-098a on vega."
		);
	});

	it('should keep the toast of a closed dialog with problems until dismissed', async () => {
		const user = userEvent.setup();
		let resolveCall: (
			value: ReturnType<typeof buildDevslotUpResult>
		) => void = () => undefined;
		const gateway = createFakeGateway();
		gateway.devslotUp.mockReturnValue(
			new Promise((resolve) => (resolveCall = resolve))
		);
		renderHost(gateway);
		offer(VALID_LINK);
		await user.click(await screen.findByRole('button', { name: /^Open/ }));
		await user.keyboard('{Escape}');
		await waitFor(() =>
			expect(useUiStore.getState().devslotLinkRequest).toBeNull()
		);

		act(() =>
			resolveCall(
				buildDevslotUpResult({ failed: [{ remotePort: 1, message: 'no' }] })
			)
		);

		await waitFor(() =>
			expect(getShownToasts()).toEqual([
				expect.objectContaining({ tone: 'warning' }),
			])
		);
	});

	it('should show an error in the dialog with a Close button', async () => {
		const user = userEvent.setup();
		const gateway = createFakeGateway();
		gateway.devslotUp.mockRejectedValue(
			new DaemonCommandError('devslot_instance_not_found', 'raw', {
				host: 'vega',
				instance: 'web-shop-098a',
			})
		);
		renderHost(gateway);
		offer(VALID_LINK);

		await user.click(await screen.findByRole('button', { name: /^Open/ }));

		expect(await findFilledLiveRegion('alert')).toHaveTextContent(
			'vega does not list the devslot instance web-shop-098a'
		);
		expect(document.activeElement).toHaveTextContent('Close');
		expect(getShownToasts()).toEqual([]);
		expect(await axe(screen.getByRole('alertdialog'))).toHaveNoViolations();
	});

	it('should keep partial failures in the dialog', async () => {
		const user = userEvent.setup();
		const gateway = createFakeGateway();
		gateway.devslotUp.mockResolvedValue(
			buildDevslotUpResult({
				failed: [{ remotePort: 20051, message: 'refused' }],
			})
		);
		renderHost(gateway);
		offer(VALID_LINK);

		await user.click(await screen.findByRole('button', { name: /^Open/ }));

		expect(await findFilledLiveRegion('alert')).toHaveTextContent(
			'Port 20051 could not be started: refused'
		);
		expect(getShownToasts()).toEqual([]);
	});

	it('should keep the dialog open with the server message when the server does not answer', async () => {
		const user = userEvent.setup();
		const gateway = createFakeGateway();
		gateway.devslotUp.mockResolvedValue(
			buildDevslotUpResult({ opened: undefined, appNotAnswering: true })
		);
		renderHost(gateway);
		offer(VALID_LINK);

		await user.click(await screen.findByRole('button', { name: /^Open/ }));

		const alert = await findFilledLiveRegion('alert');
		expect(alert).toHaveTextContent(
			'The server of the instance web-shop-098a is not running. Run "ds up" in its folder.'
		);
		expect(alert).not.toHaveTextContent('No web address');
		expect(alert.querySelector('ul')).toBeNull();
		expect(document.activeElement).toHaveTextContent('Close');
		expect(getShownToasts()).toEqual([]);
		expect(await axe(screen.getByRole('alertdialog'))).toHaveNoViolations();
	});

	it('should toast a warning when the server does not answer and the dialog was closed', async () => {
		const user = userEvent.setup();
		let resolveCall: (
			value: ReturnType<typeof buildDevslotUpResult>
		) => void = () => undefined;
		const gateway = createFakeGateway();
		gateway.devslotUp.mockReturnValue(
			new Promise((resolve) => (resolveCall = resolve))
		);
		renderHost(gateway);
		offer(VALID_LINK);
		await user.click(await screen.findByRole('button', { name: /^Open/ }));
		await user.keyboard('{Escape}');
		await waitFor(() =>
			expect(useUiStore.getState().devslotLinkRequest).toBeNull()
		);

		act(() =>
			resolveCall(
				buildDevslotUpResult({ opened: undefined, appNotAnswering: true })
			)
		);

		await waitFor(() =>
			expect(getShownToasts()).toEqual([
				expect.objectContaining({
					tone: 'warning',
					message: expect.stringContaining('is not running'),
				}),
			])
		);
	});

	it('should explain an invalid link with only a Close button', async () => {
		renderHost();

		offer({ kind: 'invalid' });

		const dialog = await screen.findByRole('alertdialog', {
			name: 'This link cannot be opened',
		});
		expect(dialog).toHaveTextContent('not a valid Tunneler devslot link');
		expect(
			screen.queryByRole('button', { name: /^Open/ })
		).not.toBeInTheDocument();
		expect(await axe(dialog)).toHaveNoViolations();
	});

	it('should name an unknown alias without offering to open', async () => {
		const { gateway } = renderHost(createFakeGateway(), ['nova']);

		offer(VALID_LINK);

		const dialog = await screen.findByRole('alertdialog');
		expect(dialog).toHaveTextContent(
			'The host vega is not in your SSH configuration'
		);
		expect(
			screen.queryByRole('button', { name: /^Open/ })
		).not.toBeInTheDocument();
		expect(gateway.devslotUp).not.toHaveBeenCalled();
		expect(await axe(dialog)).toHaveNoViolations();
	});

	it('should name the host and the end of the name for a short link, then open it by code', async () => {
		const user = userEvent.setup();
		const { gateway } = renderHost();

		offer(SHORT_LINK);

		const dialog = await screen.findByRole('alertdialog', {
			name: 'Open a devslot instance',
		});
		expect(dialog).toHaveTextContent('whose name ends with add2');
		expect(dialog).toHaveTextContent('vega');
		expect(gateway.devslotUp).not.toHaveBeenCalled();
		expect(await axe(dialog)).toHaveNoViolations();

		await user.click(await screen.findByRole('button', { name: /^Open/ }));

		await waitFor(() =>
			expect(gateway.devslotUp).toHaveBeenCalledWith(
				'vega',
				{ code: 'add2' },
				true
			)
		);
	});

	it('should show the resolved full name in the result of a short link', async () => {
		const user = userEvent.setup();
		const gateway = createFakeGateway();
		gateway.devslotUp.mockResolvedValue(
			buildDevslotUpResult({
				instance: 'web-shop-add2',
				failed: [{ remotePort: 20051, message: 'refused' }],
			})
		);
		renderHost(gateway);
		offer(SHORT_LINK);

		await user.click(await screen.findByRole('button', { name: /^Open/ }));

		expect(await findFilledLiveRegion('alert')).toHaveTextContent(
			'web-shop-add2 on vega'
		);
	});

	it('should say that no instance ends with the code', async () => {
		const user = userEvent.setup();
		const gateway = createFakeGateway();
		gateway.devslotUp.mockRejectedValue(
			new DaemonCommandError('devslot_instance_not_found', 'raw', {
				host: 'vega',
				code: 'add2',
			})
		);
		renderHost(gateway);
		offer(SHORT_LINK);

		await user.click(await screen.findByRole('button', { name: /^Open/ }));

		expect(await findFilledLiveRegion('alert')).toHaveTextContent(
			'vega lists no devslot instance whose name ends with add2. Check the link'
		);
		expect(await axe(screen.getByRole('alertdialog'))).toHaveNoViolations();
	});

	it('should name the instances when several end with the code', async () => {
		const user = userEvent.setup();
		const gateway = createFakeGateway();
		gateway.devslotUp.mockRejectedValue(
			new DaemonCommandError('devslot_instance_code_ambiguous', 'raw', {
				host: 'vega',
				code: 'add2',
				names: ['web-shop-add2', 'docs-add2'],
			})
		);
		renderHost(gateway);
		offer(SHORT_LINK);

		await user.click(await screen.findByRole('button', { name: /^Open/ }));

		const alert = await findFilledLiveRegion('alert');
		expect(alert).toHaveTextContent(
			'Several instances of vega end with add2. Use the full link of the one you want:'
		);
		expect(
			within(alert)
				.getAllByRole('listitem')
				.map((item) => item.textContent)
		).toEqual([
			'tunneler://devslot/vega/web-shop-add2',
			'tunneler://devslot/vega/docs-add2',
		]);
		expect(getShownToasts()).toEqual([]);
		expect(await axe(screen.getByRole('alertdialog'))).toHaveNoViolations();
	});

	it('should have no axe violations on the confirmation', async () => {
		renderHost();
		offer(VALID_LINK);

		expect(
			await axe(await screen.findByRole('alertdialog'))
		).toHaveNoViolations();
	});
});

describe('useDevslotLinkListener', () => {
	it('should toast an error when the launch link cannot be read', async () => {
		const gateway = createFakeGateway();
		gateway.takeLaunchLink.mockRejectedValue(
			new DaemonCommandError('internal', 'x')
		);
		renderHost(gateway);

		await waitFor(() =>
			expect(getShownToasts()).toEqual([
				expect.objectContaining({ tone: 'error' }),
			])
		);
	});

	it('should take the launch link once', async () => {
		const gateway = createFakeGateway();
		gateway.takeLaunchLink.mockResolvedValueOnce(VALID_LINK);
		renderHost(gateway);

		expect(await screen.findByRole('alertdialog')).toBeInTheDocument();
		expect(gateway.takeLaunchLink).toHaveBeenCalled();
	});

	it('should open the dialog of a relayed link', async () => {
		const gateway = createFakeGateway();
		renderHost(gateway);
		await waitFor(() => expect(gateway.onEvent).toHaveBeenCalled());

		act(() =>
			gateway.emit({ event: 'show.requested', data: { link: VALID_LINK } })
		);

		expect(await screen.findByRole('alertdialog')).toBeInTheDocument();
	});

	it('should ignore a show request without a link', async () => {
		const gateway = createFakeGateway();
		renderHost(gateway);
		await waitFor(() => expect(gateway.onEvent).toHaveBeenCalled());

		act(() => gateway.emit({ event: 'show.requested', data: {} }));

		expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument();
	});

	it('should ignore a second link with a toast while a dialog is shown', async () => {
		const gateway = createFakeGateway();
		renderHost(gateway);
		await waitFor(() => expect(gateway.onEvent).toHaveBeenCalled());
		act(() =>
			gateway.emit({ event: 'show.requested', data: { link: VALID_LINK } })
		);
		await screen.findByRole('alertdialog');

		act(() =>
			gateway.emit({
				event: 'show.requested',
				data: { link: { ...VALID_LINK, instance: { name: 'other-1' } } },
			})
		);

		await waitFor(() =>
			expect(getShownToasts()).toEqual([
				expect.objectContaining({
					message: 'A Tunneler link is already waiting for your answer',
				}),
			])
		);
		expect(screen.getByRole('alertdialog')).toHaveTextContent('web-shop-098a');
	});
});

describe('trusted hosts', () => {
	it('should open a trusted host at once with one toast that can undo it', async () => {
		const gateway = createFakeGateway();
		gateway.openDevslotLink.mockResolvedValue({
			kind: 'opened',
			result: buildDevslotUpResult({ createdTunnelIds: ['t-1', 't-2'] }),
		});
		renderHost(gateway);
		await waitFor(() => expect(gateway.onEvent).toHaveBeenCalled());

		act(() =>
			gateway.emit({ event: 'show.requested', data: { link: VALID_LINK } })
		);

		await waitFor(() => expect(getShownToasts()).toHaveLength(1));
		expect(screen.queryByRole('alertdialog')).not.toBeInTheDocument();
		expect(gateway.devslotUp).not.toHaveBeenCalled();
		expect(getShownToasts()[0]?.action?.label).toBe(
			'Stop and remove the tunnels opened for web-shop-098a on vega'
		);
	});

	it('should delete only the tunnels the link created when the toast action runs', async () => {
		const gateway = createFakeGateway();
		gateway.openDevslotLink.mockResolvedValue({
			kind: 'opened',
			result: buildDevslotUpResult({ createdTunnelIds: ['t-1', 't-2'] }),
		});
		renderHost(gateway);
		await waitFor(() => expect(gateway.onEvent).toHaveBeenCalled());
		act(() =>
			gateway.emit({ event: 'show.requested', data: { link: VALID_LINK } })
		);
		await waitFor(() => expect(getShownToasts()).toHaveLength(1));

		getShownToasts()[0]?.action?.onClick();

		await waitFor(() =>
			expect(gateway.deleteTunnel.mock.calls).toEqual([['t-1'], ['t-2']])
		);
	});

	it.each(['rateLimited', 'notLoopback'] as const)(
		'should show the dialog without the trust checkbox when the reason is %s',
		async (reason) => {
			const gateway = createFakeGateway();
			gateway.openDevslotLink.mockResolvedValue({
				kind: 'needsConfirmation',
				reason,
			});
			renderHost(gateway);
			await waitFor(() => expect(gateway.onEvent).toHaveBeenCalled());

			act(() =>
				gateway.emit({ event: 'show.requested', data: { link: VALID_LINK } })
			);

			await screen.findByRole('alertdialog');
			expect(screen.queryByRole('checkbox')).not.toBeInTheDocument();
		}
	);

	it('should trust the host before opening when the box is checked', async () => {
		const user = userEvent.setup();
		const { gateway } = renderHost();
		offer(VALID_LINK);
		const checkbox = await screen.findByRole('checkbox', {
			name: /Open the links to vega without asking/,
		});
		expect(checkbox).not.toBeChecked();

		await user.click(checkbox);
		await user.click(screen.getByRole('button', { name: /^Open/ }));

		await waitFor(() => expect(gateway.devslotUp).toHaveBeenCalled());
		expect(gateway.trustDevslotHost).toHaveBeenCalledWith('vega');
	});

	it('should not trust the host when the box stays unchecked', async () => {
		const user = userEvent.setup();
		const { gateway } = renderHost();
		offer(VALID_LINK);

		await user.click(await screen.findByRole('button', { name: /^Open/ }));

		await waitFor(() => expect(gateway.devslotUp).toHaveBeenCalled());
		expect(gateway.trustDevslotHost).not.toHaveBeenCalled();
	});

	it('should have no accessibility violation with the checkbox', async () => {
		const { container } = renderHost();
		offer(VALID_LINK);
		await screen.findByRole('checkbox');

		expect(await axe(document.body)).toHaveNoViolations();
		expect(container).toBeDefined();
	});
});
