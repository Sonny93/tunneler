import type { I18n } from '@lingui/core';
import { msg, plural } from '@lingui/core/macro';

import { toDaemonCommandError } from '#/daemon/daemon_command_error';
import type { DaemonGateway } from '#/daemon/daemon_gateway';
import { describeDaemonError } from '#/daemon/describe_daemon_error';
import type { DevslotUpResultDto } from '#/daemon/protocol';
import { describeDevslotUp } from '#/devslot_link/describe_devslot_up';
import { pushToast } from '#/shared/toasts/push_toast';

type OutcomeToast = { tone: 'success' | 'warning'; message: string };

function describeOutcome(
	result: Readonly<DevslotUpResultDto>,
	i18n: I18n
): OutcomeToast {
	const { summary, problems, blocker } = describeDevslotUp(result, i18n);
	if (blocker !== null) {
		return { tone: 'warning', message: [blocker, ...problems].join(' ') };
	}
	if (problems.length === 0) return { tone: 'success', message: summary };
	const leadIn = i18n._(msg`Some ports are not up:`);
	return {
		tone: 'warning',
		message: [summary, leadIn, ...problems].join(' '),
	};
}

async function removeCreatedTunnels(
	gateway: DaemonGateway,
	tunnelIds: readonly string[],
	i18n: I18n
): Promise<void> {
	const outcomes = await Promise.allSettled(
		tunnelIds.map((tunnelId) => gateway.deleteTunnel(tunnelId))
	);
	const failures = outcomes.filter(
		(outcome): outcome is PromiseRejectedResult => outcome.status === 'rejected'
	);
	const removedCount = outcomes.length - failures.length;
	pushToast({
		tone: 'info',
		message: i18n._(
			msg`${plural(removedCount, {
				one: '# tunnel removed.',
				other: '# tunnels removed.',
			})}`
		),
	});
	const [firstFailure] = failures;
	if (firstFailure === undefined) return;
	const description = describeDaemonError(
		toDaemonCommandError(firstFailure.reason),
		i18n
	);
	pushToast({
		tone: 'error',
		message: i18n._(msg`A tunnel could not be removed: ${description}`),
	});
}

/**
 * Tells the user what a link opened without asking did. The toast stays until
 * dismissed when it carries the way back: "Stop and remove" deletes only the
 * tunnels this link created, saved or not, ready or not.
 */
export function reportTrustedDevslotOpening({
	result,
	gateway,
	i18n,
}: Readonly<{
	result: DevslotUpResultDto;
	gateway: DaemonGateway;
	i18n: I18n;
}>): void {
	const { tone, message } = describeOutcome(result, i18n);
	const createdTunnelIds = result.createdTunnelIds ?? [];
	if (createdTunnelIds.length === 0) {
		pushToast({ tone, message });
		return;
	}
	const { instance, host } = result;
	pushToast({
		tone,
		message,
		action: {
			label: i18n._(
				msg`Stop and remove the tunnels opened for ${instance} on ${host}`
			),
			onClick: () => void removeCreatedTunnels(gateway, createdTunnelIds, i18n),
		},
		duration: 0,
	});
}
