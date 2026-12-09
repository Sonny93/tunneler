import { Trans, useLingui } from '@lingui/react/macro';
import { Button, Checkbox, ModalFooter } from '@minimalstuff/ui';
import { useEffect, useRef, useState, type RefObject } from 'react';

import type {
	DevslotConfirmationReasonDto,
	DevslotInstanceRefDto,
} from '#/daemon/protocol';
import { describeInstanceRef } from '#/devslot_link/describe_instance_ref';
import { useActivationDelay } from '#/devslot_link/use_activation_delay';
import {
	useOpenDevslotInstance,
	type OpenPhase,
} from '#/devslot_link/use_open_devslot_instance';
import { useUiStore } from '#/state/ui_store';

type DevslotLinkConfirmContentProps = {
	requestId: number;
	host: string;
	instance: DevslotInstanceRefDto;
	reason: DevslotConfirmationReasonDto;
	/** Attached to "Cancel", the safe default: the modal focuses it when it opens. */
	cancelButtonRef: RefObject<HTMLButtonElement | null>;
};

type FailedPhase = Extract<OpenPhase, { kind: 'failed' }>;

function Failure({ phase }: Readonly<{ phase: FailedPhase }>) {
	return (
		<div role="alert" className="flex flex-col gap-2">
			{phase.summary !== null && <p className="m-0">{phase.summary}</p>}
			<p className="m-0">{phase.leadIn}</p>
			{phase.problems.length > 0 && (
				<ul className="m-0 flex list-disc flex-col gap-1 pl-5">
					{phase.problems.map((problem) => (
						<li key={problem}>{problem}</li>
					))}
				</ul>
			)}
		</div>
	);
}

function Question({
	host,
	instance,
}: Readonly<{ host: string; instance: DevslotInstanceRefDto }>) {
	const { t } = useLingui();

	return (
		<div className="flex flex-col gap-2">
			<p className="m-0">
				{'name' in instance ? (
					<Trans>
						A link asks Tunneler to open the instance{' '}
						<strong>{instance.name}</strong> on the host <strong>{host}</strong>
						.
					</Trans>
				) : (
					<Trans>
						A link asks Tunneler to open the instance whose name ends with{' '}
						<strong>{instance.code}</strong> on the host <strong>{host}</strong>
						. The full name is only known once connected.
					</Trans>
				)}
			</p>
			<p className="m-0">
				<Trans>
					Tunneler will connect to the host over SSH, run{' '}
					<code>ds ls --json</code>, start tunnels for the web ports of the
					instance (temporary, unless your devslot setting saves them) and open
					the application in your browser.
				</Trans>
			</p>
			<p className="m-0">{t`Only continue if you trust where this link comes from.`}</p>
		</div>
	);
}

function ReasonNotice({
	reason,
	host,
}: Readonly<{ reason: DevslotConfirmationReasonDto; host: string }>) {
	const { t } = useLingui();
	if (reason === 'rateLimited') {
		return (
			<p className="m-0">{t`Several links to ${host} arrived in a short time, so this one needs your answer.`}</p>
		);
	}
	if (reason === 'notLoopback') {
		return (
			<p className="m-0">{t`Your tunnels listen beyond this computer, so a link is never opened without asking.`}</p>
		);
	}
	return null;
}

type TrustCheckboxProps = {
	host: string;
	isArmed: boolean;
	isChecked: boolean;
	onChange: (isChecked: boolean) => void;
};

function TrustCheckbox({
	host,
	isArmed,
	isChecked,
	onChange,
}: Readonly<TrustCheckboxProps>) {
	const { t } = useLingui();

	return (
		<Checkbox
			label={t`Open the links to ${host} without asking, wherever they come from`}
			description={t`Any website will then be able to open the instances of this host. You can revoke this in the settings.`}
			checked={isChecked}
			aria-disabled={!isArmed || undefined}
			onChange={(event) => {
				if (isArmed) onChange(event.currentTarget.checked);
			}}
		/>
	);
}

/** The question a valid link asks, its progress and its problems. */
export function DevslotLinkConfirmContent({
	requestId,
	host,
	instance,
	reason,
	cancelButtonRef,
}: Readonly<DevslotLinkConfirmContentProps>) {
	const { t, i18n } = useLingui();
	const instanceLabel = describeInstanceRef(instance, i18n);
	const { phase, open } = useOpenDevslotInstance({
		requestId,
		host,
		instance,
	});
	const isArmed = useActivationDelay();
	const [isTrusting, setIsTrusting] = useState(false);
	const closeButtonRef = useRef<HTMLButtonElement>(null);
	const isRunning = phase.kind === 'running';
	const isFailed = phase.kind === 'failed';
	const close = () => useUiStore.getState().closeDevslotLink(requestId);
	const handleOpen = () => {
		if (isArmed) void open({ trustHost: isTrusting });
	};

	useEffect(() => {
		if (isFailed) closeButtonRef.current?.focus();
	}, [isFailed]);

	return (
		<>
			<div aria-busy={isRunning}>
				<output className="block">
					{isRunning ? t`Opening ${instanceLabel} on ${host}…` : ''}
				</output>
				{phase.kind === 'failed' ? (
					<Failure phase={phase} />
				) : (
					<div className="flex flex-col gap-3">
						<Question host={host} instance={instance} />
						<ReasonNotice reason={reason} host={host} />
						{reason === 'untrusted' && (
							<TrustCheckbox
								host={host}
								isArmed={isArmed}
								isChecked={isTrusting}
								onChange={setIsTrusting}
							/>
						)}
					</div>
				)}
			</div>
			<ModalFooter>
				{isFailed ? (
					<Button ref={closeButtonRef} onClick={close}>
						{t`Close`}
					</Button>
				) : (
					<>
						<Button
							ref={cancelButtonRef}
							variant="outline"
							color="neutral"
							disabled={isRunning}
							onClick={close}
						>
							{t`Cancel`}
						</Button>
						<Button
							loading={isRunning}
							aria-disabled={!isArmed || isRunning || undefined}
							onClick={handleOpen}
						>
							{t`Open`}
						</Button>
					</>
				)}
			</ModalFooter>
		</>
	);
}
