import { toast, type ToastAction } from '@minimalstuff/ui';

export type ToastTone = 'info' | 'success' | 'warning' | 'error';

export type ToastDraft = {
	tone: ToastTone;
	message: string;
	/** Runs on click, then the toast closes. */
	action?: ToastAction;
	/** Milliseconds before it closes by itself; `0` keeps it until dismissed. */
	duration?: number;
};

export function pushToast({
	tone,
	message,
	action,
	duration,
}: Readonly<ToastDraft>): void {
	if (action === undefined && duration === undefined) {
		toast[tone](message);
		return;
	}
	toast[tone](message, { action, duration });
}
