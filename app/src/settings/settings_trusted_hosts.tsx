import { useLingui } from '@lingui/react/macro';
import { Button } from '@minimalstuff/ui';
import { useEffect, useRef } from 'react';

import { useUntrustDevslotHost } from '#/settings/use_untrust_devslot_host';
import { useDaemonStore } from '#/state/daemon_store';

/**
 * The hosts whose devslot links open without asking. Removing one acts at
 * once, outside the settings form: a revoked host must never come back from a
 * form that was open before.
 */
export function SettingsTrustedHosts() {
	const { t } = useLingui();
	const hosts = useDaemonStore((state) => state.devslotTrustedHosts);
	const untrust = useUntrustDevslotHost();
	const listRef = useRef<HTMLUListElement>(null);
	const emptyRef = useRef<HTMLParagraphElement>(null);
	const isFocusingEmptyStateRef = useRef(false);

	useEffect(() => {
		if (hosts.length > 0 || !isFocusingEmptyStateRef.current) return;
		isFocusingEmptyStateRef.current = false;
		emptyRef.current?.focus();
	}, [hosts]);

	const handleRemove = async (host: string) => {
		const buttons = [...(listRef.current?.querySelectorAll('button') ?? [])];
		const index = hosts.indexOf(host);
		isFocusingEmptyStateRef.current = hosts.length === 1;
		const wasRemoved = await untrust(host);
		if (!wasRemoved) {
			isFocusingEmptyStateRef.current = false;
			return;
		}
		const next = buttons[index + 1] ?? buttons[index - 1];
		if (next instanceof HTMLElement) next.focus();
	};

	return (
		<fieldset className="m-0 flex flex-col gap-2 border-0 p-0">
			<legend className="mb-2 text-sm font-semibold">
				{t`Hosts that open links without asking`}
			</legend>
			{hosts.length === 0 ? (
				<p ref={emptyRef} tabIndex={-1} className="m-0 text-sm">
					{t`No host is trusted: every devslot link asks first.`}
				</p>
			) : (
				<ul ref={listRef} className="m-0 flex list-none flex-col gap-2 p-0">
					{hosts.map((host) => (
						<li key={host} className="flex items-center gap-3">
							<span>{host}</span>
							<Button
								type="button"
								variant="outline"
								color="neutral"
								onClick={() => void handleRemove(host)}
							>
								{t`Remove ${host}`}
							</Button>
						</li>
					))}
				</ul>
			)}
		</fieldset>
	);
}
