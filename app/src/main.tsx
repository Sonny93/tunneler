import '@minimalstuff/ui/style.css';
import 'virtual:uno.css';

import { startThemeSync } from '@minimalstuff/ui';
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';

import { App } from '#/app';
import { DaemonGatewayProvider } from '#/daemon/daemon_gateway_provider';
import { createTauriGateway } from '#/daemon/tauri_gateway';
import { LocaleProvider } from '#/i18n/locale_provider';
import { AppUIProvider } from '#/shared/app_ui_provider';

startThemeSync();

const gateway = createTauriGateway();

const rootElement = document.getElementById('root');
if (!rootElement) throw new Error('Root element #root not found');

createRoot(rootElement).render(
	<StrictMode>
		<DaemonGatewayProvider gateway={gateway}>
			<LocaleProvider>
				<AppUIProvider>
					<App />
				</AppUIProvider>
			</LocaleProvider>
		</DaemonGatewayProvider>
	</StrictMode>
);
