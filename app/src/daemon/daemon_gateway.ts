import type {
	ConfigExportResultDto,
	ConfigImportPlanDto,
	ConfigImportReportDto,
	EventMessage,
	ExportToFileResultDto,
	ImportConflictDto,
	ImportRouteDto,
	PickedImportFileDto,
	HostKeyDecisionDto,
	ImportPreviewDto,
	DeleteTagResultDto,
	DevslotDiscoveryDto,
	DevslotInstanceRefDto,
	DevslotLinkDto,
	DevslotOpenLinkResultDto,
	DevslotResyncResultDto,
	DevslotResyncTunnelDto,
	DevslotUpResultDto,
	DocumentationPageDto,
	AvailableOpenerDto,
	OpenerSpecDto,
	ForgetSecretsResultDto,
	LogEntryDto,
	OpenTunnelResultDto,
	RememberDto,
	ResolvedHostDto,
	SettingsDto,
	SoundEventDto,
	StandbySoundDto,
	SnapshotDto,
	TargetHealthDto,
	TunnelDefinitionDto,
	TunnelDto,
	TemporaryTunnelSpecDto,
	TunnelSpecDto,
	UpdateOfferDto,
	UpdateProgressDto,
	X11ProbeDto,
} from '#/daemon/protocol';
import type { Locale } from '#/i18n/supported_locales';

export type Unsubscribe = () => void;

/** A secret, the answers of a keyboard-interactive round, or `null` when the user cancelled. */
export type CredentialAnswer = string | readonly string[] | null;

export type DaemonGateway = {
	/** Ensures the daemon runs (spawns it if needed) and connects; idempotent. */
	connect(): Promise<void>;
	snapshot(): Promise<SnapshotDto>;
	listHosts(): Promise<readonly string[]>;
	createTunnel(spec: TunnelSpecDto): Promise<TunnelDto>;
	updateTunnel(definition: TunnelDefinitionDto): Promise<TunnelDto>;
	/** Starts a tunnel that lives only in the daemon: never saved, removed when stopped. */
	startTemporaryTunnel(spec: TemporaryTunnelSpecDto): Promise<TunnelDto>;
	/** Saves a temporary tunnel; it keeps running. */
	persistTunnel(id: string): Promise<void>;
	/** Tries the target of a running local or remote tunnel once, and resolves to its health. */
	checkTarget(id: string): Promise<TargetHealthDto>;
	/** Asks the daemon to play a standby sound now, at `volume` percent or at the saved volume. */
	previewSound(
		sound: StandbySoundDto,
		event: SoundEventDto,
		volume?: number
	): Promise<void>;
	deleteTunnel(id: string): Promise<void>;
	startTunnel(id: string): Promise<void>;
	stopTunnel(id: string): Promise<void>;
	restartTunnel(id: string): Promise<void>;
	startTag(tag: string): Promise<void>;
	stopTag(tag: string): Promise<void>;
	/** Sends a tunnel woken from standby back to standby; its open connections are closed. */
	standbyTunnel(id: string): Promise<void>;
	/** Sends every awake tunnel of the tag back to standby. */
	standbyTag(tag: string): Promise<void>;
	/** Sends every awake tunnel back to standby. */
	standbyAll(): Promise<void>;
	/** Renames a tag in every tunnel and in the launch tags; resolves to the number of tunnels that carried it. */
	renameTag(from: string, to: string): Promise<number>;
	/** Removes a tag from every tunnel and from the launch tags, keeping the tunnels. */
	deleteTag(tag: string): Promise<DeleteTagResultDto>;
	startX11(host: string): Promise<void>;
	stopX11(host: string): Promise<void>;
	/** Checks whether an X server answers on the local display used for `host`. */
	probeX11(host: string): Promise<X11ProbeDto>;
	/** Starts the installed X server found by `probeX11`. */
	startX11Server(host: string): Promise<void>;
	launchX11(host: string, name: string): Promise<void>;
	tunnelLogs(id: string): Promise<readonly LogEntryDto[]>;
	resolveHost(host: string): Promise<ResolvedHostDto>;
	importSshConfig(): Promise<ImportPreviewDto>;
	importScript(text: string): Promise<ImportPreviewDto>;
	/** Checks routes (host included) against the saved tunnels and against each other; one conflict or `null` per route, in order. */
	classifyImports(
		candidates: readonly ImportRouteDto[]
	): Promise<readonly (ImportConflictDto | null)[]>;
	/** Writes the saved tunnels matching any host or tag filter (all of them without filters) as an export file. */
	exportConfig(
		hosts: readonly string[],
		tags: readonly string[]
	): Promise<ConfigExportResultDto>;
	/** Asks where to save the export with the native dialog and writes it; the webview never names a path. */
	exportToFile(
		contents: string,
		suggestedFileName: string
	): Promise<ExportToFileResultDto>;
	/** Asks for a file with the native dialog and reads it; `null` when cancelled, `invalid_import_file` (`tooLarge`) above the cap. */
	pickImportFile(): Promise<PickedImportFileDto | null>;
	/** Plans what importing the file would do, without writing anything. */
	previewConfigImport(
		contents: string,
		hostMap: Readonly<Record<string, string>>
	): Promise<ConfigImportPlanDto>;
	/** Plans the file again and adds the requested entries that are still importable. */
	applyConfigImport(
		contents: string,
		hostMap: Readonly<Record<string, string>>,
		indexes: readonly number[]
	): Promise<ConfigImportReportDto>;
	/** Runs `ds ls --json` on the host and analyses the instances against the tunnels of that host. */
	discoverDevslot(host: string): Promise<DevslotDiscoveryDto>;
	/** Removes the stale devslot tunnels the last discovery returned; a tunnel that changed since is skipped. */
	resyncDevslot(
		host: string,
		tunnels: readonly DevslotResyncTunnelDto[]
	): Promise<DevslotResyncResultDto>;
	/** Starts the tunnels of the web ports of one devslot instance and, when `open` is set, has the daemon open the application in the browser. */
	devslotUp(
		host: string,
		instance: DevslotInstanceRefDto,
		open: boolean
	): Promise<DevslotUpResultDto>;
	/** Opens the instance of a link when its host is trusted and the limit allows it; otherwise answers why the user must confirm. Nothing leaves this computer in that case. */
	openDevslotLink(
		host: string,
		instance: DevslotInstanceRefDto
	): Promise<DevslotOpenLinkResultDto>;
	/** Opens the links to this host without asking from now on. */
	trustDevslotHost(host: string): Promise<void>;
	/** Asks again before opening the links to this host. */
	untrustDevslotHost(host: string): Promise<void>;
	/** The link the app was started with, once: the next call resolves to `null`. */
	takeLaunchLink(): Promise<DevslotLinkDto | null>;
	/** The daemon builds the URL, starts a stopped tunnel and waits until it is ready, then opens it with `opener` (`browser` or an id) or the default action. */
	openTunnel(id: string, opener?: string): Promise<OpenTunnelResultDto>;
	adoptExternal(id: string): Promise<readonly string[]>;
	killExternal(pid: number): Promise<void>;
	ignoreExternal(pid: number): Promise<void>;
	/** Replaces the settings and the openers added by the user in one write; resolves to every available opener afterwards. */
	updateSettings(
		settings: SettingsDto,
		openers: readonly OpenerSpecDto[]
	): Promise<readonly AvailableOpenerDto[]>;
	respondCredential(
		promptId: string,
		answer: CredentialAnswer,
		remember?: RememberDto
	): Promise<void>;
	forgetSecrets(): Promise<ForgetSecretsResultDto>;
	/** Shows the configuration file in the file manager; the path comes from the daemon. */
	revealConfig(): Promise<void>;
	/** Looks for a newer version once; a failed check is logged by the native side and resolves to `null`. */
	checkForUpdate(): Promise<UpdateOfferDto | null>;
	/** Downloads the pending update, stops the daemon and runs the installer; the native side exits the app on success. */
	installUpdate(
		onProgress: (progress: UpdateProgressDto) => void
	): Promise<void>;
	/** Opens the release page of the pending update in the browser. */
	openReleasePage(): Promise<void>;
	/** Opens a page of the documentation site, in this language, in the browser. */
	openDocumentation(page: DocumentationPageDto, locale: Locale): Promise<void>;
	respondHostKey(promptId: string, decision: HostKeyDecisionDto): Promise<void>;
	/** On success the native side exits the app. */
	quit(force: boolean): Promise<void>;
	onEvent(listener: (event: EventMessage) => void): Promise<Unsubscribe>;
	onDisconnected(listener: (message: string) => void): Promise<Unsubscribe>;
};
