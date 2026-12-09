import { useLingui } from '@lingui/react/macro';
import { useEffect } from 'react';

import { toDaemonCommandError } from '#/daemon/daemon_command_error';
import { describeDaemonError } from '#/daemon/describe_daemon_error';
import type {
	DevslotConfirmationReasonDto,
	DevslotLinkDto,
	EventMessage,
} from '#/daemon/protocol';
import { useDaemonGateway } from '#/daemon/use_daemon_gateway';
import { describeInstanceRef } from '#/devslot_link/describe_instance_ref';
import { reportTrustedDevslotOpening } from '#/devslot_link/report_trusted_devslot_opening';
import { useAnnouncerStore } from '#/shared/announcer/announcer_store';
import { pushToast } from '#/shared/toasts/push_toast';
import { useUiStore } from '#/state/ui_store';

const UNKNOWN_HOST_CODE = 'not_found';

/**
 * Hands every link to the daemon first: a host the user trusts opens at once
 * (the daemon decides, and tells the user in a toast), anything else opens the
 * dialog with the reason. Opens the dialog of the `tunneler://` link the app was started with (taken
 * once) and of every link another UI relays through `show.requested`. A link
 * that arrives while a dialog is shown is dropped and the user is told: the
 * dialog under their cursor never changes.
 */
export function useDevslotLinkListener(): void {
	const { t, i18n } = useLingui();
	const gateway = useDaemonGateway();

	useEffect(() => {
		const offer = (
			link: DevslotLinkDto,
			reason?: DevslotConfirmationReasonDto
		) => {
			if (useUiStore.getState().offerDevslotLink(link, reason)) return;
			pushToast({
				tone: 'info',
				message: t`A Tunneler link is already waiting for your answer`,
			});
		};
		const handleLink = async (link: DevslotLinkDto) => {
			if (link.kind === 'invalid') {
				offer(link);
				return;
			}
			const { host, instance } = link;
			const instanceLabel = describeInstanceRef(instance, i18n);
			useAnnouncerStore
				.getState()
				.announce(t`Checking the link to ${host}…`, 'polite');
			try {
				const answer = await gateway.openDevslotLink(host, instance);
				if (answer.kind === 'needsConfirmation') {
					offer(link, answer.reason);
					return;
				}
				reportTrustedDevslotOpening({ result: answer.result, gateway, i18n });
			} catch (rejection) {
				const error = toDaemonCommandError(rejection);
				if (error.code === UNKNOWN_HOST_CODE) {
					offer(link);
					return;
				}
				const description = describeDaemonError(error, i18n);
				pushToast({
					tone: 'error',
					message: t`Couldn't open ${instanceLabel} on ${host}: ${description}`,
				});
			}
		};
		const handleEvent = (event: EventMessage) => {
			if (event.event !== 'show.requested' || event.data.link === undefined) {
				return;
			}
			void handleLink(event.data.link);
		};

		const subscription = gateway.onEvent(handleEvent);
		gateway
			.takeLaunchLink()
			.then((link) => {
				if (link !== null) void handleLink(link);
			})
			.catch((rejection: unknown) => {
				const description = describeDaemonError(
					toDaemonCommandError(rejection),
					i18n
				);
				pushToast({
					tone: 'error',
					message: t`Couldn't read the link this app was started with: ${description}`,
				});
			});

		return () => {
			void subscription.then((unsubscribe) => unsubscribe());
		};
	}, [gateway, i18n, t]);
}
