import { useLingui } from '@lingui/react/macro';
import { useState } from 'react';

import { toDaemonCommandError } from '#/daemon/daemon_command_error';
import { describeDaemonError } from '#/daemon/describe_daemon_error';
import type {
	DevslotInstanceRefDto,
	DevslotUpResultDto,
} from '#/daemon/protocol';
import { useDaemonGateway } from '#/daemon/use_daemon_gateway';
import { describeDevslotUp } from '#/devslot_link/describe_devslot_up';
import { describeInstanceRef } from '#/devslot_link/describe_instance_ref';
import type { AmbiguousInstances } from '#/devslot_link/read_ambiguous_instances';
import { readAmbiguousInstances } from '#/devslot_link/read_ambiguous_instances';
import { useAnnouncerStore } from '#/shared/announcer/announcer_store';
import { pushToast } from '#/shared/toasts/push_toast';
import { useUiStore } from '#/state/ui_store';

export type OpenPhase =
	| { kind: 'confirm' }
	| { kind: 'running' }
	| {
			kind: 'failed';
			/** Names the problem before the list, so it is never conveyed by position alone. */
			leadIn: string;
			/** What worked, when part of the instance came up. */
			summary: string | null;
			problems: readonly string[];
	  };

type OpenTarget = {
	requestId: number;
	host: string;
	instance: DevslotInstanceRefDto;
};

type UseOpenDevslotInstanceReturn = {
	phase: OpenPhase;
	/** `trustHost` remembers the host first, so its next links open without asking. */
	open: (options: Readonly<{ trustHost: boolean }>) => Promise<void>;
};

/**
 * Runs `devslot.up` for the dialog of request `requestId`. Closing the dialog
 * while the call runs does not cancel it: the outcome then comes as a toast.
 * Problems stay in the dialog while it is open.
 */
export function useOpenDevslotInstance({
	requestId,
	host,
	instance,
}: Readonly<OpenTarget>): UseOpenDevslotInstanceReturn {
	const { t, i18n } = useLingui();
	const instanceLabel = describeInstanceRef(instance, i18n);
	const gateway = useDaemonGateway();
	const [phase, setPhase] = useState<OpenPhase>({ kind: 'confirm' });

	const isDialogOpen = () =>
		useUiStore.getState().devslotLinkRequest?.id === requestId;

	const reportBlocker = ({
		summary,
		problems,
		blocker,
	}: Readonly<{
		summary: string;
		problems: readonly string[];
		blocker: string;
	}>) => {
		if (isDialogOpen()) {
			setPhase({ kind: 'failed', leadIn: blocker, summary, problems });
			return;
		}
		pushToast({
			tone: 'warning',
			message: [blocker, ...problems].join(' '),
		});
	};

	const reportResult = (result: Readonly<DevslotUpResultDto>) => {
		const { summary, problems, blocker } = describeDevslotUp(result, i18n);
		if (blocker !== null) {
			reportBlocker({ summary, problems, blocker });
			return;
		}
		if (problems.length === 0) {
			pushToast({ tone: 'success', message: summary });
			useUiStore.getState().closeDevslotLink(requestId);
			return;
		}
		const leadIn = t`Some ports are not up:`;
		if (isDialogOpen()) {
			setPhase({ kind: 'failed', leadIn, summary, problems });
			return;
		}
		pushToast({
			tone: 'warning',
			message: [summary, leadIn, ...problems].join(' '),
		});
	};

	const reportFailure = (description: string) => {
		if (isDialogOpen()) {
			setPhase({
				kind: 'failed',
				leadIn: t`Couldn't open ${instanceLabel} on ${host}.`,
				summary: null,
				problems: [description],
			});
			return;
		}
		pushToast({
			tone: 'error',
			message: t`Couldn't open ${instanceLabel} on ${host}: ${description}`,
		});
	};

	const reportAmbiguity = ({
		host: ambiguousHost,
		code,
		names,
	}: Readonly<AmbiguousInstances>) => {
		const links = names.map(
			(name) => `tunneler://devslot/${ambiguousHost}/${name}`
		);
		const leadIn = t`Several instances of ${ambiguousHost} end with ${code}. Use the full link of the one you want:`;
		if (isDialogOpen()) {
			setPhase({ kind: 'failed', leadIn, summary: null, problems: links });
			return;
		}
		pushToast({ tone: 'error', message: [leadIn, ...links].join(' ') });
	};

	const reportRejection = (rejection: unknown) => {
		const error = toDaemonCommandError(rejection);
		const ambiguity = readAmbiguousInstances(error);
		if (ambiguity === null) {
			reportFailure(describeDaemonError(error, i18n));
			return;
		}
		reportAmbiguity(ambiguity);
	};

	const trustHost = async () => {
		try {
			await gateway.trustDevslotHost(host);
		} catch (rejection) {
			const description = describeDaemonError(
				toDaemonCommandError(rejection),
				i18n
			);
			pushToast({
				tone: 'error',
				message: t`Couldn't remember ${host} as a trusted host: ${description}`,
			});
		}
	};

	const open = async ({
		trustHost: isTrusting,
	}: Readonly<{ trustHost: boolean }>) => {
		setPhase({ kind: 'running' });
		if (isTrusting) await trustHost();
		useAnnouncerStore
			.getState()
			.announce(t`Opening ${instanceLabel} on ${host}…`, 'polite');
		try {
			reportResult(await gateway.devslotUp(host, instance, true));
		} catch (rejection) {
			reportRejection(rejection);
		}
	};

	return { phase, open };
}
