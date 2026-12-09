import { useLingui } from '@lingui/react/macro';

import { toDaemonCommandError } from '#/daemon/daemon_command_error';
import { describeDaemonError } from '#/daemon/describe_daemon_error';
import { useDaemonGateway } from '#/daemon/use_daemon_gateway';
import { useAnnouncerStore } from '#/shared/announcer/announcer_store';
import { pushToast } from '#/shared/toasts/push_toast';
import { useDaemonStore } from '#/state/daemon_store';

type UseUntrustDevslotHostReturn = (host: string) => Promise<boolean>;

/**
 * Revokes the trust in a host right away. Resolves to whether it worked; the
 * list in the store follows at once, the daemon's reload event confirms it.
 */
export function useUntrustDevslotHost(): UseUntrustDevslotHostReturn {
	const { t, i18n } = useLingui();
	const gateway = useDaemonGateway();

	return async (host) => {
		try {
			await gateway.untrustDevslotHost(host);
		} catch (rejection) {
			const description = describeDaemonError(
				toDaemonCommandError(rejection),
				i18n
			);
			pushToast({
				tone: 'error',
				message: t`Couldn't remove ${host}: ${description}`,
			});
			return false;
		}
		useDaemonStore.setState((state) => ({
			devslotTrustedHosts: state.devslotTrustedHosts.filter(
				(trusted) => trusted !== host
			),
		}));
		useAnnouncerStore
			.getState()
			.announce(t`${host} removed from the trusted hosts.`, 'polite');
		return true;
	};
}
