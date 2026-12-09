use std::sync::Arc;

use async_trait::async_trait;
use engine::{
    BROWSER_OPENER_ID, DevslotAppCheck, DevslotUp, Engine, EngineError, HostConfigError,
    HostConfigResolver, MAX_STANDBY_VOLUME, MIN_STANDBY_VOLUME, OpenPlan, StoreError, TunnelId,
    X11Error, preview_script, preview_ssh_config,
};
use ipc::protocol::{
    AdoptResult, CheckTargetResult, DaemonPathsResult, DeleteTagResult, DevslotLinkDto,
    DevslotResyncParams, DevslotUpParams, ForgetSecretsResult, HostsResult, IpcError, LogsResult,
    OpenTunnelParams, OpenTunnelResult, OpenersResult, PreviewSoundParams, ProcessParams,
    QuitParams, RenameTagResult, Request, ResponsePayload, SettingsUpdateParams, TagParams,
    TagRenameParams, TunnelIdParams, UiClaimResult, X11HostParams, X11LaunchParams,
};
use ipc::{ConnectionId, ConnectionInfo, RequestHandler};
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use super::config_transfer_mapping::invalid_import_file_to_ipc;
use super::devslot_link_limiter::DevslotLinkLimiter;
use super::devslot_mapping::{
    OpenOutcome, devslot_error_to_ipc, discovery_to_payload, instance_ref_from_dto, resync_to_dto,
    resync_tunnels_from_dto, up_to_payload,
};
use super::launch::Launcher;
use super::mapping::{
    available_opener_to_dto, definition_from_dto, health_to_dto, import_preview_to_dto,
    log_entry_to_dto, new_temporary_tunnel_from_spec, new_tunnel_from_spec, opener_from_spec_dto,
    resolved_host_to_dto, settings_from_dto, snapshot_to_dto, sound_event_from_dto,
    standby_sound_from_dto, tunnel_to_dto, x11_probe_to_dto,
};
use super::prompts::PromptBroker;
use super::standby_signal::SoundPlayer;
use super::tray::TrayStatus;
use super::ui::UiCoordinator;

mod config_transfer;
mod devslot_link;

/// What the daemon does on this machine for the user, outside the tunnels.
pub(crate) struct LocalEffects {
    /// Opens programs and addresses.
    pub(crate) program_launcher: Arc<dyn Launcher>,
    /// Plays the sounds of the settings preview.
    pub(crate) sound_player: Arc<dyn SoundPlayer>,
}

/// Maps each IPC request to calls on the engine, the store, the prompt broker
/// and the UI coordinator.
pub(crate) struct DaemonHandler {
    engine: Engine,
    prompts: Arc<PromptBroker>,
    hosts: Arc<dyn HostConfigResolver>,
    quit_requested: CancellationToken,
    ui: Arc<UiCoordinator>,
    tray_status: watch::Receiver<TrayStatus>,
    program_launcher: Arc<dyn Launcher>,
    sound_player: Arc<dyn SoundPlayer>,
    devslot_link_limiter: DevslotLinkLimiter,
}

impl DaemonHandler {
    pub(crate) fn new(
        engine: Engine,
        prompts: Arc<PromptBroker>,
        hosts: Arc<dyn HostConfigResolver>,
        quit_requested: CancellationToken,
        ui: Arc<UiCoordinator>,
        tray_status: watch::Receiver<TrayStatus>,
        effects: LocalEffects,
    ) -> Self {
        Self {
            engine,
            prompts,
            hosts,
            quit_requested,
            ui,
            tray_status,
            program_launcher: effects.program_launcher,
            sound_player: effects.sound_player,
            devslot_link_limiter: DevslotLinkLimiter::default(),
        }
    }

    /// Answers one request. `requester` is the connection that sent it, when
    /// known.
    pub(crate) async fn dispatch(
        &self,
        requester: Option<ConnectionId>,
        request: Request,
    ) -> Result<ResponsePayload, IpcError> {
        match request {
            Request::Hello(_) => Err(IpcError::invalid_request("`hello` was already received")),
            Request::StateSnapshot {} => Ok(self.snapshot()),
            Request::TunnelCreate(spec) => self.create_tunnel(spec).await,
            Request::TunnelUpdate(definition) => self.update_tunnel(definition).await,
            Request::TunnelStartTemporary(spec) => self.start_temporary_tunnel(spec).await,
            Request::TunnelPersist(params) => self.persist_tunnel(params).await,
            Request::TunnelCheckTarget(params) => self.check_target(&params).await,
            Request::TunnelOpen(params) => self.open_tunnel(&params).await,
            Request::TunnelDelete(params) => self.delete_tunnel(params).await,
            Request::TunnelStart(params) => self.start_tunnel(&params),
            Request::TunnelStop(params) => self.stop_tunnel(&params),
            Request::TunnelStandby(params) => self.standby_tunnel(&params),
            Request::TunnelRestart(params) => self.restart_tunnel(&params),
            Request::TunnelLogs(params) => self.tunnel_logs(&params),
            Request::HostsList {} => self.list_hosts().await,
            Request::HostsResolve(params) => self.resolve_host(params.host).await,
            Request::ImportSshConfig {} => self.import_ssh_config().await,
            Request::ImportScript(params) => self.import_script(params.text).await,
            Request::ImportClassify(params) => Ok(self.classify_imports(params)),
            Request::ConfigExport(params) => self.export_config(params),
            Request::ConfigImportPreview(params) => self.preview_config_import(params).await,
            Request::ConfigImportApply(params) => self.apply_config_import(params).await,
            Request::TagStart(params) => self.start_tag(&params.tag),
            Request::TagStop(params) => self.stop_tag(&params.tag),
            Request::TagStandby(params) => self.standby_tag(&params.tag),
            Request::TunnelsStandby {} => self.standby_all(),
            Request::SettingsUpdate(params) => self.update_settings(params).await,
            Request::SettingsPreviewSound(params) => Ok(self.preview_sound(params)),
            Request::CredentialRespond(params) => self
                .prompts
                .respond_credential(requester, params)
                .map(|()| ResponsePayload::empty()),
            Request::HostKeyRespond(params) => self
                .prompts
                .respond_host_key(requester, &params)
                .map(|()| ResponsePayload::empty()),
            Request::DaemonQuit(params) => self.quit(params),
            Request::UiShow {} => self.show_ui(),
            Request::ExternalAdopt(params) => self.adopt_external(&params).await,
            Request::ExternalKill(params) => self.kill_external(params).await,
            Request::ExternalIgnore(params) => self.ignore_external(params).await,
            Request::X11Start(params) => self.start_x11(&params),
            Request::X11Stop(params) => self.stop_x11(&params),
            Request::X11Launch(params) => self.launch_x11(&params).await,
            Request::X11Probe(params) => self.probe_x11(&params).await,
            Request::X11StartServer(params) => self.start_x11_server(&params).await,
            Request::SecretsForget {} => Ok(self.forget_secrets().await),
            Request::UiClaim(params) => Ok(self.claim_ui(requester, params.link)),
            Request::TagsRename(params) => self.rename_tag(&params).await,
            Request::TagsDelete(params) => self.delete_tag(&params).await,
            Request::DaemonPaths {} => self.daemon_paths(),
            Request::DevslotDiscover(params) => self.discover_devslot(&params.host).await,
            Request::DevslotResync(params) => self.resync_devslot(params).await,
            Request::DevslotUp(params) => self.devslot_up(&params).await,
            Request::DevslotOpenLink(params) => self.open_devslot_link(&params).await,
            Request::DevslotTrustHost(params) => self.trust_devslot_host(&params).await,
            Request::DevslotUntrustHost(params) => self.untrust_devslot_host(&params).await,
        }
    }

    fn snapshot(&self) -> ResponsePayload {
        let tray_status = self.tray_status.borrow().clone();
        ResponsePayload::Snapshot(snapshot_to_dto(&self.engine.snapshot(), &tray_status))
    }

    async fn adopt_external(&self, params: &TunnelIdParams) -> Result<ResponsePayload, IpcError> {
        let ids = self
            .engine
            .adopt_external(parse_tunnel_id(params)?)
            .await
            .map_err(engine_error_to_ipc)?;
        Ok(ResponsePayload::Adopt(AdoptResult {
            ids: ids.iter().map(ToString::to_string).collect(),
        }))
    }

    async fn kill_external(&self, params: ProcessParams) -> Result<ResponsePayload, IpcError> {
        self.engine
            .kill_external(params.pid)
            .await
            .map(|()| ResponsePayload::empty())
            .map_err(engine_error_to_ipc)
    }

    async fn ignore_external(&self, params: ProcessParams) -> Result<ResponsePayload, IpcError> {
        self.engine
            .ignore_external(params.pid)
            .await
            .map(|()| ResponsePayload::empty())
            .map_err(engine_error_to_ipc)
    }

    fn start_x11(&self, params: &X11HostParams) -> Result<ResponsePayload, IpcError> {
        self.engine
            .start_x11(&params.host)
            .map(|()| ResponsePayload::empty())
            .map_err(engine_error_to_ipc)
    }

    fn stop_x11(&self, params: &X11HostParams) -> Result<ResponsePayload, IpcError> {
        self.engine
            .stop_x11(&params.host)
            .map(|()| ResponsePayload::empty())
            .map_err(engine_error_to_ipc)
    }

    async fn launch_x11(&self, params: &X11LaunchParams) -> Result<ResponsePayload, IpcError> {
        self.engine
            .launch_x11(&params.host, &params.name)
            .await
            .map(|()| ResponsePayload::empty())
            .map_err(|error| launch_error_to_ipc(error, &params.host))
    }

    async fn probe_x11(&self, params: &X11HostParams) -> Result<ResponsePayload, IpcError> {
        self.engine
            .probe_x11(&params.host)
            .await
            .map(|probe| ResponsePayload::X11Probe(x11_probe_to_dto(probe)))
            .map_err(engine_error_to_ipc)
    }

    async fn start_x11_server(&self, params: &X11HostParams) -> Result<ResponsePayload, IpcError> {
        self.engine
            .start_x11_server(&params.host)
            .await
            .map(|()| ResponsePayload::empty())
            .map_err(engine_error_to_ipc)
    }

    async fn forget_secrets(&self) -> ResponsePayload {
        let forgotten = self.engine.forget_secrets().await;
        ResponsePayload::ForgetSecrets(ForgetSecretsResult {
            forgotten_count: u64::try_from(forgotten).unwrap_or(u64::MAX),
        })
    }

    fn claim_ui(
        &self,
        requester: Option<ConnectionId>,
        link: Option<DevslotLinkDto>,
    ) -> ResponsePayload {
        ResponsePayload::UiClaim(UiClaimResult {
            claimed: self.ui.claim(requester, link),
        })
    }

    async fn rename_tag(&self, params: &TagRenameParams) -> Result<ResponsePayload, IpcError> {
        let renamed_count = self
            .engine
            .rename_tag(&params.from, &params.to)
            .await
            .map_err(engine_error_to_ipc)?;
        Ok(ResponsePayload::RenameTag(RenameTagResult {
            renamed_count: u64::try_from(renamed_count).unwrap_or(u64::MAX),
        }))
    }

    async fn delete_tag(&self, params: &TagParams) -> Result<ResponsePayload, IpcError> {
        let removed_count = self
            .engine
            .delete_tag(&params.tag)
            .await
            .map_err(engine_error_to_ipc)?;
        Ok(ResponsePayload::DeleteTag(DeleteTagResult {
            removed_count: u64::try_from(removed_count).unwrap_or(u64::MAX),
        }))
    }

    async fn discover_devslot(&self, host: &str) -> Result<ResponsePayload, IpcError> {
        self.ensure_known_host(host).await?;
        let discovery = self
            .engine
            .discover_devslot(host)
            .await
            .map_err(engine_error_to_ipc)?;
        discovery_to_payload(&discovery).map(ResponsePayload::DevslotDiscovery)
    }

    async fn resync_devslot(
        &self,
        params: DevslotResyncParams,
    ) -> Result<ResponsePayload, IpcError> {
        self.ensure_known_host(&params.host).await?;
        let tunnels = resync_tunnels_from_dto(params.tunnels)?;
        let resync = self
            .engine
            .resync_devslot(&params.host, tunnels)
            .await
            .map_err(engine_error_to_ipc)?;
        Ok(ResponsePayload::DevslotResync(resync_to_dto(&resync)))
    }

    async fn devslot_up(&self, params: &DevslotUpParams) -> Result<ResponsePayload, IpcError> {
        let host = params.host.as_str();
        self.ensure_known_host(host).await?;
        let up = self
            .engine
            .devslot_up(host, instance_ref_from_dto(&params.instance))
            .await
            .map_err(engine_error_to_ipc)?;
        let opening = self.open_devslot_application(&up, params.open).await;
        up_to_payload(&up, opening).map(ResponsePayload::DevslotUp)
    }

    async fn open_devslot_application(&self, up: &DevslotUp, is_requested: bool) -> OpenOutcome {
        let Some(tunnel_id) = up.app_tunnel.filter(|_| is_requested) else {
            return OpenOutcome::NotAttempted;
        };
        if self.engine.check_devslot_app(tunnel_id).await == DevslotAppCheck::NotAnswering {
            return OpenOutcome::AppNotAnswering;
        }
        match self.open_in_browser(tunnel_id).await {
            Ok(address) => OpenOutcome::Opened(address),
            Err(error) => OpenOutcome::Failed(error.message),
        }
    }

    async fn open_in_browser(&self, id: TunnelId) -> Result<String, IpcError> {
        let plan = self
            .engine
            .open_plan(id, Some(BROWSER_OPENER_ID))
            .await
            .map_err(engine_error_to_ipc)?;
        self.launch(&plan).await
    }

    async fn ensure_known_host(&self, host: &str) -> Result<(), IpcError> {
        let hosts = Arc::clone(&self.hosts);
        let known = run_blocking(move || hosts.list_hosts())
            .await?
            .map_err(|error| IpcError::internal(error.to_string()))?;
        if known.iter().any(|alias| alias == host) {
            return Ok(());
        }
        Err(IpcError::not_found(format!(
            "no host alias \"{host}\" in the ssh_config"
        )))
    }

    fn daemon_paths(&self) -> Result<ResponsePayload, IpcError> {
        let config_file = std::path::absolute(self.engine.config_path())
            .map_err(|error| IpcError::internal(error.to_string()))?;
        Ok(ResponsePayload::DaemonPaths(DaemonPathsResult {
            config_file: config_file.to_string_lossy().into_owned(),
        }))
    }

    fn show_ui(&self) -> Result<ResponsePayload, IpcError> {
        self.ui
            .show()
            .map(|()| ResponsePayload::empty())
            .map_err(|error| IpcError::ui_unavailable(error.to_string()))
    }

    async fn create_tunnel(
        &self,
        spec: ipc::protocol::TunnelSpecDto,
    ) -> Result<ResponsePayload, IpcError> {
        let id = self
            .engine
            .create_tunnel(new_tunnel_from_spec(spec))
            .await
            .map_err(engine_error_to_ipc)?;
        self.tunnel_response(id)
    }

    async fn start_temporary_tunnel(
        &self,
        spec: ipc::protocol::TemporaryTunnelSpecDto,
    ) -> Result<ResponsePayload, IpcError> {
        let (new_tunnel, origin) = new_temporary_tunnel_from_spec(spec);
        let id = self
            .engine
            .start_temporary_tunnel(new_tunnel, origin)
            .await
            .map_err(engine_error_to_ipc)?;
        self.tunnel_response(id)
    }

    async fn persist_tunnel(&self, params: TunnelIdParams) -> Result<ResponsePayload, IpcError> {
        self.engine
            .persist_tunnel(parse_tunnel_id(&params)?)
            .await
            .map(|()| ResponsePayload::empty())
            .map_err(engine_error_to_ipc)
    }

    async fn update_tunnel(
        &self,
        dto: ipc::protocol::TunnelDefinitionDto,
    ) -> Result<ResponsePayload, IpcError> {
        let definition = definition_from_dto(dto)
            .map_err(|error| IpcError::invalid_request(error.to_string()))?;
        let id = definition.id;
        self.engine
            .update_tunnel(definition)
            .await
            .map_err(engine_error_to_ipc)?;
        self.tunnel_response(id)
    }

    async fn delete_tunnel(&self, params: TunnelIdParams) -> Result<ResponsePayload, IpcError> {
        let id = parse_tunnel_id(&params)?;
        self.engine
            .delete_tunnel(id)
            .await
            .map_err(engine_error_to_ipc)?;
        Ok(ResponsePayload::empty())
    }

    fn start_tunnel(&self, params: &TunnelIdParams) -> Result<ResponsePayload, IpcError> {
        self.engine
            .start_tunnel(parse_tunnel_id(params)?)
            .map(|()| ResponsePayload::empty())
            .map_err(engine_error_to_ipc)
    }

    fn stop_tunnel(&self, params: &TunnelIdParams) -> Result<ResponsePayload, IpcError> {
        self.engine
            .stop_tunnel(parse_tunnel_id(params)?)
            .map(|()| ResponsePayload::empty())
            .map_err(engine_error_to_ipc)
    }

    fn standby_tunnel(&self, params: &TunnelIdParams) -> Result<ResponsePayload, IpcError> {
        self.engine
            .standby_tunnel(parse_tunnel_id(params)?)
            .map(|()| ResponsePayload::empty())
            .map_err(engine_error_to_ipc)
    }

    fn restart_tunnel(&self, params: &TunnelIdParams) -> Result<ResponsePayload, IpcError> {
        self.engine
            .restart_tunnel(parse_tunnel_id(params)?)
            .map(|()| ResponsePayload::empty())
            .map_err(engine_error_to_ipc)
    }

    async fn check_target(&self, params: &TunnelIdParams) -> Result<ResponsePayload, IpcError> {
        let health = self
            .engine
            .check_target(parse_tunnel_id(params)?)
            .await
            .map_err(engine_error_to_ipc)?;
        Ok(ResponsePayload::CheckTarget(CheckTargetResult {
            health: health_to_dto(&health),
        }))
    }

    async fn open_tunnel(&self, params: &OpenTunnelParams) -> Result<ResponsePayload, IpcError> {
        let id = parse_tunnel_id_text(&params.id)?;
        let plan = self
            .engine
            .open_plan(id, params.with.as_deref())
            .await
            .map_err(engine_error_to_ipc)?;
        self.engine
            .start_tunnel_and_wait(id)
            .await
            .map_err(engine_error_to_ipc)?;
        let target = self.launch(&plan).await?;
        Ok(ResponsePayload::OpenTunnel(OpenTunnelResult { target }))
    }

    async fn launch(&self, plan: &OpenPlan) -> Result<String, IpcError> {
        let outcome = match plan {
            OpenPlan::Browser { url } => self
                .program_launcher
                .open_url(url)
                .await
                .map(|()| url.clone()),
            OpenPlan::Program { command, .. } => self
                .program_launcher
                .spawn_program(&command.program, &command.args)
                .await
                .map(|()| command.display()),
        };
        outcome.map_err(|error| IpcError::open_failed(error.to_string()))
    }

    fn tunnel_logs(&self, params: &TunnelIdParams) -> Result<ResponsePayload, IpcError> {
        let entries = self
            .engine
            .logs(parse_tunnel_id(params)?)
            .map_err(engine_error_to_ipc)?;
        Ok(ResponsePayload::Logs(LogsResult {
            entries: entries.iter().map(log_entry_to_dto).collect(),
        }))
    }

    async fn list_hosts(&self) -> Result<ResponsePayload, IpcError> {
        let hosts = Arc::clone(&self.hosts);
        run_blocking(move || hosts.list_hosts())
            .await?
            .map(|hosts| ResponsePayload::Hosts(HostsResult { hosts }))
            .map_err(|error| IpcError::internal(error.to_string()))
    }

    async fn resolve_host(&self, alias: String) -> Result<ResponsePayload, IpcError> {
        let hosts = Arc::clone(&self.hosts);
        run_blocking(move || {
            hosts
                .resolve_with_warnings(&alias)
                .map(|resolution| resolved_host_to_dto(&alias, &resolution))
        })
        .await?
        .map(ResponsePayload::ResolvedHost)
        .map_err(host_error_to_ipc)
    }

    async fn import_ssh_config(&self) -> Result<ResponsePayload, IpcError> {
        let hosts = Arc::clone(&self.hosts);
        run_blocking(move || preview_ssh_config(hosts.as_ref()))
            .await?
            .map(|preview| ResponsePayload::ImportPreview(import_preview_to_dto(&preview)))
            .map_err(|error| IpcError::internal(error.to_string()))
    }

    async fn import_script(&self, text: String) -> Result<ResponsePayload, IpcError> {
        let hosts = Arc::clone(&self.hosts);
        let preview = run_blocking(move || preview_script(&text, hosts.as_ref())).await?;
        Ok(ResponsePayload::ImportPreview(import_preview_to_dto(
            &preview,
        )))
    }

    fn start_tag(&self, tag: &str) -> Result<ResponsePayload, IpcError> {
        self.engine
            .start_tag(tag)
            .map(|_| ResponsePayload::empty())
            .map_err(engine_error_to_ipc)
    }

    fn stop_tag(&self, tag: &str) -> Result<ResponsePayload, IpcError> {
        self.engine
            .stop_tag(tag)
            .map(|_| ResponsePayload::empty())
            .map_err(engine_error_to_ipc)
    }

    fn standby_tag(&self, tag: &str) -> Result<ResponsePayload, IpcError> {
        self.engine
            .standby_tag(tag)
            .map(|_| ResponsePayload::empty())
            .map_err(engine_error_to_ipc)
    }

    fn standby_all(&self) -> Result<ResponsePayload, IpcError> {
        self.engine
            .standby_all()
            .map(|_| ResponsePayload::empty())
            .map_err(engine_error_to_ipc)
    }

    async fn update_settings(
        &self,
        params: SettingsUpdateParams,
    ) -> Result<ResponsePayload, IpcError> {
        let openers = params
            .openers
            .into_iter()
            .map(opener_from_spec_dto)
            .collect();
        self.engine
            .update_configuration(settings_from_dto(params.settings), openers)
            .await
            .map_err(engine_error_to_ipc)?;
        Ok(ResponsePayload::Openers(OpenersResult {
            openers: self
                .engine
                .snapshot()
                .openers
                .iter()
                .map(available_opener_to_dto)
                .collect(),
        }))
    }

    fn preview_sound(&self, params: PreviewSoundParams) -> ResponsePayload {
        let volume = params
            .volume
            .unwrap_or_else(|| self.engine.snapshot().settings.standby_volume)
            .clamp(MIN_STANDBY_VOLUME, MAX_STANDBY_VOLUME);
        self.sound_player.play(
            standby_sound_from_dto(params.sound),
            sound_event_from_dto(params.event),
            volume,
        );
        ResponsePayload::empty()
    }

    fn quit(&self, params: QuitParams) -> Result<ResponsePayload, IpcError> {
        let active_sessions = self.engine.active_tunnel_count() + self.engine.active_x11_count();
        if !params.force && active_sessions > 0 {
            return Err(IpcError::tunnels_running(active_sessions));
        }
        self.quit_requested.cancel();
        Ok(ResponsePayload::empty())
    }

    fn tunnel_response(&self, id: TunnelId) -> Result<ResponsePayload, IpcError> {
        let snapshot = self.engine.snapshot();
        let openers = snapshot.openers;
        let open_default = snapshot.settings.open_default;
        snapshot
            .tunnels
            .iter()
            .find(|snapshot| snapshot.definition.id == id)
            .map(|snapshot| {
                ResponsePayload::Tunnel(tunnel_to_dto(snapshot, &openers, open_default))
            })
            .ok_or_else(|| {
                IpcError::internal(format!("the tunnel {id} vanished after being saved"))
            })
    }
}

#[async_trait]
impl RequestHandler for DaemonHandler {
    async fn handle(
        &self,
        connection: &ConnectionInfo,
        request: Request,
    ) -> Result<ResponsePayload, IpcError> {
        self.dispatch(Some(connection.id), request).await
    }
}

fn parse_tunnel_id(params: &TunnelIdParams) -> Result<TunnelId, IpcError> {
    parse_tunnel_id_text(&params.id)
}

fn parse_tunnel_id_text(text: &str) -> Result<TunnelId, IpcError> {
    text.parse()
        .map_err(|error: engine::InvalidTunnelId| IpcError::invalid_request(error.to_string()))
}

async fn run_blocking<Output, Work>(work: Work) -> Result<Output, IpcError>
where
    Output: Send + 'static,
    Work: FnOnce() -> Output + Send + 'static,
{
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|error| IpcError::internal(error.to_string()))
}

fn engine_error_to_ipc(error: EngineError) -> IpcError {
    match error {
        EngineError::UnknownTunnel(id) => IpcError::not_found(format!("no tunnel has the id {id}")),
        EngineError::UnknownTag(tag) => {
            IpcError::not_found(format!("no tunnel carries the tag \"{tag}\""))
        }
        EngineError::InvalidTag { .. }
        | EngineError::InvalidDevslotProjectTag(_)
        | EngineError::InvalidDevslotHost(_) => IpcError::validation_failed(&[error.to_string()]),
        EngineError::Devslot(failure) => devslot_error_to_ipc(&failure),
        EngineError::Store(error) => store_error_to_ipc(error),
        EngineError::InvalidImportFile(failure) => invalid_import_file_to_ipc(&failure),
        EngineError::ShutDown => IpcError::internal("the daemon is shutting down"),
        EngineError::DevslotTaskFailed => IpcError::internal(error.to_string()),
        EngineError::NotExternal(_)
        | EngineError::TunnelIsTemporary(_)
        | EngineError::TunnelIsNotTemporary(_)
        | EngineError::TunnelNotActive(_)
        | EngineError::TunnelOnStandby(_)
        | EngineError::TunnelNotAwake(_)
        | EngineError::TunnelHasNoTarget(_)
        | EngineError::StoreInvalid(_)
        | EngineError::Open(_) => IpcError::invalid_state(error.to_string()),
        EngineError::TunnelStartFailed(_)
        | EngineError::TunnelPortConflict
        | EngineError::TunnelCannotConnect
        | EngineError::TunnelStoppedWhileStarting
        | EngineError::TunnelStartTimedOut(_) => IpcError::open_failed(error.to_string()),
        EngineError::UnknownOpener { ref available, .. } => {
            IpcError::unknown_opener(error.to_string(), available)
        }
        EngineError::UnknownProcess(_) | EngineError::UnknownLauncher { .. } => {
            IpcError::not_found(error.to_string())
        }
        EngineError::Terminate(_) | EngineError::ProcessStillRunning(_) => {
            IpcError::kill_failed(error.to_string())
        }
        EngineError::X11(ref failure) if is_x11_precondition(failure) => {
            IpcError::invalid_state(error.to_string())
        }
        EngineError::PortScan(_) | EngineError::X11(_) | EngineError::TargetCheckFailed(_) => {
            IpcError::internal(error.to_string())
        }
    }
}

fn host_error_to_ipc(error: HostConfigError) -> IpcError {
    match error {
        HostConfigError::InvalidAlias { .. } => IpcError::validation_failed(&[error.to_string()]),
        other => IpcError::internal(other.to_string()),
    }
}

fn launch_error_to_ipc(error: EngineError, host: &str) -> IpcError {
    match error {
        EngineError::X11(X11Error::Connect(source)) => {
            IpcError::connection_failed(host, source.to_string())
        }
        other => engine_error_to_ipc(other),
    }
}

fn is_x11_precondition(failure: &X11Error) -> bool {
    matches!(
        failure,
        X11Error::NoLocalDisplay
            | X11Error::InvalidDisplay { .. }
            | X11Error::Refused
            | X11Error::CommandRefused
            | X11Error::EmptyRemoteDisplay
            | X11Error::NoLocalServer
            | X11Error::ServerDisplayNotLocal { .. }
    )
}

fn store_error_to_ipc(error: StoreError) -> IpcError {
    match error {
        StoreError::Validation(failures) => {
            let messages: Vec<String> = failures.iter().map(ToString::to_string).collect();
            IpcError::validation_failed(&messages)
        }
        other => {
            tracing::error!(error = %other, "the store failed");
            IpcError::internal(other.to_string())
        }
    }
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use std::path::{Path, PathBuf};
    use std::time::Duration;

    use engine::{
        AppState, ConnectorDependencies, EngineDependencies, FileStateStore, KeyringError,
        PresetPlatform, ProgramLocator, SecretKeyring, SshConfigResolver, StandbySound, StateStore,
        Store, SystemAgentLocator, SystemClock, SystemX11Environment,
    };
    use ipc::protocol::{
        AvailableOpenerDto, ErrorCode, OpenHostDto, OpenOptionsDto, OpenSchemeDto, OpenerSourceDto,
        OpenerSpecDto, SettingsDto, SoundEventDto, StandbySoundDto, TunnelDto, TunnelKindDto,
        TunnelSpecDto, UiClaimParams,
    };
    use russh::keys::Algorithm;
    use ssh_config::{ConfigSources, SystemEnvironment};
    use tempfile::TempDir;
    use test_support::{
        CommandEnding, EchoServer, REMOTE_USER, ScriptedCommand, TestUser, Workspace, generate_key,
        write_private_key,
    };
    use zeroize::Zeroizing;

    use super::*;
    use crate::daemon::launch::testing::RecordingLauncher;
    use crate::daemon::prompts::NoResponderSource;
    use crate::daemon::standby_signal::SoundEvent;
    use crate::daemon::standby_signal::testing::RecordingSoundPlayer;
    use crate::daemon::testing::{EmptyPortScanner, TestServer};
    use crate::daemon::tray::TrayStatusCell;
    use crate::daemon::ui::testing::FakeLauncher;
    use crate::daemon::x11_servers::SystemX11Servers;

    struct NoProgramLocator;

    impl ProgramLocator for NoProgramLocator {
        fn is_available(&self, _program: &str) -> bool {
            false
        }
    }

    const WAIT: Duration = Duration::from_secs(10);
    const POLL_INTERVAL: Duration = Duration::from_millis(25);
    const UNREACHABLE_SSH_PORT: u16 = 1;

    #[derive(Default)]
    struct RecordingKeyring {
        deleted: std::sync::Mutex<Vec<PathBuf>>,
    }

    impl SecretKeyring for RecordingKeyring {
        fn load(&self, _key_path: &Path) -> Result<Option<Zeroizing<String>>, KeyringError> {
            Ok(None)
        }

        fn store(&self, _key_path: &Path, _passphrase: &str) -> Result<(), KeyringError> {
            Ok(())
        }

        fn delete(&self, key_path: &Path) -> Result<(), KeyringError> {
            self.deleted.lock().unwrap().push(key_path.to_owned());
            Ok(())
        }
    }

    struct SshBackend {
        config_path: PathBuf,
        echo_port: u16,
        _workspace: Workspace,
        _server: test_support::TestServer,
        _echo: EchoServer,
    }

    async fn start_ssh_backend() -> SshBackend {
        start_ssh_backend_answering(None).await
    }

    async fn start_ssh_backend_answering(script: Option<ScriptedCommand>) -> SshBackend {
        let echo = EchoServer::start().await;
        let key = generate_key(Algorithm::Ed25519);
        let mut builder = test_support::TestServer::builder()
            .host_key(generate_key(Algorithm::Ed25519))
            .user(
                REMOTE_USER,
                TestUser {
                    authorized_keys: vec![key.public_key().clone()],
                    ..TestUser::default()
                },
            );
        if let Some(script) = script {
            builder = builder.answering_commands(script);
        }
        let server = builder.start().await;
        let workspace = Workspace::new();
        let key_path = write_private_key(workspace.path(), "id_ed25519", &key, None);
        let identity_line = format!("IdentityFile {}", key_path.display());
        let config_path = workspace.write_config(
            server.port,
            &[&identity_line, "IdentityAgent none", "IdentitiesOnly yes"],
        );
        SshBackend {
            config_path,
            echo_port: echo.port,
            _workspace: workspace,
            _server: server,
            _echo: echo,
        }
    }

    struct Fixture {
        handler: DaemonHandler,
        program_launcher: Arc<RecordingLauncher>,
        sound_player: Arc<RecordingSoundPlayer>,
        ssh_backend: Option<SshBackend>,
        keyring: Arc<RecordingKeyring>,
        engine: Engine,
        quit_requested: CancellationToken,
        launcher: Arc<FakeLauncher>,
        tray_status: Arc<TrayStatusCell>,
        store_path: PathBuf,
        _directory: TempDir,
        _server: TestServer,
    }

    fn fixture() -> Fixture {
        fixture_with_launcher(FakeLauncher::succeeding())
    }

    fn fixture_with_launcher(launcher: Arc<FakeLauncher>) -> Fixture {
        fixture_with(launcher, &AppState::default())
    }

    fn fixture_with(launcher: Arc<FakeLauncher>, saved_state: &AppState) -> Fixture {
        build_fixture(launcher, saved_state, RecordingLauncher::succeeding(), None)
    }

    async fn devslot_fixture(listing: &str, program_launcher: Arc<RecordingLauncher>) -> Fixture {
        let script = ScriptedCommand {
            stdout: listing.as_bytes().to_vec(),
            stderr: Vec::new(),
            ending: CommandEnding::ExitStatus(0),
        };
        let backend = start_ssh_backend_answering(Some(script)).await;
        build_fixture(
            FakeLauncher::succeeding(),
            &AppState::default(),
            program_launcher,
            Some(backend),
        )
    }

    async fn ssh_fixture(program_launcher: Arc<RecordingLauncher>) -> Fixture {
        let backend = start_ssh_backend().await;
        build_fixture(
            FakeLauncher::succeeding(),
            &AppState::default(),
            program_launcher,
            Some(backend),
        )
    }

    fn build_fixture(
        launcher: Arc<FakeLauncher>,
        saved_state: &AppState,
        program_launcher: Arc<RecordingLauncher>,
        ssh_backend: Option<SshBackend>,
    ) -> Fixture {
        let directory = tempfile::tempdir().unwrap();
        let ssh_config = match &ssh_backend {
            Some(backend) => backend.config_path.clone(),
            None => directory.path().join("ssh_config"),
        };
        if ssh_backend.is_none() {
            std::fs::write(
                &ssh_config,
                format!(
                    "Host dead\n  HostName 127.0.0.1\n  Port {UNREACHABLE_SSH_PORT}\n  LocalForward 8080 localhost:80\nHost *.internal\n  User me\n"
                ),
            )
            .unwrap();
        }
        let store_path = directory.path().join("tunnels.toml");
        let (store, _) = Store::open(store_path.clone()).unwrap();
        let state_store = FileStateStore::new(directory.path().join("state.toml"));
        state_store.save(saved_state).unwrap();
        let keyring = Arc::new(RecordingKeyring::default());
        let server = TestServer::start();
        let prompts = Arc::new(PromptBroker::new(
            server.handle.clone(),
            tokio::sync::broadcast::channel(8).0,
            Arc::new(NoResponderSource),
        ));
        let hosts: Arc<dyn HostConfigResolver> = Arc::new(SshConfigResolver::new(
            ConfigSources::user_only(&ssh_config),
            SystemEnvironment::new().unwrap(),
        ));
        let engine = Engine::start(EngineDependencies {
            connector: ConnectorDependencies {
                resolver: hosts.clone(),
                prompter: prompts.clone(),
                verifier: prompts.clone(),
                agent_locator: Arc::new(SystemAgentLocator),
            },
            clock: Arc::new(SystemClock),
            store,
            port_scanner: Arc::new(EmptyPortScanner),
            x11_environment: Arc::new(SystemX11Environment),
            x11_servers: Arc::new(SystemX11Servers),
            state_store: Arc::new(state_store),
            keyring: Some(keyring.clone()),
            program_locator: Arc::new(NoProgramLocator),
            preset_platform: PresetPlatform::Unix,
        })
        .unwrap();
        let quit_requested = CancellationToken::new();
        let ui = Arc::new(UiCoordinator::new(server.handle.clone(), launcher.clone()));
        let tray_status = Arc::new(TrayStatusCell::new(TrayStatus::Disabled));
        let sound_player = Arc::new(RecordingSoundPlayer::default());
        let handler = DaemonHandler::new(
            engine.clone(),
            prompts,
            hosts,
            quit_requested.clone(),
            ui,
            tray_status.subscribe(),
            LocalEffects {
                program_launcher: program_launcher.clone(),
                sound_player: sound_player.clone(),
            },
        );
        Fixture {
            handler,
            program_launcher,
            sound_player,
            ssh_backend,
            keyring,
            engine,
            quit_requested,
            launcher,
            tray_status,
            store_path,
            _directory: directory,
            _server: server,
        }
    }

    fn spec(listen_port: u16) -> TunnelSpecDto {
        TunnelSpecDto {
            host: "dead".to_owned(),
            kind: TunnelKindDto::Local,
            listen_port,
            listen_address: None,
            target_host: None,
            target_port: None,
            tags: vec!["dev".to_owned()],
            open: OpenOptionsDto::default(),
            standby: None,
        }
    }

    async fn created_tunnel(fixture: &Fixture, listen_port: u16) -> TunnelDto {
        let response = fixture
            .handler
            .dispatch(None, Request::TunnelCreate(spec(listen_port)))
            .await
            .unwrap();
        match response {
            ResponsePayload::Tunnel(tunnel) => tunnel,
            other => panic!("expected a tunnel, got {other:?}"),
        }
    }

    async fn free_port() -> u16 {
        test_support::free_port().await
    }

    #[tokio::test]
    async fn should_report_nothing_forgotten_when_no_passphrase_was_remembered() {
        let fixture = fixture();

        let response = fixture
            .handler
            .dispatch(None, Request::SecretsForget {})
            .await
            .unwrap();

        assert_eq!(
            response,
            ResponsePayload::ForgetSecrets(ForgetSecretsResult { forgotten_count: 0 })
        );
    }

    #[tokio::test]
    async fn should_delete_the_recorded_keyring_entries_when_secrets_are_forgotten() {
        let key_path = PathBuf::from("/home/me/.ssh/id_ed25519");
        let saved_state = AppState {
            keyring_entries: [key_path.clone()].into(),
            ..AppState::default()
        };
        let fixture = fixture_with(FakeLauncher::succeeding(), &saved_state);

        let response = fixture
            .handler
            .dispatch(None, Request::SecretsForget {})
            .await
            .unwrap();

        assert_eq!(
            (response, fixture.keyring.deleted.lock().unwrap().clone()),
            (
                ResponsePayload::ForgetSecrets(ForgetSecretsResult { forgotten_count: 1 }),
                vec![key_path]
            )
        );
    }

    #[tokio::test]
    async fn should_list_the_created_tunnel_when_taking_a_snapshot() {
        let fixture = fixture();
        let port = free_port().await;
        created_tunnel(&fixture, port).await;

        let response = fixture
            .handler
            .dispatch(None, Request::StateSnapshot {})
            .await
            .unwrap();

        let ResponsePayload::Snapshot(snapshot) = response else {
            panic!("expected a snapshot");
        };
        assert_eq!(snapshot.tunnels[0].definition.spec.listen_port, port);
    }

    #[tokio::test]
    async fn should_list_only_the_concrete_aliases_when_listing_hosts() {
        let fixture = fixture();

        let response = fixture
            .handler
            .dispatch(None, Request::HostsList {})
            .await
            .unwrap();

        let ResponsePayload::Hosts(result) = response else {
            panic!("expected hosts");
        };
        assert_eq!(result.hosts, vec!["dead"]);
    }

    #[tokio::test]
    async fn should_resolve_the_host_in_ssh_g_spelling_when_resolving_a_host() {
        let fixture = fixture();

        let response = fixture
            .handler
            .dispatch(
                None,
                Request::HostsResolve(ipc::protocol::HostParams {
                    host: "dead".to_owned(),
                }),
            )
            .await
            .unwrap();

        let ResponsePayload::ResolvedHost(resolved) = response else {
            panic!("expected a resolved host");
        };
        let port = resolved.options.iter().find(|option| option.key == "port");
        assert_eq!(port.map(|option| option.value.as_str()), Some("1"));
    }

    #[tokio::test]
    async fn should_list_the_forwards_of_the_aliases_when_importing_the_ssh_config() {
        let fixture = fixture();

        let response = fixture
            .handler
            .dispatch(None, Request::ImportSshConfig {})
            .await
            .unwrap();

        let ResponsePayload::ImportPreview(preview) = response else {
            panic!("expected a preview");
        };
        let candidate = &preview.candidates[0];
        assert_eq!(
            (
                candidate.host.as_deref(),
                candidate.listen_port,
                candidate.target_port
            ),
            (Some("dead"), 8080, Some(80))
        );
    }

    #[tokio::test]
    async fn should_attribute_the_forwards_to_the_alias_when_importing_a_script() {
        let fixture = fixture();

        let response = fixture
            .handler
            .dispatch(
                None,
                Request::ImportScript(ipc::protocol::ImportScriptParams {
                    text: "ssh -N -L 3333:localhost:3333 dead".to_owned(),
                }),
            )
            .await
            .unwrap();

        let ResponsePayload::ImportPreview(preview) = response else {
            panic!("expected a preview");
        };
        assert_eq!(
            (
                preview.candidates[0].host.as_deref(),
                preview.candidates[0].line
            ),
            (Some("dead"), Some(1))
        );
    }

    #[tokio::test]
    async fn should_answer_validation_failed_with_the_messages_when_the_spec_is_invalid() {
        let fixture = fixture();
        let mut invalid = spec(8080);
        invalid.host = String::new();

        let error = fixture
            .handler
            .dispatch(None, Request::TunnelCreate(invalid))
            .await
            .unwrap_err();

        assert_eq!(
            (error.code, error.data.is_some()),
            (ErrorCode::ValidationFailed, true)
        );
    }

    #[tokio::test]
    async fn should_answer_not_found_when_starting_an_unknown_tunnel() {
        let fixture = fixture();

        let error = fixture
            .handler
            .dispatch(
                None,
                Request::TunnelStart(TunnelIdParams {
                    id: TunnelId::generate().to_string(),
                }),
            )
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::NotFound);
    }

    #[tokio::test]
    async fn should_answer_invalid_request_when_the_tunnel_id_is_malformed() {
        let fixture = fixture();

        let error = fixture
            .handler
            .dispatch(
                None,
                Request::TunnelStop(TunnelIdParams {
                    id: "nope".to_owned(),
                }),
            )
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::InvalidRequest);
    }

    #[tokio::test]
    async fn should_answer_not_found_when_starting_an_unknown_tag() {
        let fixture = fixture();

        let error = fixture
            .handler
            .dispatch(
                None,
                Request::TagStart(ipc::protocol::TagParams {
                    tag: "ghost".to_owned(),
                }),
            )
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::NotFound);
    }

    #[tokio::test]
    async fn should_answer_not_found_when_sending_an_unknown_tag_to_standby() {
        let fixture = fixture();

        let error = fixture
            .handler
            .dispatch(
                None,
                Request::TagStandby(ipc::protocol::TagParams {
                    tag: "ghost".to_owned(),
                }),
            )
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::NotFound);
    }

    #[tokio::test]
    async fn should_answer_invalid_state_when_sending_a_tunnel_that_is_not_awake_to_standby() {
        let fixture = fixture();
        let tunnel = created_tunnel(&fixture, free_port().await).await;

        let error = fixture
            .handler
            .dispatch(
                None,
                Request::TunnelStandby(TunnelIdParams {
                    id: tunnel.definition.id,
                }),
            )
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::InvalidState);
    }

    #[tokio::test]
    async fn should_answer_not_found_when_sending_an_unknown_tunnel_to_standby() {
        let fixture = fixture();

        let error = fixture
            .handler
            .dispatch(
                None,
                Request::TunnelStandby(TunnelIdParams {
                    id: engine::TunnelId::generate().to_string(),
                }),
            )
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::NotFound);
    }

    #[tokio::test]
    async fn should_answer_an_empty_result_when_no_tunnel_is_awake() {
        let fixture = fixture();
        created_tunnel(&fixture, free_port().await).await;

        let response = fixture
            .handler
            .dispatch(None, Request::TunnelsStandby {})
            .await;

        assert_eq!(response.unwrap(), ResponsePayload::empty());
    }

    #[test]
    fn should_answer_invalid_state_when_the_tunnel_is_not_awake() {
        let error = EngineError::TunnelNotAwake(engine::TunnelId::generate());

        assert_eq!(engine_error_to_ipc(error).code, ErrorCode::InvalidState);
    }

    fn delete_request(tag: &str) -> Request {
        Request::TagsDelete(TagParams {
            tag: tag.to_owned(),
        })
    }

    fn rename_request(from: &str, to: &str) -> Request {
        Request::TagsRename(TagRenameParams {
            from: from.to_owned(),
            to: to.to_owned(),
        })
    }

    #[tokio::test]
    async fn should_answer_the_renamed_count_when_renaming_a_tag() {
        let fixture = fixture();
        created_tunnel(&fixture, free_port().await).await;

        let response = fixture
            .handler
            .dispatch(None, rename_request("dev", "staging"))
            .await
            .unwrap();

        assert_eq!(
            response,
            ResponsePayload::RenameTag(RenameTagResult { renamed_count: 1 })
        );
    }

    #[tokio::test]
    async fn should_answer_the_removed_count_when_deleting_a_tag() {
        let fixture = fixture();
        created_tunnel(&fixture, free_port().await).await;

        let response = fixture
            .handler
            .dispatch(None, delete_request("dev"))
            .await
            .unwrap();

        assert_eq!(
            response,
            ResponsePayload::DeleteTag(DeleteTagResult { removed_count: 1 })
        );
    }

    #[tokio::test]
    async fn should_answer_not_found_when_deleting_an_unknown_tag() {
        let fixture = fixture();

        let error = fixture
            .handler
            .dispatch(None, delete_request("missing"))
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::NotFound);
    }

    #[tokio::test]
    async fn should_answer_not_found_when_renaming_an_unknown_tag() {
        let fixture = fixture();

        let error = fixture
            .handler
            .dispatch(None, rename_request("missing", "staging"))
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::NotFound);
    }

    #[tokio::test]
    async fn should_answer_validation_failed_when_the_new_tag_name_is_invalid() {
        let fixture = fixture();
        created_tunnel(&fixture, free_port().await).await;

        let error = fixture
            .handler
            .dispatch(None, rename_request("dev", "two words"))
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::ValidationFailed);
    }

    #[tokio::test]
    async fn should_answer_the_absolute_config_path_when_asked_for_the_paths() {
        let fixture = fixture();

        let response = fixture
            .handler
            .dispatch(None, Request::DaemonPaths {})
            .await
            .unwrap();

        assert_eq!(
            response,
            ResponsePayload::DaemonPaths(DaemonPathsResult {
                config_file: fixture.store_path.to_string_lossy().into_owned()
            })
        );
    }

    #[tokio::test]
    async fn should_grant_the_claim_when_no_other_ui_is_connected() {
        let fixture = fixture();

        let response = fixture
            .handler
            .dispatch(None, Request::UiClaim(UiClaimParams::default()))
            .await
            .unwrap();

        assert_eq!(
            response,
            ResponsePayload::UiClaim(UiClaimResult { claimed: true })
        );
    }

    const DEVSLOT_INSTANCE: &str = "web-shop-098a";

    fn devslot_listing(web_port: u16) -> String {
        format!(
            r#"{{"version":1,"instances":[{{"name":"{DEVSLOT_INSTANCE}","project":"web-shop","path":"/w/a","worktree":false,"slot":1,"app_url":"http://{DEVSLOT_INSTANCE}.localhost:{web_port}","services_running":true,"ports":[{{"var":"PORT","port":{web_port},"kind":"web","url":"http://{DEVSLOT_INSTANCE}.localhost:{web_port}"}}]}}]}}"#
        )
    }

    fn devslot_up_request(host: &str, instance: &str, is_open_requested: bool) -> Request {
        Request::DevslotUp(DevslotUpParams {
            host: ipc::protocol::DevslotHostName::parse(host).unwrap(),
            instance: ipc::protocol::DevslotInstanceRefDto::Name(
                ipc::protocol::DevslotInstanceName::parse(instance).unwrap(),
            ),
            open: is_open_requested,
        })
    }

    async fn devslot_up_result(
        fixture: &Fixture,
        instance: &str,
        is_open_requested: bool,
    ) -> ipc::protocol::DevslotUpResultDto {
        let response = fixture
            .handler
            .dispatch(
                None,
                devslot_up_request(test_support::ALIAS, instance, is_open_requested),
            )
            .await
            .unwrap();
        match response {
            ResponsePayload::DevslotUp(result) => result,
            other => panic!("expected a devslot.up result, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn should_start_the_web_port_and_open_the_browser_when_the_instance_is_asked() {
        let web_port = free_port().await;
        let fixture =
            devslot_fixture(&devslot_listing(web_port), RecordingLauncher::succeeding()).await;

        let result = devslot_up_result(&fixture, DEVSLOT_INSTANCE, true).await;

        let opened_urls = fixture.program_launcher.opened_urls();
        assert_eq!(
            (
                result
                    .started
                    .iter()
                    .map(|port| port.remote_port)
                    .collect::<Vec<_>>(),
                result.opened.clone(),
                result.open_error,
                opened_urls.len(),
                opened_urls[0].contains(&format!("{DEVSLOT_INSTANCE}.localhost:{web_port}"))
            ),
            (vec![web_port], Some(opened_urls[0].clone()), None, 1, true)
        );
    }

    async fn hold_local_port_in_the_store(fixture: &Fixture, port: u16) {
        fixture
            .engine
            .create_tunnel(engine::NewTunnel {
                host: test_support::ALIAS.to_owned(),
                kind: engine::TunnelKind::Local,
                listen_port: port,
                listen_address: Some("127.0.0.1".to_owned()),
                target_host: None,
                target_port: Some(port + 1),
                tags: Vec::new(),
                open: engine::OpenOptions::default(),
                standby: None,
            })
            .await
            .unwrap();
    }

    #[tokio::test]
    async fn should_not_open_the_browser_when_nothing_listens_on_the_application_port() {
        let web_port = free_port().await;
        let fixture =
            devslot_fixture(&devslot_listing(web_port), RecordingLauncher::succeeding()).await;
        hold_local_port_in_the_store(&fixture, web_port).await;

        let result = devslot_up_result(&fixture, DEVSLOT_INSTANCE, true).await;

        assert_eq!(
            (
                result.started.len(),
                result.app_not_answering,
                result.opened,
                result.open_error,
                fixture.program_launcher.opened_urls()
            ),
            (1, true, None, None, Vec::<String>::new())
        );
    }

    #[tokio::test]
    async fn should_open_the_browser_when_the_application_port_answers() {
        let echo = EchoServer::start().await;
        let fixture =
            devslot_fixture(&devslot_listing(echo.port), RecordingLauncher::succeeding()).await;

        let result = devslot_up_result(&fixture, DEVSLOT_INSTANCE, true).await;

        assert_eq!(
            (
                result.app_not_answering,
                result.opened.is_some(),
                fixture.program_launcher.opened_urls().len()
            ),
            (false, true, 1)
        );
    }

    #[tokio::test]
    async fn should_not_test_the_application_port_when_opening_is_not_asked() {
        let web_port = free_port().await;
        let fixture =
            devslot_fixture(&devslot_listing(web_port), RecordingLauncher::succeeding()).await;
        hold_local_port_in_the_store(&fixture, web_port).await;

        let result = devslot_up_result(&fixture, DEVSLOT_INSTANCE, false).await;

        assert_eq!(
            (
                result.app_not_answering,
                fixture.program_launcher.opened_urls()
            ),
            (false, Vec::<String>::new())
        );
    }

    #[tokio::test]
    async fn should_not_open_the_browser_when_opening_is_not_asked() {
        let fixture = devslot_fixture(
            &devslot_listing(free_port().await),
            RecordingLauncher::succeeding(),
        )
        .await;

        let result = devslot_up_result(&fixture, DEVSLOT_INSTANCE, false).await;

        assert_eq!(
            (
                result.started.len(),
                result.opened,
                fixture.program_launcher.opened_urls()
            ),
            (1, None, Vec::<String>::new())
        );
    }

    #[tokio::test]
    async fn should_report_the_open_error_without_failing_when_the_browser_cannot_be_launched() {
        let fixture = devslot_fixture(
            &devslot_listing(free_port().await),
            RecordingLauncher::failing(),
        )
        .await;

        let result = devslot_up_result(&fixture, DEVSLOT_INSTANCE, true).await;

        assert_eq!(
            (
                result.started.len(),
                result.opened,
                result.open_error.is_some()
            ),
            (1, None, true)
        );
    }

    #[tokio::test]
    async fn should_answer_not_found_when_the_host_alias_is_unknown() {
        let fixture = fixture();

        let error = fixture
            .handler
            .dispatch(
                None,
                devslot_up_request("unknown-host", DEVSLOT_INSTANCE, true),
            )
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::NotFound);
    }

    #[tokio::test]
    async fn should_answer_instance_not_found_with_both_names_when_the_host_does_not_list_it() {
        let fixture = devslot_fixture(
            &devslot_listing(free_port().await),
            RecordingLauncher::succeeding(),
        )
        .await;

        let error = fixture
            .handler
            .dispatch(
                None,
                devslot_up_request(test_support::ALIAS, "web-shop-zzzz", true),
            )
            .await
            .unwrap_err();

        assert_eq!(
            (error.code, error.data),
            (
                ErrorCode::DevslotInstanceNotFound,
                Some(serde_json::json!({"host": test_support::ALIAS, "instance": "web-shop-zzzz"}))
            )
        );
    }

    #[test]
    fn should_reject_the_request_when_the_instance_is_longer_than_255_characters() {
        let line = format!(
            r#"{{"id":1,"method":"devslot.up","params":{{"host":"vega","instance":{{"name":"{}"}},"open":true}}}}"#,
            "a".repeat(256)
        );

        let rejection = ipc::protocol::RequestEnvelope::parse(line.as_bytes()).unwrap_err();

        assert_eq!(rejection.error.code, ErrorCode::InvalidRequest);
    }

    #[tokio::test]
    async fn should_answer_an_instance_that_is_not_listed_even_when_the_listing_is_empty() {
        let fixture = devslot_fixture(
            r#"{"version":1,"instances":[]}"#,
            RecordingLauncher::succeeding(),
        )
        .await;

        let error = fixture
            .handler
            .dispatch(
                None,
                devslot_up_request(test_support::ALIAS, DEVSLOT_INSTANCE, true),
            )
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::DevslotInstanceNotFound);
    }

    fn devslot_link_request(host: &str, instance: &str) -> Request {
        Request::DevslotOpenLink(ipc::protocol::DevslotOpenLinkParams {
            host: ipc::protocol::DevslotHostName::parse(host).unwrap(),
            instance: ipc::protocol::DevslotInstanceRefDto::Name(
                ipc::protocol::DevslotInstanceName::parse(instance).unwrap(),
            ),
        })
    }

    async fn devslot_link_answer(
        fixture: &Fixture,
        instance: &str,
    ) -> Result<ipc::protocol::DevslotOpenLinkResultDto, IpcError> {
        let response = fixture
            .handler
            .dispatch(None, devslot_link_request(test_support::ALIAS, instance))
            .await?;
        match response {
            ResponsePayload::DevslotOpenLink(answer) => Ok(answer),
            other => panic!("expected a devslot.open_link answer, got {other:?}"),
        }
    }

    fn needs_confirmation_of(
        reason: ipc::protocol::DevslotConfirmationReasonDto,
    ) -> ipc::protocol::DevslotOpenLinkResultDto {
        ipc::protocol::DevslotOpenLinkResultDto::NeedsConfirmation { reason }
    }

    async fn trusted_devslot_fixture(web_port: u16) -> Fixture {
        let fixture =
            devslot_fixture(&devslot_listing(web_port), RecordingLauncher::succeeding()).await;
        fixture
            .engine
            .trust_devslot_host(test_support::ALIAS)
            .await
            .unwrap();
        fixture
    }

    #[tokio::test]
    async fn should_ask_for_a_confirmation_and_connect_to_nothing_when_the_host_is_not_trusted() {
        let fixture = devslot_fixture(
            &devslot_listing(free_port().await),
            RecordingLauncher::succeeding(),
        )
        .await;

        let answer = devslot_link_answer(&fixture, DEVSLOT_INSTANCE)
            .await
            .unwrap();

        assert_eq!(
            (
                answer,
                fixture.engine.snapshot().tunnels.len(),
                fixture.program_launcher.opened_urls().len()
            ),
            (
                needs_confirmation_of(ipc::protocol::DevslotConfirmationReasonDto::Untrusted),
                0,
                0
            )
        );
    }

    #[tokio::test]
    async fn should_open_the_instance_and_list_the_created_tunnel_when_the_host_is_trusted() {
        let fixture = trusted_devslot_fixture(free_port().await).await;

        let answer = devslot_link_answer(&fixture, DEVSLOT_INSTANCE)
            .await
            .unwrap();

        let ipc::protocol::DevslotOpenLinkResultDto::Opened { result } = answer else {
            panic!("expected the instance to open, got {answer:?}");
        };
        let tunnel_ids: Vec<String> = fixture
            .engine
            .snapshot()
            .tunnels
            .iter()
            .map(|tunnel| tunnel.definition.id.to_string())
            .collect();
        assert_eq!(
            (
                result.created_tunnel_ids.len(),
                result.created_tunnel_ids == tunnel_ids,
                fixture.program_launcher.opened_urls().len()
            ),
            (1, true, 1)
        );
    }

    #[tokio::test]
    async fn should_answer_not_found_without_connecting_when_a_trusted_host_left_the_ssh_config() {
        let fixture = fixture();
        fixture
            .engine
            .trust_devslot_host("gone-host")
            .await
            .unwrap();

        let error = fixture
            .handler
            .dispatch(None, devslot_link_request("gone-host", DEVSLOT_INSTANCE))
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::NotFound);
    }

    #[tokio::test]
    async fn should_ask_for_a_confirmation_when_the_fourth_link_comes_within_a_minute() {
        let fixture = trusted_devslot_fixture(free_port().await).await;
        for _ in 0..3 {
            devslot_link_answer(&fixture, DEVSLOT_INSTANCE)
                .await
                .unwrap();
        }

        let answer = devslot_link_answer(&fixture, DEVSLOT_INSTANCE)
            .await
            .unwrap();

        assert_eq!(
            answer,
            needs_confirmation_of(ipc::protocol::DevslotConfirmationReasonDto::RateLimited)
        );
    }

    #[tokio::test]
    async fn should_count_the_links_that_fail_when_the_host_is_limited() {
        let fixture = trusted_devslot_fixture(free_port().await).await;
        for _ in 0..3 {
            let error = devslot_link_answer(&fixture, "web-shop-zzzz")
                .await
                .unwrap_err();
            assert_eq!(error.code, ErrorCode::DevslotInstanceNotFound);
        }

        let answer = devslot_link_answer(&fixture, DEVSLOT_INSTANCE)
            .await
            .unwrap();

        assert_eq!(
            answer,
            needs_confirmation_of(ipc::protocol::DevslotConfirmationReasonDto::RateLimited)
        );
    }

    #[tokio::test]
    async fn should_ask_for_a_confirmation_when_the_tunnels_would_listen_beyond_this_computer() {
        let fixture = trusted_devslot_fixture(free_port().await).await;
        let settings = engine::Settings {
            default_bind_address: "0.0.0.0".to_owned(),
            ..fixture.engine.snapshot().settings
        };
        fixture
            .engine
            .update_configuration(settings, Vec::new())
            .await
            .unwrap();

        let answer = devslot_link_answer(&fixture, DEVSLOT_INSTANCE)
            .await
            .unwrap();

        assert_eq!(
            (answer, fixture.engine.snapshot().tunnels.len()),
            (
                needs_confirmation_of(ipc::protocol::DevslotConfirmationReasonDto::NotLoopback),
                0
            )
        );
    }

    #[tokio::test]
    async fn should_not_count_a_link_that_needs_a_confirmation_against_the_limit() {
        let fixture = devslot_fixture(
            &devslot_listing(free_port().await),
            RecordingLauncher::succeeding(),
        )
        .await;
        for _ in 0..4 {
            devslot_link_answer(&fixture, DEVSLOT_INSTANCE)
                .await
                .unwrap();
        }
        fixture
            .engine
            .trust_devslot_host(test_support::ALIAS)
            .await
            .unwrap();

        let answer = devslot_link_answer(&fixture, DEVSLOT_INSTANCE)
            .await
            .unwrap();

        assert!(matches!(
            answer,
            ipc::protocol::DevslotOpenLinkResultDto::Opened { .. }
        ));
    }

    #[tokio::test]
    async fn should_list_the_trusted_host_in_the_snapshot_and_forget_it_when_it_is_revoked() {
        let fixture = ssh_fixture(RecordingLauncher::succeeding()).await;
        let host = ipc::protocol::DevslotHostName::parse(test_support::ALIAS).unwrap();
        fixture
            .handler
            .dispatch(
                None,
                Request::DevslotTrustHost(ipc::protocol::DevslotTrustParams { host: host.clone() }),
            )
            .await
            .unwrap();
        let trusted = fixture.engine.snapshot().devslot_trusted_hosts;

        fixture
            .handler
            .dispatch(
                None,
                Request::DevslotUntrustHost(ipc::protocol::DevslotTrustParams { host }),
            )
            .await
            .unwrap();

        assert_eq!(
            (trusted, fixture.engine.snapshot().devslot_trusted_hosts),
            (vec![test_support::ALIAS.to_owned()], Vec::new())
        );
    }

    #[tokio::test]
    async fn should_answer_not_found_when_trusting_a_host_that_is_not_in_the_ssh_config() {
        let fixture = fixture();

        let error = fixture
            .handler
            .dispatch(
                None,
                Request::DevslotTrustHost(ipc::protocol::DevslotTrustParams {
                    host: ipc::protocol::DevslotHostName::parse("unknown-host").unwrap(),
                }),
            )
            .await
            .unwrap_err();

        assert_eq!(
            (error.code, fixture.engine.devslot_trusted_hosts()),
            (ErrorCode::NotFound, Vec::new())
        );
    }

    #[tokio::test]
    async fn should_answer_invalid_state_when_adopting_a_tunnel_that_is_not_external() {
        let fixture = fixture();
        let tunnel = created_tunnel(&fixture, free_port().await).await;

        let error = fixture
            .handler
            .dispatch(
                None,
                Request::ExternalAdopt(TunnelIdParams {
                    id: tunnel.definition.id,
                }),
            )
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::InvalidState);
    }

    #[tokio::test]
    async fn should_answer_not_found_when_killing_an_unreported_process() {
        let fixture = fixture();

        let error = fixture
            .handler
            .dispatch(None, Request::ExternalKill(ProcessParams { pid: 4242 }))
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::NotFound);
    }

    #[tokio::test]
    async fn should_answer_not_found_when_ignoring_an_unreported_process() {
        let fixture = fixture();

        let error = fixture
            .handler
            .dispatch(None, Request::ExternalIgnore(ProcessParams { pid: 4242 }))
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::NotFound);
    }

    #[test]
    fn should_answer_kill_failed_when_the_process_is_still_running() {
        assert_eq!(
            engine_error_to_ipc(EngineError::ProcessStillRunning(1)).code,
            ErrorCode::KillFailed
        );
    }

    #[test]
    fn should_answer_kill_failed_when_the_termination_is_refused() {
        let error = EngineError::Terminate(engine::TerminateError::Refused { pid: 1 });

        assert_eq!(engine_error_to_ipc(error).code, ErrorCode::KillFailed);
    }

    #[test]
    fn should_answer_internal_when_the_port_scan_fails() {
        let error = EngineError::PortScan(engine::ScanError::ListeningSockets {
            message: "denied".to_owned(),
        });

        assert_eq!(engine_error_to_ipc(error).code, ErrorCode::Internal);
    }

    #[test]
    fn should_answer_not_found_when_the_launcher_is_unknown() {
        let error = EngineError::UnknownLauncher {
            host: "nova".to_owned(),
            name: "Editor".to_owned(),
        };

        assert_eq!(engine_error_to_ipc(error).code, ErrorCode::NotFound);
    }

    #[test]
    fn should_answer_invalid_state_when_the_server_refuses_x11_forwarding() {
        let error = EngineError::X11(X11Error::Refused);

        assert_eq!(engine_error_to_ipc(error).code, ErrorCode::InvalidState);
    }

    #[test]
    fn should_answer_invalid_state_when_no_local_display_is_known() {
        let error = EngineError::X11(X11Error::NoLocalDisplay);

        assert_eq!(engine_error_to_ipc(error).code, ErrorCode::InvalidState);
    }

    #[test]
    fn should_answer_invalid_state_when_no_x_server_is_installed() {
        let error = EngineError::X11(X11Error::NoLocalServer);

        assert_eq!(engine_error_to_ipc(error).code, ErrorCode::InvalidState);
    }

    #[test]
    fn should_answer_invalid_state_when_the_display_is_not_on_this_machine() {
        let error = EngineError::X11(X11Error::ServerDisplayNotLocal {
            display: "workstation:6000".to_owned(),
        });

        assert_eq!(engine_error_to_ipc(error).code, ErrorCode::InvalidState);
    }

    #[test]
    fn should_answer_internal_when_the_x_server_did_not_start() {
        let error = EngineError::X11(X11Error::ServerDidNotStart {
            server: "VcXsrv".to_owned(),
            display: "127.0.0.1:6000".to_owned(),
        });

        assert_eq!(engine_error_to_ipc(error).code, ErrorCode::Internal);
    }

    #[test]
    fn should_answer_internal_when_the_x11_channel_closes() {
        let error = EngineError::X11(X11Error::ChannelClosed);

        assert_eq!(engine_error_to_ipc(error).code, ErrorCode::Internal);
    }

    #[tokio::test]
    async fn should_answer_not_found_when_launching_an_unknown_x11_launcher() {
        let fixture = fixture();

        let error = fixture
            .handler
            .dispatch(
                None,
                Request::X11Launch(X11LaunchParams {
                    host: "dead".to_owned(),
                    name: "Missing".to_owned(),
                }),
            )
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::NotFound);
    }

    async fn start_x11_and_wait_until_running(fixture: &Fixture) {
        let response = fixture
            .handler
            .dispatch(
                None,
                Request::X11Start(X11HostParams {
                    host: "dead".to_owned(),
                }),
            )
            .await;
        assert!(response.is_ok());
        let deadline = tokio::time::Instant::now() + WAIT;
        while fixture.engine.active_x11_count() == 0 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the anchor never started"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    #[tokio::test]
    async fn should_list_the_anchor_when_x11_is_started() {
        let fixture = fixture();
        start_x11_and_wait_until_running(&fixture).await;

        let response = fixture
            .handler
            .dispatch(None, Request::StateSnapshot {})
            .await
            .unwrap();

        match response {
            ResponsePayload::Snapshot(snapshot) => assert_eq!(snapshot.x11_anchors.len(), 1),
            other => panic!("expected a snapshot, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn should_stop_the_anchor_when_x11_is_stopped() {
        let fixture = fixture();
        start_x11_and_wait_until_running(&fixture).await;

        let response = fixture
            .handler
            .dispatch(
                None,
                Request::X11Stop(X11HostParams {
                    host: "dead".to_owned(),
                }),
            )
            .await;

        assert!(response.is_ok());
        let deadline = tokio::time::Instant::now() + WAIT;
        while fixture.engine.active_x11_count() > 0 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the anchor never stopped"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    #[tokio::test]
    async fn should_refuse_to_quit_with_the_count_when_an_x11_anchor_runs_and_force_is_off() {
        let fixture = fixture();
        start_x11_and_wait_until_running(&fixture).await;

        let error = fixture
            .handler
            .dispatch(None, Request::DaemonQuit(QuitParams { force: false }))
            .await
            .unwrap_err();

        assert_eq!(
            (error.code, error.data),
            (ErrorCode::TunnelsRunning, Some(serde_json::json!(1)))
        );
    }

    #[tokio::test]
    async fn should_launch_the_ui_when_asked_to_show_it_and_none_is_connected() {
        let fixture = fixture();

        fixture
            .handler
            .dispatch(None, Request::UiShow {})
            .await
            .unwrap();

        assert_eq!(fixture.launcher.launch_count(), 1);
    }

    #[tokio::test]
    async fn should_answer_ui_unavailable_when_the_ui_cannot_be_launched() {
        let fixture = fixture_with_launcher(FakeLauncher::failing());

        let error = fixture
            .handler
            .dispatch(None, Request::UiShow {})
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::UiUnavailable);
    }

    #[tokio::test]
    async fn should_report_the_tray_status_when_taking_a_snapshot() {
        let fixture = fixture();
        fixture.tray_status.set(TrayStatus::MissingHost);

        let response = fixture
            .handler
            .dispatch(None, Request::StateSnapshot {})
            .await
            .unwrap();

        let ResponsePayload::Snapshot(snapshot) = response else {
            panic!("expected a snapshot");
        };
        assert_eq!(snapshot.tray, ipc::protocol::TrayStatusDto::MissingHost);
    }

    #[tokio::test]
    async fn should_answer_prompt_not_pending_when_responding_to_an_unknown_prompt() {
        let fixture = fixture();

        let error = fixture
            .handler
            .dispatch(
                None,
                Request::HostKeyRespond(ipc::protocol::HostKeyResponseParams {
                    prompt_id: "ghost".to_owned(),
                    decision: ipc::protocol::HostKeyDecisionDto::Reject,
                }),
            )
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::PromptNotPending);
    }

    #[tokio::test]
    async fn should_request_the_shutdown_when_quitting_without_active_tunnels() {
        let fixture = fixture();

        let response = fixture
            .handler
            .dispatch(None, Request::DaemonQuit(QuitParams { force: false }))
            .await;

        assert!(response.is_ok() && fixture.quit_requested.is_cancelled());
    }

    async fn start_and_wait_until_running(fixture: &Fixture, tunnel: &TunnelDto) {
        fixture
            .handler
            .dispatch(
                None,
                Request::TunnelStart(TunnelIdParams {
                    id: tunnel.definition.id.clone(),
                }),
            )
            .await
            .unwrap();
        let deadline = tokio::time::Instant::now() + WAIT;
        while fixture.engine.active_tunnel_count() == 0 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the tunnel never started"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
    }

    #[tokio::test]
    async fn should_refuse_to_quit_with_the_count_when_tunnels_run_and_force_is_off() {
        let fixture = fixture();
        let tunnel = created_tunnel(&fixture, free_port().await).await;
        start_and_wait_until_running(&fixture, &tunnel).await;

        let error = fixture
            .handler
            .dispatch(None, Request::DaemonQuit(QuitParams { force: false }))
            .await
            .unwrap_err();

        assert_eq!(
            (
                error.code,
                error.data,
                fixture.quit_requested.is_cancelled()
            ),
            (ErrorCode::TunnelsRunning, Some(serde_json::json!(1)), false)
        );
    }

    #[tokio::test]
    async fn should_request_the_shutdown_when_tunnels_run_and_force_is_on() {
        let fixture = fixture();
        let tunnel = created_tunnel(&fixture, free_port().await).await;
        start_and_wait_until_running(&fixture, &tunnel).await;

        let response = fixture
            .handler
            .dispatch(None, Request::DaemonQuit(QuitParams { force: true }))
            .await;

        assert!(response.is_ok() && fixture.quit_requested.is_cancelled());
    }

    #[tokio::test]
    async fn should_play_the_requested_sound_when_a_preview_is_requested() {
        let fixture = fixture();

        let response = fixture
            .handler
            .dispatch(
                None,
                Request::SettingsPreviewSound(PreviewSoundParams {
                    sound: StandbySoundDto::Chime,
                    event: SoundEventDto::WakeFailed,
                    volume: Some(35),
                }),
            )
            .await;

        assert_eq!(
            (
                response,
                fixture.sound_player.played.lock().unwrap().clone()
            ),
            (
                Ok(ResponsePayload::empty()),
                vec![(StandbySound::Chime, SoundEvent::WakeFailed, 35)]
            )
        );
    }

    #[tokio::test]
    async fn should_preview_at_the_saved_volume_when_no_volume_is_given() {
        let fixture = fixture();

        fixture
            .handler
            .dispatch(
                None,
                Request::SettingsPreviewSound(PreviewSoundParams {
                    sound: StandbySoundDto::Pluck,
                    event: SoundEventDto::Woke,
                    volume: None,
                }),
            )
            .await
            .unwrap();

        assert_eq!(
            fixture.sound_player.played.lock().unwrap().clone(),
            vec![(StandbySound::Pluck, SoundEvent::Woke, 50)]
        );
    }

    #[tokio::test]
    async fn should_apply_the_settings_when_they_are_updated_through_the_store() {
        let fixture = fixture();
        let mut settings = settings_to_dto_of(&fixture);
        settings.keepalive_max = 9;

        fixture
            .handler
            .dispatch(None, settings_update_request(settings, Vec::new()))
            .await
            .unwrap();

        let deadline = tokio::time::Instant::now() + WAIT;
        while fixture.engine.snapshot().settings.keepalive_max != 9 {
            assert!(
                tokio::time::Instant::now() < deadline,
                "the engine never applied the settings"
            );
            tokio::time::sleep(POLL_INTERVAL).await;
        }
        assert!(
            std::fs::read_to_string(&fixture.store_path)
                .unwrap()
                .contains("keepalive_max = 9")
        );
    }

    fn open_request(id: &str) -> Request {
        Request::TunnelOpen(OpenTunnelParams {
            id: id.to_owned(),
            with: None,
        })
    }

    fn open_with_request(id: &str, with: &str) -> Request {
        Request::TunnelOpen(OpenTunnelParams {
            id: id.to_owned(),
            with: Some(with.to_owned()),
        })
    }

    fn viewer_spec(ports: &[u16]) -> OpenerSpecDto {
        OpenerSpecDto {
            id: "viewer".to_owned(),
            name: "Viewer".to_owned(),
            command: "viewer".to_owned(),
            args: vec!["--host={host}".to_owned(), "--port={port}".to_owned()],
            ports: ports.to_vec(),
        }
    }

    fn settings_update_request(settings: SettingsDto, openers: Vec<OpenerSpecDto>) -> Request {
        Request::SettingsUpdate(SettingsUpdateParams { settings, openers })
    }

    async fn update_openers(fixture: &Fixture, openers: Vec<OpenerSpecDto>) -> Request {
        let request = settings_update_request(settings_to_dto_of(fixture), openers);
        fixture
            .handler
            .dispatch(None, request.clone())
            .await
            .unwrap();
        request
    }

    async fn created_local_tunnel_through_ssh(fixture: &Fixture) -> (TunnelDto, u16) {
        let listen_port = free_port().await;
        let echo_port = fixture.ssh_backend.as_ref().unwrap().echo_port;
        let response = fixture
            .handler
            .dispatch(
                None,
                Request::TunnelCreate(TunnelSpecDto {
                    host: test_support::ALIAS.to_owned(),
                    target_port: Some(echo_port),
                    ..spec(listen_port)
                }),
            )
            .await
            .unwrap();
        match response {
            ResponsePayload::Tunnel(tunnel) => (tunnel, listen_port),
            other => panic!("expected a tunnel, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn should_answer_not_found_when_opening_an_unknown_tunnel() {
        let fixture = fixture();

        let error = fixture
            .handler
            .dispatch(None, open_request(&TunnelId::generate().to_string()))
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::NotFound);
    }

    #[tokio::test]
    async fn should_answer_invalid_state_and_not_launch_when_opening_a_remote_tunnel() {
        let fixture = fixture();
        let created = fixture
            .handler
            .dispatch(
                None,
                Request::TunnelCreate(TunnelSpecDto {
                    kind: TunnelKindDto::Remote,
                    ..spec(free_port().await)
                }),
            )
            .await
            .unwrap();
        let ResponsePayload::Tunnel(tunnel) = created else {
            panic!("expected a tunnel, got {created:?}");
        };

        let error = fixture
            .handler
            .dispatch(None, open_request(&tunnel.definition.id))
            .await
            .unwrap_err();

        assert_eq!(
            (error.code, fixture.program_launcher.opened_urls()),
            (ErrorCode::InvalidState, Vec::<String>::new())
        );
    }

    #[tokio::test]
    async fn should_answer_open_failed_and_not_launch_when_the_tunnel_cannot_start() {
        let fixture = fixture();
        let tunnel = created_tunnel(&fixture, free_port().await).await;

        let error = fixture
            .handler
            .dispatch(None, open_request(&tunnel.definition.id))
            .await
            .unwrap_err();

        assert_eq!(
            (error.code, fixture.program_launcher.opened_urls()),
            (ErrorCode::OpenFailed, Vec::<String>::new())
        );
    }

    #[tokio::test]
    async fn should_start_the_stopped_tunnel_and_open_its_url_when_opening() {
        let fixture = ssh_fixture(RecordingLauncher::succeeding()).await;
        let (tunnel, listen_port) = created_local_tunnel_through_ssh(&fixture).await;

        let response = fixture
            .handler
            .dispatch(None, open_request(&tunnel.definition.id))
            .await
            .unwrap();

        let expected_url = format!("http://localhost:{listen_port}/");
        assert_eq!(
            (response, fixture.program_launcher.opened_urls()),
            (
                ResponsePayload::OpenTunnel(OpenTunnelResult {
                    target: expected_url.clone()
                }),
                vec![expected_url]
            )
        );
    }

    #[tokio::test]
    async fn should_open_the_url_built_from_the_open_options_and_settings() {
        let fixture = ssh_fixture(RecordingLauncher::succeeding()).await;
        let listen_port = free_port().await;
        let echo_port = fixture.ssh_backend.as_ref().unwrap().echo_port;
        let created = fixture
            .handler
            .dispatch(
                None,
                Request::TunnelCreate(TunnelSpecDto {
                    host: test_support::ALIAS.to_owned(),
                    target_port: Some(echo_port),
                    open: OpenOptionsDto {
                        scheme: Some(OpenSchemeDto::Https),
                        path: Some("/admin".to_owned()),
                        host: None,
                        with: None,
                        host_name: None,
                    },
                    ..spec(listen_port)
                }),
            )
            .await
            .unwrap();
        let ResponsePayload::Tunnel(tunnel) = created else {
            panic!("expected a tunnel, got {created:?}");
        };
        let mut settings = settings_to_dto_of(&fixture);
        settings.open_host = OpenHostDto::Ip;
        fixture
            .handler
            .dispatch(None, settings_update_request(settings, Vec::new()))
            .await
            .unwrap();

        fixture
            .handler
            .dispatch(None, open_request(&tunnel.definition.id))
            .await
            .unwrap();

        assert_eq!(
            fixture.program_launcher.opened_urls(),
            vec![format!("https://127.0.0.1:{listen_port}/admin")]
        );
    }

    #[tokio::test]
    async fn should_answer_open_failed_when_the_launch_fails_after_the_tunnel_started() {
        let fixture = ssh_fixture(RecordingLauncher::failing()).await;
        let (tunnel, _) = created_local_tunnel_through_ssh(&fixture).await;

        let error = fixture
            .handler
            .dispatch(None, open_request(&tunnel.definition.id))
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::OpenFailed);
    }

    #[tokio::test]
    async fn should_keep_the_open_options_when_a_tunnel_is_created() {
        let fixture = fixture();
        let open = OpenOptionsDto {
            scheme: Some(OpenSchemeDto::Https),
            path: Some("/admin".to_owned()),
            host: Some(OpenHostDto::Ip),
            with: None,
            host_name: None,
        };

        let created = fixture
            .handler
            .dispatch(
                None,
                Request::TunnelCreate(TunnelSpecDto {
                    open: open.clone(),
                    ..spec(free_port().await)
                }),
            )
            .await
            .unwrap();

        let ResponsePayload::Tunnel(tunnel) = created else {
            panic!("expected a tunnel, got {created:?}");
        };
        assert_eq!(tunnel.definition.spec.open, open);
    }

    #[tokio::test]
    async fn should_reject_an_invalid_open_path_when_a_tunnel_is_created() {
        let fixture = fixture();

        let error = fixture
            .handler
            .dispatch(
                None,
                Request::TunnelCreate(TunnelSpecDto {
                    open: OpenOptionsDto {
                        path: Some("//evil".to_owned()),
                        ..OpenOptionsDto::default()
                    },
                    ..spec(free_port().await)
                }),
            )
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::ValidationFailed);
    }

    #[tokio::test]
    async fn should_apply_the_open_host_setting_when_settings_are_updated() {
        let fixture = fixture();
        let mut settings = settings_to_dto_of(&fixture);
        settings.open_host = OpenHostDto::Ip;

        fixture
            .handler
            .dispatch(None, settings_update_request(settings, Vec::new()))
            .await
            .unwrap();

        assert_eq!(
            fixture.engine.snapshot().settings.open_host,
            engine::OpenHost::Ip
        );
    }

    #[tokio::test]
    async fn should_spawn_the_program_with_the_substituted_arguments_when_opening_with_an_opener() {
        let fixture = ssh_fixture(RecordingLauncher::succeeding()).await;
        let (tunnel, listen_port) = created_local_tunnel_through_ssh(&fixture).await;
        update_openers(&fixture, vec![viewer_spec(&[])]).await;

        let response = fixture
            .handler
            .dispatch(None, open_with_request(&tunnel.definition.id, "viewer"))
            .await
            .unwrap();

        let arguments = vec![
            "--host=localhost".to_owned(),
            format!("--port={listen_port}"),
        ];
        assert_eq!(
            (response, fixture.program_launcher.spawned_programs()),
            (
                ResponsePayload::OpenTunnel(OpenTunnelResult {
                    target: format!("viewer --host=localhost --port={listen_port}")
                }),
                vec![("viewer".to_owned(), arguments)]
            )
        );
    }

    #[tokio::test]
    async fn should_use_the_suggested_opener_when_it_matches_the_target_port() {
        let fixture = ssh_fixture(RecordingLauncher::succeeding()).await;
        let echo_port = fixture.ssh_backend.as_ref().unwrap().echo_port;
        let (tunnel, _) = created_local_tunnel_through_ssh(&fixture).await;
        update_openers(&fixture, vec![viewer_spec(&[echo_port])]).await;

        fixture
            .handler
            .dispatch(None, open_request(&tunnel.definition.id))
            .await
            .unwrap();

        assert_eq!(fixture.program_launcher.spawned_programs().len(), 1);
    }

    #[tokio::test]
    async fn should_open_the_browser_when_it_is_asked_for_although_an_opener_matches() {
        let fixture = ssh_fixture(RecordingLauncher::succeeding()).await;
        let echo_port = fixture.ssh_backend.as_ref().unwrap().echo_port;
        let (tunnel, _) = created_local_tunnel_through_ssh(&fixture).await;
        update_openers(&fixture, vec![viewer_spec(&[echo_port])]).await;

        fixture
            .handler
            .dispatch(None, open_with_request(&tunnel.definition.id, "browser"))
            .await
            .unwrap();

        assert_eq!(
            (
                fixture.program_launcher.opened_urls().len(),
                fixture.program_launcher.spawned_programs().len()
            ),
            (1, 0)
        );
    }

    #[tokio::test]
    async fn should_answer_unknown_opener_with_the_available_ids_and_not_start_the_tunnel() {
        let fixture = fixture();
        let tunnel = created_tunnel(&fixture, free_port().await).await;
        update_openers(&fixture, vec![viewer_spec(&[])]).await;

        let error = fixture
            .handler
            .dispatch(None, open_with_request(&tunnel.definition.id, "ghost"))
            .await
            .unwrap_err();

        assert_eq!(
            (error.code, error.data),
            (
                ErrorCode::UnknownOpener,
                Some(serde_json::json!(["browser", "viewer"]))
            )
        );
    }

    #[tokio::test]
    async fn should_answer_open_failed_naming_the_program_when_it_cannot_be_started() {
        let fixture = ssh_fixture(RecordingLauncher::failing()).await;
        let (tunnel, _) = created_local_tunnel_through_ssh(&fixture).await;
        update_openers(&fixture, vec![viewer_spec(&[])]).await;

        let error = fixture
            .handler
            .dispatch(None, open_with_request(&tunnel.definition.id, "viewer"))
            .await
            .unwrap_err();

        assert!(
            error.code == ErrorCode::OpenFailed && error.message.contains("viewer"),
            "{error:?}"
        );
    }

    #[tokio::test]
    async fn should_answer_the_available_openers_when_updating_them() {
        let fixture = fixture();

        let response = fixture
            .handler
            .dispatch(
                None,
                settings_update_request(settings_to_dto_of(&fixture), vec![viewer_spec(&[5900])]),
            )
            .await
            .unwrap();

        assert_eq!(
            response,
            ResponsePayload::Openers(OpenersResult {
                openers: vec![AvailableOpenerDto {
                    spec: viewer_spec(&[5900]),
                    source: OpenerSourceDto::User
                }]
            })
        );
    }

    #[tokio::test]
    async fn should_answer_validation_failed_when_an_opener_uses_the_reserved_id() {
        let fixture = fixture();

        let error = fixture
            .handler
            .dispatch(
                None,
                settings_update_request(
                    settings_to_dto_of(&fixture),
                    vec![OpenerSpecDto {
                        id: "browser".to_owned(),
                        ..viewer_spec(&[])
                    }],
                ),
            )
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::ValidationFailed);
    }

    #[tokio::test]
    async fn should_leave_the_settings_unchanged_when_an_opener_is_invalid() {
        let fixture = fixture();
        let mut settings = settings_to_dto_of(&fixture);
        settings.keepalive_max = 9;

        let error = fixture
            .handler
            .dispatch(
                None,
                settings_update_request(
                    settings,
                    vec![OpenerSpecDto {
                        id: "browser".to_owned(),
                        ..viewer_spec(&[])
                    }],
                ),
            )
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::ValidationFailed);
        assert_ne!(fixture.engine.snapshot().settings.keepalive_max, 9);
        assert!(!fixture.store_path.exists());
    }

    #[tokio::test]
    async fn should_answer_the_default_opener_and_the_openers_in_the_snapshot() {
        let fixture = fixture();
        let tunnel = created_tunnel(&fixture, free_port().await).await;
        let target_port = tunnel.definition.spec.listen_port;
        update_openers(&fixture, vec![viewer_spec(&[target_port])]).await;

        let response = fixture
            .handler
            .dispatch(None, Request::StateSnapshot {})
            .await
            .unwrap();

        let ResponsePayload::Snapshot(snapshot) = response else {
            panic!("expected a snapshot, got {response:?}");
        };
        assert_eq!(
            (
                snapshot.openers.len(),
                snapshot.tunnels[0].default_opener.id.clone()
            ),
            (1, "viewer".to_owned())
        );
    }

    fn temporary_spec(listen_port: u16) -> ipc::protocol::TemporaryTunnelSpecDto {
        ipc::protocol::TemporaryTunnelSpecDto {
            host: "dead".to_owned(),
            kind: TunnelKindDto::Local,
            listen_port,
            listen_address: None,
            target_host: None,
            target_port: None,
            open: ipc::protocol::OpenOptionsDto::default(),
            devslot: None,
        }
    }

    async fn started_temporary_tunnel(fixture: &Fixture, listen_port: u16) -> TunnelDto {
        let response = fixture
            .handler
            .dispatch(
                None,
                Request::TunnelStartTemporary(temporary_spec(listen_port)),
            )
            .await
            .unwrap();
        match response {
            ResponsePayload::Tunnel(tunnel) => tunnel,
            other => panic!("expected a tunnel, got {other:?}"),
        }
    }

    fn tunnel_id_params(tunnel: &TunnelDto) -> TunnelIdParams {
        TunnelIdParams {
            id: tunnel.definition.id.clone(),
        }
    }

    #[tokio::test]
    async fn should_answer_a_temporary_tunnel_and_not_save_it_when_one_is_started() {
        let fixture = fixture();

        let tunnel = started_temporary_tunnel(&fixture, free_port().await).await;

        assert!(tunnel.is_temporary);
        assert!(
            !std::fs::read_to_string(&fixture.store_path)
                .unwrap_or_default()
                .contains("[[tunnels]]")
        );
    }

    #[tokio::test]
    async fn should_answer_validation_failed_when_a_temporary_tunnel_is_invalid() {
        let fixture = fixture();

        let error = fixture
            .handler
            .dispatch(None, Request::TunnelStartTemporary(temporary_spec(0)))
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::ValidationFailed);
    }

    #[tokio::test]
    async fn should_remove_the_tunnel_when_a_temporary_tunnel_is_stopped() {
        let fixture = fixture();
        let tunnel = started_temporary_tunnel(&fixture, free_port().await).await;

        fixture
            .handler
            .dispatch(None, Request::TunnelStop(tunnel_id_params(&tunnel)))
            .await
            .unwrap();

        assert_eq!(fixture.engine.snapshot().tunnels, Vec::new());
    }

    #[tokio::test]
    async fn should_save_the_tunnel_when_a_temporary_tunnel_is_persisted() {
        let fixture = fixture();
        let port = free_port().await;
        let tunnel = started_temporary_tunnel(&fixture, port).await;

        fixture
            .handler
            .dispatch(None, Request::TunnelPersist(tunnel_id_params(&tunnel)))
            .await
            .unwrap();

        assert!(
            std::fs::read_to_string(&fixture.store_path)
                .unwrap()
                .contains(&format!("listen_port = {port}"))
        );
        assert!(!fixture.engine.snapshot().tunnels[0].is_temporary);
    }

    #[tokio::test]
    async fn should_answer_invalid_state_when_a_saved_tunnel_is_persisted() {
        let fixture = fixture();
        let tunnel = created_tunnel(&fixture, free_port().await).await;

        let error = fixture
            .handler
            .dispatch(None, Request::TunnelPersist(tunnel_id_params(&tunnel)))
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::InvalidState);
    }

    #[tokio::test]
    async fn should_answer_invalid_state_when_the_target_of_a_stopped_tunnel_is_checked() {
        let fixture = fixture();
        let tunnel = created_tunnel(&fixture, free_port().await).await;

        let error = fixture
            .handler
            .dispatch(None, Request::TunnelCheckTarget(tunnel_id_params(&tunnel)))
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::InvalidState);
    }

    #[tokio::test]
    async fn should_answer_not_found_when_the_target_of_an_unknown_tunnel_is_checked() {
        let fixture = fixture();

        let error = fixture
            .handler
            .dispatch(
                None,
                Request::TunnelCheckTarget(TunnelIdParams {
                    id: TunnelId::generate().to_string(),
                }),
            )
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::NotFound);
    }

    #[tokio::test]
    async fn should_answer_not_found_when_an_unknown_tunnel_is_persisted() {
        let fixture = fixture();

        let error = fixture
            .handler
            .dispatch(
                None,
                Request::TunnelPersist(TunnelIdParams {
                    id: TunnelId::generate().to_string(),
                }),
            )
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::NotFound);
    }

    #[tokio::test]
    async fn should_flag_temporary_tunnels_when_taking_a_snapshot() {
        let fixture = fixture();
        started_temporary_tunnel(&fixture, free_port().await).await;
        created_tunnel(&fixture, free_port().await).await;

        let response = fixture
            .handler
            .dispatch(None, Request::StateSnapshot {})
            .await
            .unwrap();

        let ResponsePayload::Snapshot(snapshot) = response else {
            panic!("expected a snapshot");
        };
        let flags: Vec<bool> = snapshot
            .tunnels
            .iter()
            .map(|tunnel| tunnel.is_temporary)
            .collect();
        assert_eq!(flags, vec![false, true]);
    }

    fn settings_to_dto_of(fixture: &Fixture) -> SettingsDto {
        crate::daemon::mapping::settings_to_dto(&fixture.engine.snapshot().settings)
    }

    fn authentication_failure() -> Arc<engine::ConnectError> {
        Arc::new(engine::ConnectError::Authentication { tried: Vec::new() })
    }

    #[test]
    fn should_answer_connection_failed_with_the_host_when_a_launch_cannot_connect() {
        let error = launch_error_to_ipc(
            EngineError::X11(X11Error::Connect(authentication_failure())),
            "vega",
        );

        assert_eq!(
            (error.code, error.data, error.message),
            (
                ErrorCode::ConnectionFailed,
                Some(serde_json::json!({"host": "vega"})),
                authentication_failure().to_string()
            )
        );
    }

    #[test]
    fn should_keep_the_other_launch_failures_as_they_are() {
        let error = launch_error_to_ipc(EngineError::X11(X11Error::Refused), "vega");

        assert_eq!(error.code, ErrorCode::InvalidState);
    }

    #[test]
    fn should_answer_connection_failed_when_discovering_cannot_connect() {
        let error = engine_error_to_ipc(EngineError::Devslot(engine::DevslotError::Connect {
            host: "vega".to_owned(),
            source: authentication_failure(),
        }));

        assert_eq!(
            (error.code, error.data),
            (
                ErrorCode::ConnectionFailed,
                Some(serde_json::json!({"host": "vega"}))
            )
        );
    }

    #[tokio::test]
    async fn should_answer_not_found_when_discovering_on_an_alias_the_ssh_config_lacks() {
        let fixture = fixture();

        let error = fixture
            .handler
            .dispatch(
                None,
                Request::DevslotDiscover(ipc::protocol::HostParams {
                    host: "nowhere".to_owned(),
                }),
            )
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::NotFound);
    }

    #[tokio::test]
    async fn should_answer_not_found_when_resyncing_on_an_alias_the_ssh_config_lacks() {
        let fixture = fixture();

        let error = fixture
            .handler
            .dispatch(
                None,
                Request::DevslotResync(ipc::protocol::DevslotResyncParams {
                    host: "nowhere".to_owned(),
                    tunnels: Vec::new(),
                }),
            )
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::NotFound);
    }

    #[tokio::test]
    async fn should_answer_connection_failed_when_discovering_on_a_known_alias_that_is_unreachable()
    {
        let fixture = fixture();

        let error = fixture
            .handler
            .dispatch(
                None,
                Request::DevslotDiscover(ipc::protocol::HostParams {
                    host: "dead".to_owned(),
                }),
            )
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::ConnectionFailed);
    }

    #[tokio::test]
    async fn should_count_a_tunnel_as_removed_when_resyncing_one_that_no_longer_exists() {
        let fixture = fixture();
        let definition = ipc::protocol::TunnelDefinitionDto {
            id: "01J9ZK3Q8M5N7R2T4V6X8Y0ABC".to_owned(),
            spec: ipc::protocol::TunnelSpecDto {
                host: "dead".to_owned(),
                kind: TunnelKindDto::Local,
                listen_port: 20050,
                listen_address: None,
                target_host: None,
                target_port: None,
                tags: vec!["devslot".to_owned()],
                open: OpenOptionsDto::default(),
                standby: None,
            },
        };

        let response = fixture
            .handler
            .dispatch(
                None,
                Request::DevslotResync(ipc::protocol::DevslotResyncParams {
                    host: "dead".to_owned(),
                    tunnels: vec![ipc::protocol::DevslotResyncTunnelDto {
                        id: definition.id.clone(),
                        definition,
                        is_temporary: false,
                    }],
                }),
            )
            .await
            .unwrap();

        let ResponsePayload::DevslotResync(result) = response else {
            panic!("expected a resync result");
        };
        assert_eq!(
            (result.removed, result.skipped),
            (vec!["01J9ZK3Q8M5N7R2T4V6X8Y0ABC".to_owned()], Vec::new())
        );
    }

    #[tokio::test]
    async fn should_keep_the_open_options_and_the_devslot_origin_when_a_temporary_tunnel_is_started()
     {
        let fixture = fixture();
        let mut spec = temporary_spec(free_port().await);
        spec.open.host_name = Some("my-app.localhost".to_owned());
        spec.devslot = Some(ipc::protocol::DevslotOriginDto {
            project_tag: Some("ds-web-shop".to_owned()),
        });

        let response = fixture
            .handler
            .dispatch(None, Request::TunnelStartTemporary(spec))
            .await
            .unwrap();

        let ResponsePayload::Tunnel(tunnel) = response else {
            panic!("expected a tunnel");
        };
        assert_eq!(
            (
                tunnel.definition.spec.open.host_name,
                tunnel.devslot.and_then(|origin| origin.project_tag),
                tunnel.definition.spec.tags
            ),
            (
                Some("my-app.localhost".to_owned()),
                Some("ds-web-shop".to_owned()),
                Vec::new()
            )
        );
    }

    #[tokio::test]
    async fn should_answer_validation_failed_when_a_devslot_project_tag_lacks_the_prefix() {
        let fixture = fixture();
        let mut spec = temporary_spec(free_port().await);
        spec.devslot = Some(ipc::protocol::DevslotOriginDto {
            project_tag: Some("web-shop".to_owned()),
        });

        let error = fixture
            .handler
            .dispatch(None, Request::TunnelStartTemporary(spec))
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::ValidationFailed);
    }

    #[tokio::test]
    async fn should_save_the_devslot_tags_when_a_devslot_temporary_tunnel_is_persisted() {
        let fixture = fixture();
        let mut spec = temporary_spec(free_port().await);
        spec.devslot = Some(ipc::protocol::DevslotOriginDto {
            project_tag: Some("ds-web-shop".to_owned()),
        });
        let response = fixture
            .handler
            .dispatch(None, Request::TunnelStartTemporary(spec))
            .await
            .unwrap();
        let ResponsePayload::Tunnel(tunnel) = response else {
            panic!("expected a tunnel");
        };

        fixture
            .handler
            .dispatch(None, Request::TunnelPersist(tunnel_id_params(&tunnel)))
            .await
            .unwrap();

        assert_eq!(
            fixture.engine.snapshot().tunnels[0].definition.tags,
            vec!["devslot".to_owned(), "ds-web-shop".to_owned()]
        );
    }

    fn import_file(host: &str, port: u16) -> String {
        format!(
            "format = \"tunneler-export\"\nversion = 1\n\n[[tunnels]]\nhost = \"{host}\"\nkind = \"local\"\nlisten_port = {port}\ntags = [\"dev\"]\n"
        )
    }

    fn preview_request(contents: String) -> Request {
        Request::ConfigImportPreview(ipc::protocol::ConfigImportParams {
            contents,
            host_map: std::collections::BTreeMap::new(),
        })
    }

    fn apply_request(contents: String, indexes: Vec<u32>) -> Request {
        Request::ConfigImportApply(ipc::protocol::ConfigImportApplyParams {
            contents,
            host_map: std::collections::BTreeMap::new(),
            indexes,
        })
    }

    async fn previewed_plan(
        fixture: &Fixture,
        contents: String,
    ) -> ipc::protocol::ConfigImportPlanDto {
        let response = fixture
            .handler
            .dispatch(None, preview_request(contents))
            .await
            .unwrap();
        match response {
            ResponsePayload::ConfigImportPlan(plan) => plan,
            other => panic!("expected a plan, got {other:?}"),
        }
    }

    #[tokio::test]
    async fn should_export_the_saved_tunnels_with_their_count_when_exporting() {
        let fixture = fixture();
        created_tunnel(&fixture, free_port().await).await;

        let response = fixture
            .handler
            .dispatch(
                None,
                Request::ConfigExport(ipc::protocol::ConfigExportParams::default()),
            )
            .await
            .unwrap();

        let ResponsePayload::ConfigExport(export) = response else {
            panic!("expected an export");
        };
        assert_eq!(export.tunnel_count, 1);
        assert!(
            export
                .contents
                .starts_with("# Tunneler export (format version 1)")
        );
    }

    #[tokio::test]
    async fn should_export_nothing_when_the_filter_matches_no_tunnel() {
        let fixture = fixture();
        created_tunnel(&fixture, free_port().await).await;

        let response = fixture
            .handler
            .dispatch(
                None,
                Request::ConfigExport(ipc::protocol::ConfigExportParams {
                    hosts: vec!["elsewhere".to_owned()],
                    tags: Vec::new(),
                }),
            )
            .await
            .unwrap();

        let ResponsePayload::ConfigExport(export) = response else {
            panic!("expected an export");
        };
        assert_eq!(export.tunnel_count, 0);
    }

    #[tokio::test]
    async fn should_plan_the_entries_of_the_file_when_previewing_an_import() {
        let fixture = fixture();
        let port = free_port().await;

        let plan = previewed_plan(&fixture, import_file("dead", port)).await;

        assert_eq!(
            (
                plan.entries[0].status.clone(),
                plan.entries[0].selected_by_default,
                plan.entries[0].tunnel.listen_port,
                plan.unknown_hosts
            ),
            (
                ipc::protocol::ConfigImportStatusDto::Importable,
                true,
                port,
                Vec::<String>::new()
            )
        );
    }

    #[tokio::test]
    async fn should_list_the_hosts_missing_from_the_ssh_config_when_previewing_an_import() {
        let fixture = fixture();

        let plan = previewed_plan(&fixture, import_file("ghost", free_port().await)).await;

        assert_eq!(plan.unknown_hosts, vec!["ghost".to_owned()]);
    }

    #[tokio::test]
    async fn should_not_write_anything_when_previewing_an_import() {
        let fixture = fixture();

        previewed_plan(&fixture, import_file("dead", free_port().await)).await;

        assert_eq!(fixture.engine.snapshot().tunnels.len(), 0);
    }

    #[tokio::test]
    async fn should_answer_too_large_before_parsing_when_the_contents_exceed_the_cap() {
        let fixture = fixture();
        let contents = "x".repeat(ipc::protocol::MAX_CONFIG_IMPORT_BYTES + 1);

        let error = fixture
            .handler
            .dispatch(None, preview_request(contents))
            .await
            .unwrap_err();

        assert_eq!(
            (error.code, error.data),
            (
                ErrorCode::InvalidImportFile,
                Some(serde_json::json!({ "reason": "tooLarge", "limit": 262_144 }))
            )
        );
    }

    #[tokio::test]
    async fn should_answer_too_large_when_applying_contents_over_the_cap() {
        let fixture = fixture();
        let contents = "x".repeat(ipc::protocol::MAX_CONFIG_IMPORT_BYTES + 1);

        let error = fixture
            .handler
            .dispatch(None, apply_request(contents, vec![0]))
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::InvalidImportFile);
    }

    #[tokio::test]
    async fn should_answer_invalid_import_file_with_the_line_when_the_file_is_not_toml() {
        let fixture = fixture();

        let error = fixture
            .handler
            .dispatch(None, preview_request("[[tunnels]\nhost = ".to_owned()))
            .await
            .unwrap_err();

        let data = error.data.unwrap();
        assert_eq!(
            (error.code, data["reason"].clone(), data["line"].is_number()),
            (
                ErrorCode::InvalidImportFile,
                serde_json::json!("syntax"),
                true
            )
        );
    }

    #[tokio::test]
    async fn should_answer_unsafe_characters_with_the_entry_and_the_field_when_a_value_has_a_control_character()
     {
        let fixture = fixture();
        let contents = import_file("dead", 3333).replace("\"dev\"", "\"d\\u0007\"");

        let error = fixture
            .handler
            .dispatch(None, preview_request(contents))
            .await
            .unwrap_err();

        assert_eq!(
            (error.code, error.data),
            (
                ErrorCode::InvalidImportFile,
                Some(
                    serde_json::json!({ "reason": "unsafeCharacters", "entry": 0, "field": "tags" })
                )
            )
        );
    }

    #[tokio::test]
    async fn should_add_the_tunnel_stopped_and_report_its_id_when_applying_an_import() {
        let fixture = fixture();
        let port = free_port().await;

        let response = fixture
            .handler
            .dispatch(None, apply_request(import_file("dead", port), vec![0]))
            .await
            .unwrap();

        let ResponsePayload::ConfigImportReport(report) = response else {
            panic!("expected a report");
        };
        let snapshot = fixture.engine.snapshot();
        assert_eq!(
            (
                report.added.len(),
                report.skipped.len(),
                report.added[0].id.clone(),
                snapshot.tunnels[0].definition.listen_port,
                snapshot.tunnels[0].state.clone()
            ),
            (
                1,
                0,
                snapshot.tunnels[0].definition.id.to_string(),
                port,
                engine::TunnelState::Stopped
            )
        );
    }

    #[tokio::test]
    async fn should_skip_the_entry_and_keep_the_saved_tunnel_when_the_route_is_already_configured()
    {
        let fixture = fixture();
        let existing = created_tunnel(&fixture, free_port().await).await;
        let contents = import_file("dead", existing.definition.spec.listen_port);

        let response = fixture
            .handler
            .dispatch(None, apply_request(contents, vec![0]))
            .await
            .unwrap();

        let ResponsePayload::ConfigImportReport(report) = response else {
            panic!("expected a report");
        };
        assert_eq!(
            (
                report.added.len(),
                report.skipped[0].status.clone(),
                fixture.engine.snapshot().tunnels.len()
            ),
            (
                0,
                ipc::protocol::ConfigImportStatusDto::AlreadyConfigured {
                    existing_id: existing.definition.id.clone(),
                    ignored_tags: Vec::new()
                },
                1
            )
        );
    }

    #[tokio::test]
    async fn should_answer_invalid_state_when_applying_while_the_store_on_disk_is_invalid() {
        let fixture = fixture();
        std::fs::write(&fixture.store_path, "[[tunnels]\nbroken").unwrap();

        let error = fixture
            .handler
            .dispatch(
                None,
                apply_request(import_file("dead", free_port().await), vec![0]),
            )
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::InvalidState);
    }

    #[tokio::test]
    async fn should_classify_each_candidate_in_order_when_classifying_imports() {
        let fixture = fixture();
        let existing = created_tunnel(&fixture, free_port().await).await;
        let route = |host: &str, port: u16| ipc::protocol::ImportRouteDto {
            host: host.to_owned(),
            kind: TunnelKindDto::Local,
            listen_port: port,
            listen_address: None,
            target_host: None,
            target_port: None,
        };

        let response = fixture
            .handler
            .dispatch(
                None,
                Request::ImportClassify(ipc::protocol::ImportClassifyParams {
                    candidates: vec![
                        route("dead", existing.definition.spec.listen_port),
                        route("other", existing.definition.spec.listen_port),
                        route("dead", 1),
                    ],
                }),
            )
            .await
            .unwrap();

        let ResponsePayload::ImportClassify(result) = response else {
            panic!("expected a classification");
        };
        assert_eq!(
            result.conflicts,
            vec![
                Some(ipc::protocol::ImportConflictDto::AlreadyConfigured),
                Some(ipc::protocol::ImportConflictDto::ListenConflict {
                    holder_id: existing.definition.id.clone()
                }),
                None,
            ]
        );
    }

    #[tokio::test]
    async fn should_answer_validation_failed_when_resolving_an_alias_that_breaks_the_host_rule() {
        let fixture = fixture();

        let error = fixture
            .handler
            .dispatch(
                None,
                Request::HostsResolve(ipc::protocol::HostParams {
                    host: "-oProxyCommand=touch".to_owned(),
                }),
            )
            .await
            .unwrap_err();

        assert_eq!(error.code, ErrorCode::ValidationFailed);
    }
}
