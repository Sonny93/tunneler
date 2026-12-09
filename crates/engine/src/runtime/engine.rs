use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use thiserror::Error;
use tokio::sync::{broadcast, oneshot, watch};
use tokio::task::JoinHandle;
use tokio::time::{Instant, timeout, timeout_at};
use tracing::warn;

use crate::blocking::run_blocking;
use crate::clock::Clock;
use crate::connector::{Connector, ConnectorDependencies};
use crate::devslot::{
    DevslotDiscovery, DevslotError, DevslotOrigin, DevslotResync, DevslotResyncTunnel,
};
use crate::error::SessionError;
use crate::external::{PortScanner, ScanError, TerminateError, UnmanagedProcess};
use crate::keyring::SecretKeyring;
use crate::openers::{
    AvailableOpener, OpenAction, OpenPlan, PresetPlatform, ProgramLocator, available_openers,
    choose_action, detect_presets, plan_open,
};
use crate::opening::{OpenUrlError, build_open_address};
use crate::passphrase_vault::PassphraseVault;
use crate::runtime::catalog::{Catalog, TunnelFactory, TunnelSnapshot};
use crate::runtime::devslot_listing::DevslotListings;
use crate::runtime::events::{EngineEvent, EventBus};
use crate::runtime::log_buffer::TunnelLogEntry;
use crate::runtime::options::EngineOptions;
use crate::runtime::port_watch::{PortWatch, run_scan_loop};
use crate::runtime::readiness::{Readiness, assess_start, wait_until_ready};
use crate::runtime::reload::run_reload_loop;
use crate::runtime::session_manager::SessionManager;
use crate::runtime::state::{FailureReason, TargetHealth};
use crate::runtime::tag_delete::delete_tag;
use crate::runtime::tag_rename::rename_tag;
use crate::runtime::tunnel_actor::TunnelCommand;
use crate::runtime::x11_anchors::X11Anchors;
use crate::runtime::x11_launcher::X11Launches;
use crate::runtime::x11_state::X11AnchorSnapshot;
use crate::state_tracker::StateTracker;
use crate::store::{
    OpenOptions, Opener, Settings, StateStore, Store, StoreError, TagProblem, TunnelDefinition,
    TunnelId, TunnelKind, X11Launcher, find_tag_problem, validate_tunnel_definition,
    validate_tunnel_host,
};
use crate::transfer::ImportFileError;
use crate::x11::{
    LocalX11Resolver, LocalX11Servers, X11Environment, X11Error, X11Probe, X11ServerControl,
};

/// How long opening a tunnel waits for the detection of the built-in openers
/// before it goes on with the openers already known: a hung mount in the
/// `PATH` must not block the opening.
const OPENER_REFRESH_TIMEOUT: Duration = Duration::from_secs(1);

struct RefreshGuard<'flag>(&'flag watch::Sender<Option<Instant>>);

impl Drop for RefreshGuard<'_> {
    fn drop(&mut self) {
        self.0.send_replace(None);
    }
}

/// Why an engine operation failed.
#[derive(Debug, Error)]
pub enum EngineError {
    /// No tunnel has this id.
    #[error("no tunnel has the id {0}")]
    UnknownTunnel(TunnelId),
    /// No tunnel carries this tag.
    #[error("no tunnel carries the tag \"{0}\"")]
    UnknownTag(String),
    /// The new name of a tag breaks the tag syntax.
    #[error("tag \"{tag}\" is invalid: {problem}")]
    InvalidTag {
        /// The tag.
        tag: String,
        /// What is wrong with it.
        problem: TagProblem,
    },
    /// The store refused or failed to write the change.
    #[error(transparent)]
    Store(#[from] StoreError),
    /// The engine was shut down.
    #[error("the engine was shut down")]
    ShutDown,
    /// The operation applies to saved tunnels, and this one is temporary.
    #[error("the tunnel {0} is temporary")]
    TunnelIsTemporary(TunnelId),
    /// The operation applies to temporary tunnels, and this one is saved.
    #[error("the tunnel {0} is not temporary")]
    TunnelIsNotTemporary(TunnelId),
    /// The tunnel is not provided by an external process.
    #[error("the tunnel {0} is not provided by an external process")]
    NotExternal(TunnelId),
    /// No process with this PID is known to hold a tunnel port.
    #[error("no reported process has the pid {0}")]
    UnknownProcess(u32),
    /// The process could not be asked to terminate.
    #[error(transparent)]
    Terminate(#[from] TerminateError),
    /// The process kept its ports after it was asked to terminate.
    #[error("process {0} still holds its ports after being asked to terminate")]
    ProcessStillRunning(u32),
    /// The listening ports could not be scanned.
    #[error(transparent)]
    PortScan(#[from] ScanError),
    /// The host has no X11 launcher with this name.
    #[error("host {host} has no X11 launcher named \"{name}\"")]
    UnknownLauncher {
        /// The host alias.
        host: String,
        /// The launcher name.
        name: String,
    },
    /// X11 forwarding could not be set up.
    #[error(transparent)]
    X11(#[from] X11Error),
    /// The tunnel is not active, so there is no session to check through.
    #[error("the tunnel {0} is not active")]
    TunnelNotActive(TunnelId),
    /// The tunnel waits in standby, so there is no session to check through.
    #[error("the tunnel {0} is on standby and has no SSH session; a connection wakes it")]
    TunnelOnStandby(TunnelId),
    /// The tunnel was not woken from standby, so it cannot go back to it.
    #[error("the tunnel {0} is not awake: it is not serving from standby")]
    TunnelNotAwake(TunnelId),
    /// The tunnel is a dynamic forward, which has no fixed target.
    #[error("the tunnel {0} has no target to check")]
    TunnelHasNoTarget(TunnelId),
    /// No opener has this id, or it is not available on this machine.
    #[error("no opener \"{id}\" is available; the available ones are: {}", .available.join(", "))]
    UnknownOpener {
        /// The id that was asked for.
        id: String,
        /// The ids that can be used, the browser first.
        available: Vec<String>,
    },
    /// The tunnel has no address to open in a browser.
    #[error(transparent)]
    Open(#[from] OpenUrlError),
    /// The tunnel failed while it was being started.
    #[error("the tunnel failed to start: {0}")]
    TunnelStartFailed(FailureReason),
    /// Another process holds the listening port of the tunnel.
    #[error("another process holds the listening port of the tunnel")]
    TunnelPortConflict,
    /// The project tag of a devslot origin is not a tag starting with `ds-`.
    #[error(
        "the devslot project tag \"{0}\" must be a valid tag that starts with \"ds-\" and fits in 64 bytes"
    )]
    InvalidDevslotProjectTag(String),
    /// The host alias of a trusted devslot host is out of the bounds of a
    /// devslot link.
    #[error("\"{0}\" is not a valid devslot host alias")]
    InvalidDevslotHost(String),
    /// The devslot instances of a host could not be listed.
    #[error(transparent)]
    Devslot(#[from] DevslotError),
    /// The configuration file to import cannot be read or is not acceptable.
    #[error(transparent)]
    InvalidImportFile(#[from] ImportFileError),
    /// The tunnels file on disk is invalid right now, so nothing is written
    /// over it.
    #[error("the tunnels file on disk is invalid: {0}")]
    StoreInvalid(String),
    /// The task that applies a devslot opening ended without a result.
    #[error("the devslot opening ended unexpectedly")]
    DevslotTaskFailed,
    /// The tunnel was stopped while it was being started.
    #[error("the tunnel was stopped while it was starting")]
    TunnelStoppedWhileStarting,
    /// The tunnel could not open its SSH session and is retrying.
    #[error("the tunnel could not connect and is retrying; see its log")]
    TunnelCannotConnect,
    /// The tunnel was not ready in time.
    #[error("the tunnel was not ready after {0:?}")]
    TunnelStartTimedOut(Duration),
    /// The check could not tell whether the target answers.
    #[error("cannot check the target: {0}")]
    TargetCheckFailed(#[source] SessionError),
}

/// What the engine is built from.
pub struct EngineDependencies {
    /// The collaborators that open SSH sessions.
    pub connector: ConnectorDependencies,
    /// Where timestamps come from.
    pub clock: Arc<dyn Clock>,
    /// The persistent configuration. The engine writes tunnel changes to it
    /// and follows external edits of its file.
    pub store: Store,
    /// Where the listening ports and their processes are read from.
    pub port_scanner: Arc<dyn PortScanner>,
    /// Where the local X display and its credentials are read from. Kept
    /// apart from the SSH configuration environment: it reads `$DISPLAY`,
    /// `$XAUTHORITY` and the `Xauthority` location, nothing else.
    pub x11_environment: Arc<dyn X11Environment>,
    /// The X servers installed on this machine, which the engine can start
    /// when the local X display is not running.
    pub x11_servers: Arc<dyn LocalX11Servers>,
    /// Where the tunnels the user wants running and the keyring entries are
    /// remembered between two runs.
    pub state_store: Arc<dyn StateStore>,
    /// The OS keyring that holds remembered passphrases while
    /// `Settings::use_os_keyring` is on; `None` when there is none.
    pub keyring: Option<Arc<dyn SecretKeyring>>,
    /// Where the programs of the built-in openers are looked for; see
    /// [`detect_presets`](crate::detect_presets). The engine looks in the
    /// background once started, and again when asked, see [`Engine::refresh_detected_openers`].
    pub program_locator: Arc<dyn ProgramLocator>,
    /// The operating system the built-in openers are chosen for.
    pub preset_platform: PresetPlatform,
}

/// A tunnel to create; the engine generates its id.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewTunnel {
    /// The `ssh_config` alias the tunnel goes through.
    pub host: String,
    /// The direction of the forward.
    pub kind: TunnelKind,
    /// The port to listen on.
    pub listen_port: u16,
    /// Overrides the default bind address.
    pub listen_address: Option<String>,
    /// The host the traffic is forwarded to; defaults to `127.0.0.1`.
    pub target_host: Option<String>,
    /// The port the traffic is forwarded to; defaults to the listen port.
    pub target_port: Option<u16>,
    /// Free-form labels.
    pub tags: Vec<String>,
    /// How the tunnel is opened in the browser.
    pub open: OpenOptions,
    /// Overrides the standby setting for this tunnel.
    pub standby: Option<bool>,
}

impl NewTunnel {
    pub(crate) fn into_definition(self, id: TunnelId) -> TunnelDefinition {
        TunnelDefinition {
            id,
            host: self.host,
            kind: self.kind,
            listen_port: self.listen_port,
            listen_address: self.listen_address,
            target_host: self.target_host,
            target_port: self.target_port,
            tags: self.tags,
            open: self.open,
            standby: self.standby,
        }
    }
}

/// Everything a client needs to draw the current picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineSnapshot {
    /// The tunnels in configuration order.
    pub tunnels: Vec<TunnelSnapshot>,
    /// The application settings.
    pub settings: Settings,
    /// The `ssh` processes forwarding ports that match no configured tunnel.
    pub externals: Vec<UnmanagedProcess>,
    /// The X11 anchors that are not stopped, sorted by host.
    pub x11_anchors: Vec<X11AnchorSnapshot>,
    /// The saved X11 launchers.
    pub x11_launchers: Vec<X11Launcher>,
    /// The local X display each host overrides in the store, by alias.
    pub x11_host_displays: BTreeMap<String, String>,
    /// The hosts whose devslot links open without a confirmation.
    pub devslot_trusted_hosts: Vec<String>,
    /// The openers that can be used: the ones of the user, then the detected
    /// presets they do not replace.
    pub openers: Vec<AvailableOpener>,
}

pub(crate) struct EngineInner {
    pub(crate) store: Arc<Store>,
    pub(crate) bus: EventBus,
    pub(crate) sessions: SessionManager,
    pub(crate) settings: watch::Sender<Settings>,
    scanning: watch::Sender<bool>,
    pub(crate) port_watch: Arc<PortWatch>,
    x11_anchors: X11Anchors,
    x11_launches: X11Launches,
    x11_server_control: X11ServerControl,
    state: Arc<StateTracker>,
    passphrases: Arc<PassphraseVault>,
    catalog: Mutex<Catalog>,
    pub(crate) mutation: tokio::sync::Mutex<()>,
    /// Serialises the local steps of `devslot_up`. It is taken before
    /// `mutation`, never while holding it, and never across an SSH command.
    pub(crate) devslot_up_lock: tokio::sync::Mutex<()>,
    pub(crate) devslot_listings: DevslotListings,
    tunnel_ready_timeout: Duration,
    pub(crate) remote_command_timeout: Duration,
    program_locator: Arc<dyn ProgramLocator>,
    preset_platform: PresetPlatform,
    detected_openers: Mutex<Vec<Opener>>,
    reload_task: Mutex<Option<JoinHandle<()>>>,
    scan_task: Mutex<Option<JoinHandle<()>>>,
    pub(crate) is_shut_down: AtomicBool,
    is_refreshing: watch::Sender<Option<Instant>>,
}

impl EngineInner {
    pub(crate) fn catalog(&self) -> MutexGuard<'_, Catalog> {
        self.catalog.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn detected_openers(&self) -> MutexGuard<'_, Vec<Opener>> {
        self.detected_openers
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Remembers that the user wants these tunnels running.
    /// Temporary tunnels are never remembered.
    pub(crate) fn record_wanted(&self, ids: &[TunnelId]) {
        self.update_wanted(|running| running.extend(ids.iter().copied()));
    }

    /// Remembers that the user no longer wants these tunnels running.
    pub(crate) fn record_unwanted(&self, ids: &[TunnelId]) {
        self.update_wanted(|running| {
            for id in ids {
                running.remove(id);
            }
        });
    }

    fn update_wanted(&self, change: impl FnOnce(&mut BTreeSet<TunnelId>)) {
        let known: HashSet<TunnelId> = self.catalog().persistent_ids().into_iter().collect();
        self.state.update(|state| {
            change(&mut state.running);
            state.running.retain(|id| known.contains(id));
        });
    }

    pub(crate) async fn persist_tunnels(
        &self,
        tunnels: Vec<TunnelDefinition>,
    ) -> Result<(), StoreError> {
        let mut document = self.store.document();
        document.tunnels = tunnels;
        let store = Arc::clone(&self.store);
        run_blocking(move || store.save(document)).await
    }
}

/// The tunnel runtime: it owns the tunnels, their SSH sessions and the
/// configuration file, and reports what happens through events.
///
/// Cloning is cheap; every clone drives the same engine.
#[derive(Clone)]
pub struct Engine {
    pub(crate) inner: Arc<EngineInner>,
}

impl Engine {
    /// Starts the engine with the tunnels of the store. Every tunnel begins
    /// stopped. Must be called inside a Tokio runtime.
    ///
    /// When the store was read from a hand-written file that lacks tunnel
    /// ids, the generated ids are saved to the file first, so that they stay
    /// the same at the next reload.
    pub fn start(dependencies: EngineDependencies) -> Result<Self, EngineError> {
        Self::start_with_options(dependencies, EngineOptions::default())
    }

    /// Like [`start`](Self::start), with the timing of the runtime tuned.
    #[allow(
        clippy::too_many_lines,
        reason = "the constructor wires every collaborator of the engine in one place"
    )]
    pub fn start_with_options(
        dependencies: EngineDependencies,
        options: EngineOptions,
    ) -> Result<Self, EngineError> {
        let EngineDependencies {
            connector,
            clock,
            store,
            port_scanner,
            x11_environment,
            x11_servers,
            state_store,
            keyring,
            program_locator,
            preset_platform,
        } = dependencies;
        let store = Arc::new(store);
        if store.has_pending_normalization() {
            store.save(store.document())?;
        }
        let document = store.document();
        let watcher = store.watch()?;
        let (settings_sender, settings) = watch::channel(document.settings);
        let (scanning_sender, scanning) = watch::channel(false);
        let port_watch = Arc::new(PortWatch::new(port_scanner));
        let options = options.sanitized();
        let bus = EventBus::new();
        let state = StateTracker::load(state_store);
        let passphrases = Arc::new(PassphraseVault::new(
            keyring,
            settings.clone(),
            Arc::clone(&state),
        ));
        let sessions = SessionManager::new(
            Connector::with_settings(connector, settings.clone())
                .with_timeouts(options.connect_timeouts)
                .with_passphrase_vault(Arc::clone(&passphrases)),
            settings.clone(),
        );
        let x11_resolver = Arc::new(LocalX11Resolver::new(
            Arc::clone(&store),
            settings.clone(),
            x11_environment,
        ));
        let x11_anchors = X11Anchors::new(
            bus.clone(),
            Arc::clone(&clock),
            sessions.clone(),
            Arc::clone(&x11_resolver),
            settings.clone(),
        );
        let x11_server_control = X11ServerControl::new(
            Arc::clone(&x11_resolver),
            x11_servers,
            options.x11_server_start_timeout,
            options.x11_server_poll_interval,
        );
        let x11_launches = X11Launches::new(sessions.clone(), x11_resolver);
        let factory = TunnelFactory {
            bus: bus.clone(),
            clock,
            sessions: sessions.clone(),
            settings,
            options,
            port_watch: Arc::clone(&port_watch),
        };
        let inner = Arc::new(EngineInner {
            store,
            bus,
            sessions,
            settings: settings_sender,
            scanning: scanning_sender,
            port_watch,
            x11_anchors,
            x11_launches,
            x11_server_control,
            state,
            passphrases,
            catalog: Mutex::new(Catalog::new(factory, document.tunnels)),
            mutation: tokio::sync::Mutex::new(()),
            devslot_up_lock: tokio::sync::Mutex::new(()),
            devslot_listings: DevslotListings::default(),
            tunnel_ready_timeout: options.tunnel_ready_timeout,
            remote_command_timeout: options.remote_command_timeout,
            detected_openers: Mutex::new(Vec::new()),
            program_locator,
            preset_platform,
            reload_task: Mutex::new(None),
            scan_task: Mutex::new(None),
            is_shut_down: AtomicBool::new(false),
            is_refreshing: watch::channel(None).0,
        });
        let reload_task = tokio::spawn(run_reload_loop(Arc::downgrade(&inner), watcher));
        *inner
            .reload_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(reload_task);
        let scan_task = tokio::spawn(run_scan_loop(
            Arc::downgrade(&inner),
            scanning,
            options.port_scan_interval,
        ));
        *inner
            .scan_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(scan_task);
        let engine = Self { inner };
        let detection_engine = engine.clone();
        tokio::spawn(async move { detection_engine.refresh_detected_openers().await });
        Ok(engine)
    }

    /// The path of the configuration file the engine reads and writes.
    pub fn config_path(&self) -> &Path {
        self.inner.store.path()
    }

    /// The tunnels with their state, health and metrics, and the settings.
    pub fn snapshot(&self) -> EngineSnapshot {
        let document = self.inner.store.document();
        let x11_host_displays = document
            .hosts
            .iter()
            .filter_map(|(alias, overrides)| Some((alias.clone(), overrides.x11_display.clone()?)))
            .collect();
        EngineSnapshot {
            tunnels: self.inner.catalog().snapshots(),
            settings: self.inner.settings.borrow().clone(),
            externals: self.inner.port_watch.externals(),
            x11_anchors: self.inner.x11_anchors.snapshots(),
            x11_launchers: document.x11_launchers,
            x11_host_displays,
            devslot_trusted_hosts: document.devslot_trusted_hosts,
            openers: available_openers(&self.inner.detected_openers(), &document.openers),
        }
    }

    /// Looks again for the programs of the built-in openers, so that one
    /// installed since the last look is offered and used. Publishes
    /// [`EngineEvent::ConfigReloaded`], the event that tells clients to read
    /// the snapshot again, only when the detected openers changed.
    ///
    /// The look checks many paths on disk: it runs off the async runtime, in
    /// a task that outlives this call. At most one look runs at a time: when
    /// one is already running, this waits for it instead of starting another,
    /// so the list it leaves is the one that look found, but only until that
    /// look is [`OPENER_REFRESH_TIMEOUT`] old. A look older than that is a
    /// hung one: this returns at once and the list held stays as it is.
    /// The engine starts with no detected opener and runs the first look in
    /// the background, so a call right after the start waits for it.
    pub async fn refresh_detected_openers(&self) {
        let is_started = self.inner.is_refreshing.send_if_modified(|started_at| {
            if started_at.is_some() {
                return false;
            }
            *started_at = Some(Instant::now());
            true
        });
        if !is_started {
            self.wait_for_running_detection().await;
            return;
        }
        let engine = self.clone();
        let task = tokio::spawn(async move {
            let _release = RefreshGuard(&engine.inner.is_refreshing);
            let locator = Arc::clone(&engine.inner.program_locator);
            let platform = engine.inner.preset_platform;
            let detected = run_blocking(move || detect_presets(locator.as_ref(), platform)).await;
            let is_changed = engine.replace_detected_openers(detected);
            if is_changed && !engine.inner.is_shut_down.load(Ordering::SeqCst) {
                engine.inner.bus.publish(EngineEvent::ConfigReloaded);
            }
        });
        if task.await.is_err() {
            warn!("the detection of the built-in openers failed");
        }
    }

    pub(crate) async fn wait_for_running_detection(&self) {
        let mut running = self.inner.is_refreshing.subscribe();
        let Some(started_at) = *running.borrow() else {
            return;
        };
        let deadline = started_at + OPENER_REFRESH_TIMEOUT;
        let _ = timeout_at(deadline, running.wait_for(Option::is_none)).await;
    }

    fn replace_detected_openers(&self, detected: Vec<Opener>) -> bool {
        let mut current = self.inner.detected_openers();
        if *current == detected {
            return false;
        }
        *current = detected;
        true
    }

    /// Receives every event from now on. A subscriber that falls more than
    /// 1024 events behind loses the oldest ones.
    pub fn subscribe(&self) -> broadcast::Receiver<EngineEvent> {
        self.inner.bus.subscribe()
    }

    /// Creates a tunnel, saves it to the store and returns its new id. The
    /// tunnel starts stopped.
    pub async fn create_tunnel(&self, new_tunnel: NewTunnel) -> Result<TunnelId, EngineError> {
        let _serialized = self.inner.mutation.lock().await;
        self.ensure_running()?;
        let definition = new_tunnel.into_definition(TunnelId::generate());
        ensure_valid_host(&definition)?;
        let id = definition.id;
        let mut tunnels = self.inner.catalog().persistent_definitions();
        tunnels.push(definition.clone());
        self.inner.persist_tunnels(tunnels).await?;
        self.inner.catalog().add(definition);
        self.inner.bus.publish(EngineEvent::ConfigReloaded);
        Ok(id)
    }

    /// Replaces the definition of the tunnel that has the same id, saves it,
    /// and applies it: a running tunnel restarts when the host, kind or an
    /// address changed, and keeps running when only its name or tags did.
    pub async fn update_tunnel(&self, definition: TunnelDefinition) -> Result<(), EngineError> {
        let _serialized = self.inner.mutation.lock().await;
        self.ensure_running()?;
        if self.inner.catalog().is_temporary(definition.id) {
            return Err(EngineError::TunnelIsTemporary(definition.id));
        }
        let current = self.inner.catalog().persistent_definitions();
        let has_new_host = current
            .iter()
            .find(|existing| existing.id == definition.id)
            .is_some_and(|existing| existing.host != definition.host);
        if has_new_host {
            ensure_valid_host(&definition)?;
        }
        let tunnels: Vec<TunnelDefinition> = current
            .into_iter()
            .map(|existing| {
                if existing.id == definition.id {
                    definition.clone()
                } else {
                    existing
                }
            })
            .collect();
        if !self.inner.catalog().contains(definition.id) {
            return Err(EngineError::UnknownTunnel(definition.id));
        }
        self.inner.persist_tunnels(tunnels).await?;
        self.inner.catalog().replace(definition);
        self.inner.bus.publish(EngineEvent::ConfigReloaded);
        Ok(())
    }

    /// Validates the settings and the openers of the user, replaces both with
    /// one write of the store and applies the settings: new sessions and the
    /// running tunnels see them at once. When either is invalid nothing is
    /// written.
    pub async fn update_configuration(
        &self,
        settings: Settings,
        openers: Vec<Opener>,
    ) -> Result<(), EngineError> {
        let _serialized = self.inner.mutation.lock().await;
        self.ensure_running()?;
        let mut document = self.inner.store.document();
        document.settings = settings.clone();
        document.openers = openers;
        let store = Arc::clone(&self.inner.store);
        run_blocking(move || store.save(document)).await?;
        self.inner.settings.send_replace(settings);
        self.inner.bus.publish(EngineEvent::ConfigReloaded);
        Ok(())
    }

    /// Renames a tag in every tunnel and in `Settings::start_on_launch_tags`
    /// with one write of the store, and returns how many tunnels carried it.
    /// A tunnel that already carries `to` keeps it once. Running tunnels are
    /// not interrupted. Renaming a tag to itself does nothing.
    pub async fn rename_tag(&self, from: &str, to: &str) -> Result<usize, EngineError> {
        if let Some(problem) = find_tag_problem(to) {
            return Err(EngineError::InvalidTag {
                tag: to.to_owned(),
                problem,
            });
        }
        let _serialized = self.inner.mutation.lock().await;
        self.ensure_running()?;
        if self.inner.catalog().ids_with_tag(from).is_empty() {
            return Err(EngineError::UnknownTag(from.to_owned()));
        }
        if from == to {
            return Ok(0);
        }
        let mut document = self.inner.store.document();
        let current = self.inner.catalog().persistent_definitions();
        let renamed = rename_tag(&current, &document.settings.start_on_launch_tags, from, to);
        document.tunnels.clone_from(&renamed.tunnels);
        document.settings.start_on_launch_tags = renamed.start_on_launch_tags;
        let settings = document.settings.clone();
        let store = Arc::clone(&self.inner.store);
        run_blocking(move || store.save(document)).await?;
        self.inner.settings.send_replace(settings);
        for (before, after) in current.iter().zip(renamed.tunnels) {
            if before.tags != after.tags {
                self.inner.catalog().replace(after);
            }
        }
        self.inner.bus.publish(EngineEvent::ConfigReloaded);
        Ok(renamed.renamed_count)
    }

    /// Removes a tag from every tunnel and from `Settings::start_on_launch_tags`
    /// with one write of the store, and returns how many tunnels carried it.
    /// The tunnels are kept and running tunnels are not interrupted.
    pub async fn delete_tag(&self, tag: &str) -> Result<usize, EngineError> {
        let _serialized = self.inner.mutation.lock().await;
        self.ensure_running()?;
        if self.inner.catalog().ids_with_tag(tag).is_empty() {
            return Err(EngineError::UnknownTag(tag.to_owned()));
        }
        let mut document = self.inner.store.document();
        let current = self.inner.catalog().persistent_definitions();
        let deletion = delete_tag(&current, &document.settings.start_on_launch_tags, tag);
        document.tunnels.clone_from(&deletion.tunnels);
        document.settings.start_on_launch_tags = deletion.start_on_launch_tags;
        let settings = document.settings.clone();
        let store = Arc::clone(&self.inner.store);
        run_blocking(move || store.save(document)).await?;
        self.inner.settings.send_replace(settings);
        for (before, after) in current.iter().zip(deletion.tunnels) {
            if before.tags != after.tags {
                self.inner.catalog().replace(after);
            }
        }
        self.inner.bus.publish(EngineEvent::ConfigReloaded);
        Ok(deletion.removed_count)
    }

    /// Stops the tunnel if it runs, removes it and saves the store. A
    /// temporary tunnel is only removed: the store never held it.
    pub async fn delete_tunnel(&self, id: TunnelId) -> Result<(), EngineError> {
        let _serialized = self.inner.mutation.lock().await;
        self.ensure_running()?;
        if !self.inner.catalog().contains(id) {
            return Err(EngineError::UnknownTunnel(id));
        }
        if self.inner.catalog().remove_temporary(id) {
            self.inner.bus.publish(EngineEvent::ConfigReloaded);
            return Ok(());
        }
        let mut tunnels = self.inner.catalog().persistent_definitions();
        tunnels.retain(|definition| definition.id != id);
        self.inner.persist_tunnels(tunnels).await?;
        let stopping = self.inner.catalog().remove(id);
        self.inner.record_unwanted(&[id]);
        if let Some(task) = stopping {
            let _ = task.await;
        }
        self.inner.bus.publish(EngineEvent::ConfigReloaded);
        Ok(())
    }

    /// Starts a tunnel that lives only in the daemon and returns its new id.
    ///
    /// The tunnel is validated like any other, runs like any other, and is
    /// never saved to the store nor remembered in the state file. It is
    /// removed when it is stopped. Its tags are dropped: it has none. Use
    /// [`persist_tunnel`](Self::persist_tunnel) to keep it.
    ///
    /// `devslot` marks a tunnel started from a devslot listing: the mark
    /// stays in the daemon, lets [`resync_devslot`](Self::resync_devslot)
    /// recognise the tunnel, and becomes tags when the tunnel is saved.
    pub async fn start_temporary_tunnel(
        &self,
        new_tunnel: NewTunnel,
        devslot: Option<DevslotOrigin>,
    ) -> Result<TunnelId, EngineError> {
        let _serialized = self.inner.mutation.lock().await;
        self.ensure_running()?;
        if let Some(origin) = devslot.as_ref().filter(|origin| !origin.is_valid()) {
            return Err(EngineError::InvalidDevslotProjectTag(
                origin.project_tag.clone().unwrap_or_default(),
            ));
        }
        let definition = NewTunnel {
            tags: Vec::new(),
            ..new_tunnel
        }
        .into_definition(TunnelId::generate());
        validate_tunnel_definition(&definition).map_err(StoreError::Validation)?;
        ensure_valid_host(&definition)?;
        let id = definition.id;
        {
            let mut catalog = self.inner.catalog();
            catalog.add_temporary(definition, devslot);
            catalog.send(id, TunnelCommand::Start);
        }
        self.inner.bus.publish(EngineEvent::ConfigReloaded);
        Ok(id)
    }

    /// Saves a temporary tunnel to the store with its current definition. It
    /// becomes a regular tunnel and keeps running, without restarting. A
    /// tunnel started from devslot is saved with the tags `devslot` and its
    /// project tag.
    pub async fn persist_tunnel(&self, id: TunnelId) -> Result<(), EngineError> {
        let _serialized = self.inner.mutation.lock().await;
        self.ensure_running()?;
        let (previous, tunnels) = {
            let mut catalog = self.inner.catalog();
            if !catalog.contains(id) {
                return Err(EngineError::UnknownTunnel(id));
            }
            let Some(previous) = catalog.mark_persistent(id) else {
                return Err(EngineError::TunnelIsNotTemporary(id));
            };
            (previous, catalog.persistent_definitions())
        };
        if let Err(error) = self.inner.persist_tunnels(tunnels).await {
            self.inner.catalog().restore_temporary(id, previous);
            return Err(error.into());
        }
        if self.inner.catalog().is_running(id) {
            self.inner.record_wanted(&[id]);
        }
        self.inner.bus.publish(EngineEvent::ConfigReloaded);
        Ok(())
    }

    /// Starts the tunnel. Does nothing when it already runs.
    pub fn start_tunnel(&self, id: TunnelId) -> Result<(), EngineError> {
        self.send(id, TunnelCommand::Start)?;
        self.inner.record_wanted(&[id]);
        Ok(())
    }

    /// How to open the tunnel: the URL for the browser, or the command line
    /// of an opener. `with` picks the opener (`browser` or an id) and wins
    /// over the choice saved in the tunnel; without either, the suggestion for
    /// the target port applies (unless `Settings::open_default` is the
    /// browser), else the browser. Only a local tunnel can be
    /// opened. The built-in openers are detected again first, so that a
    /// viewer installed since the engine started is used.
    pub async fn open_plan(
        &self,
        id: TunnelId,
        with: Option<&str>,
    ) -> Result<OpenPlan, EngineError> {
        self.ensure_running()?;
        if timeout(OPENER_REFRESH_TIMEOUT, self.refresh_detected_openers())
            .await
            .is_err()
        {
            warn!("the detection of the built-in openers is slow: using the openers already known");
        }
        let definition = self
            .tunnel_snapshot(id)
            .ok_or(EngineError::UnknownTunnel(id))?
            .definition;
        let settings = self.inner.settings.borrow().clone();
        let address = build_open_address(&definition, &settings)?;
        let openers = self.snapshot().openers;
        let opener = match choose_action(&definition, with, &openers, settings.open_default)? {
            OpenAction::Browser => None,
            OpenAction::Program(available) => Some(&available.opener),
        };
        Ok(plan_open(opener, &address))
    }

    /// Starts the tunnel when it is not running and waits until it is ready:
    /// `Active`, in `Standby`, or provided by an external process. A tunnel
    /// that is already ready, or reconnecting (its listener is bound),
    /// returns at once.
    ///
    /// Fails when the tunnel fails, is stopped or loses its port while
    /// starting, or is not ready within `EngineOptions::tunnel_ready_timeout`
    /// (a credential prompt may be pending, so it is long).
    pub async fn start_tunnel_and_wait(&self, id: TunnelId) -> Result<(), EngineError> {
        self.ensure_running()?;
        let mut events = self.inner.bus.subscribe();
        let state = self
            .tunnel_snapshot(id)
            .ok_or(EngineError::UnknownTunnel(id))?
            .state;
        match assess_start(&state) {
            Readiness::Ready => return Ok(()),
            Readiness::PortConflict => return Err(EngineError::TunnelPortConflict),
            Readiness::NotReady => {}
        }
        if !state.is_running() {
            self.start_tunnel(id)?;
        }
        wait_until_ready(id, &mut events, self.inner.tunnel_ready_timeout, || {
            self.tunnel_snapshot(id).map(|snapshot| snapshot.state)
        })
        .await
    }

    /// Stops the tunnel. Does nothing when it is already stopped. A temporary
    /// tunnel is removed instead, whatever its state, and clients are told as
    /// for a deletion.
    pub fn stop_tunnel(&self, id: TunnelId) -> Result<(), EngineError> {
        self.ensure_running()?;
        if self.inner.catalog().remove_temporary(id) {
            self.inner.bus.publish(EngineEvent::ConfigReloaded);
            return Ok(());
        }
        self.send(id, TunnelCommand::Stop)?;
        self.inner.record_unwanted(&[id]);
        Ok(())
    }

    /// Stops the tunnel and starts it again; starts it when it was stopped.
    pub fn restart_tunnel(&self, id: TunnelId) -> Result<(), EngineError> {
        self.send(id, TunnelCommand::Restart)
    }

    /// Sends a tunnel woken from standby back to standby and closes its open
    /// connections. Fails when the tunnel is not awake. Not recorded as a
    /// wish of the user: the tunnel keeps running.
    pub fn standby_tunnel(&self, id: TunnelId) -> Result<(), EngineError> {
        self.ensure_running()?;
        let catalog = self.inner.catalog();
        if !catalog.contains(id) {
            return Err(EngineError::UnknownTunnel(id));
        }
        if !catalog.is_awake(id) {
            return Err(EngineError::TunnelNotAwake(id));
        }
        catalog.send(id, TunnelCommand::Sleep);
        Ok(())
    }

    /// Checks once whether the target of an active local or remote tunnel
    /// answers, records the outcome in the health of the tunnel and returns
    /// it. Never runs on its own: every call opens one channel or connection.
    pub async fn check_target(&self, id: TunnelId) -> Result<TargetHealth, EngineError> {
        let (reply, outcome) = oneshot::channel();
        self.send(id, TunnelCommand::CheckTarget(reply))?;
        outcome
            .await
            .unwrap_or(Err(EngineError::TunnelNotActive(id)))
    }

    /// Starts every tunnel carrying the tag and returns their ids.
    pub fn start_tag(&self, tag: &str) -> Result<Vec<TunnelId>, EngineError> {
        let ids = self.send_to_tag(tag, || TunnelCommand::Start)?;
        self.inner.record_wanted(&ids);
        Ok(ids)
    }

    /// Stops every tunnel carrying the tag and returns their ids. Temporary
    /// tunnels carry no tag, so they are never touched.
    pub fn stop_tag(&self, tag: &str) -> Result<Vec<TunnelId>, EngineError> {
        let ids = self.send_to_tag(tag, || TunnelCommand::Stop)?;
        self.inner.record_unwanted(&ids);
        Ok(ids)
    }

    /// Sends the tunnels of the tag that are awake back to standby and
    /// returns their ids. The tunnels that are not awake are left alone. Not
    /// recorded as a wish of the user: the tunnels keep running.
    pub fn standby_tag(&self, tag: &str) -> Result<Vec<TunnelId>, EngineError> {
        self.ensure_running()?;
        let catalog = self.inner.catalog();
        let tagged = catalog.ids_with_tag(tag);
        if tagged.is_empty() {
            return Err(EngineError::UnknownTag(tag.to_owned()));
        }
        let awake: Vec<TunnelId> = tagged
            .into_iter()
            .filter(|id| catalog.is_awake(*id))
            .collect();
        for id in &awake {
            catalog.send(*id, TunnelCommand::Sleep);
        }
        Ok(awake)
    }

    /// Sends every tunnel that is awake back to standby and returns their
    /// ids. Not recorded as a wish of the user: the tunnels keep running.
    pub fn standby_all(&self) -> Result<Vec<TunnelId>, EngineError> {
        self.ensure_running()?;
        let catalog = self.inner.catalog();
        let awake = catalog.awake_ids();
        for id in &awake {
            catalog.send(*id, TunnelCommand::Sleep);
        }
        Ok(awake)
    }

    /// Starts the tunnels selected for the launch of the daemon: those the
    /// user wanted running at the last exit when `Settings::restore_on_launch`
    /// is on, and those carrying a tag of `Settings::start_on_launch_tags`.
    /// Each starts once, in configuration order; the ids are returned. The
    /// starts are not recorded as wishes of the user. X11 anchors are not
    /// restored.
    pub fn start_launch_tunnels(&self) -> Result<Vec<TunnelId>, EngineError> {
        self.ensure_running()?;
        let settings = self.inner.settings.borrow().clone();
        let wanted = self.inner.state.snapshot().running;
        let restored = settings.restore_on_launch.then_some(&wanted);
        let catalog = self.inner.catalog();
        let ids = catalog.ids_to_start_on_launch(restored, &settings.start_on_launch_tags);
        for id in &ids {
            catalog.send(*id, TunnelCommand::Start);
        }
        Ok(ids)
    }

    /// Forgets every remembered passphrase: the ones in memory and the ones
    /// stored in the OS keyring. Returns how many identity files had one.
    pub async fn forget_secrets(&self) -> usize {
        self.inner.passphrases.forget_all().await
    }

    /// The most recent log entries of the tunnel, oldest first.
    pub fn logs(&self, id: TunnelId) -> Result<Vec<TunnelLogEntry>, EngineError> {
        self.inner
            .catalog()
            .logs(id)
            .ok_or(EngineError::UnknownTunnel(id))
    }

    /// Turns the periodic scan of the listening ports on or off. While it is
    /// on, tunnels whose port is held by another process report `External` or
    /// `Conflict` and unmanaged `ssh` forwards are listed; the daemon turns it
    /// on while a UI is connected.
    pub fn set_port_scanning(&self, is_enabled: bool) {
        self.inner.scanning.send_if_modified(|current| {
            let is_changed = *current != is_enabled;
            *current = is_enabled;
            is_changed
        });
    }

    /// Terminates the external process providing the tunnel, waits until it
    /// released its ports, then starts every tunnel it provided and returns
    /// their ids.
    pub async fn adopt_external(&self, id: TunnelId) -> Result<Vec<TunnelId>, EngineError> {
        self.ensure_running()?;
        self.inner.adopt_external(id).await
    }

    /// Terminates a reported process: the holder of a tunnel port or an
    /// unmanaged `ssh` process.
    pub async fn kill_external(&self, pid: u32) -> Result<(), EngineError> {
        self.ensure_running()?;
        self.inner.kill_external(pid).await
    }

    /// Stops reporting a process: the holder of a tunnel port or an unmanaged
    /// `ssh` process.
    pub async fn ignore_external(&self, pid: u32) -> Result<(), EngineError> {
        self.ensure_running()?;
        self.inner.ignore_external(pid).await
    }

    /// How many tunnels hold resources: starting, active or reconnecting.
    pub fn active_tunnel_count(&self) -> usize {
        self.inner.catalog().active_count()
    }

    /// Starts the X11 anchor of the host: a session channel that asks the
    /// server for X11 forwarding and reports the remote `DISPLAY`. Does
    /// nothing when it already runs.
    pub fn start_x11(&self, host: &str) -> Result<(), EngineError> {
        self.ensure_running()?;
        self.inner.x11_anchors.start(host);
        Ok(())
    }

    /// Tries to reach the local X display of the host, and names the
    /// installed X server that could be started when it is not running.
    pub async fn probe_x11(&self, host: &str) -> Result<X11Probe, EngineError> {
        self.ensure_running()?;
        Ok(self.inner.x11_server_control.probe(host).await?)
    }

    /// Starts the installed X server for the local X display of the host and
    /// returns once the display accepts connections. Does nothing when it
    /// already does.
    pub async fn start_x11_server(&self, host: &str) -> Result<(), EngineError> {
        self.ensure_running()?;
        Ok(self.inner.x11_server_control.start(host).await?)
    }

    /// Stops the X11 anchor of the host. Does nothing when it is stopped.
    pub fn stop_x11(&self, host: &str) -> Result<(), EngineError> {
        self.ensure_running()?;
        self.inner.x11_anchors.stop(host);
        Ok(())
    }

    /// Runs the saved X11 launcher `name` of the host in a session with X11
    /// forwarding, and returns once the server accepted the command. It does
    /// not need the anchor of the host.
    pub async fn launch_x11(&self, host: &str, name: &str) -> Result<(), EngineError> {
        self.ensure_running()?;
        let launcher = self
            .inner
            .store
            .document()
            .x11_launchers
            .into_iter()
            .find(|launcher| launcher.host == host && launcher.name == name)
            .ok_or_else(|| EngineError::UnknownLauncher {
                host: host.to_owned(),
                name: name.to_owned(),
            })?;
        Ok(self.inner.x11_launches.launch(launcher).await?)
    }

    /// Lists the devslot instances of the host by running `ds ls --json`
    /// there, over the shared SSH session, and compares them with the tunnels
    /// of the host: which listed ports are already tunneled, and which devslot
    /// tunnels no longer match. The command is fixed; only the host selects
    /// the session and the `devslot_path` and `devslot_persist` overrides.
    pub async fn discover_devslot(&self, host: &str) -> Result<DevslotDiscovery, EngineError> {
        self.ensure_running()?;
        Ok(self.inner.discover_devslot(host).await?)
    }

    /// Removes the stale devslot tunnels of a host that a discovery returned.
    ///
    /// Under the mutation lock, a tunnel is removed only when the catalog
    /// still holds exactly that definition, with the same temporary status,
    /// and it is still a devslot tunnel of `host`; otherwise it is skipped. A
    /// tunnel that is no longer there counts as removed. Temporary tunnels are
    /// removed from the catalog and clients are told as for a deletion; saved
    /// ones are deleted with one write of the store.
    pub async fn resync_devslot(
        &self,
        host: &str,
        tunnels: Vec<DevslotResyncTunnel>,
    ) -> Result<DevslotResync, EngineError> {
        self.ensure_running()?;
        self.inner.resync_devslot(host, tunnels).await
    }

    /// How many X11 anchors hold resources: starting, active or reconnecting.
    pub fn active_x11_count(&self) -> usize {
        self.inner.x11_anchors.active_count()
    }

    /// Stops every tunnel, closes every session and waits for the tasks to
    /// end. The engine accepts no further changes.
    pub async fn shutdown(&self) {
        self.inner.is_shut_down.store(true, Ordering::SeqCst);
        let reload_task = self
            .inner
            .reload_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(task) = reload_task {
            task.abort();
        }
        let scan_task = self
            .inner
            .scan_task
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(task) = scan_task {
            task.abort();
        }
        let _serialized = self.inner.mutation.lock().await;
        let stopping = self.inner.catalog().terminate_all();
        for task in stopping
            .into_iter()
            .chain(self.inner.x11_anchors.terminate_all())
        {
            let _ = task.await;
        }
        self.inner.sessions.shutdown().await;
        self.inner.state.flush().await;
    }

    fn tunnel_snapshot(&self, id: TunnelId) -> Option<TunnelSnapshot> {
        self.inner
            .catalog()
            .snapshots()
            .into_iter()
            .find(|snapshot| snapshot.definition.id == id)
    }

    pub(crate) fn ensure_running(&self) -> Result<(), EngineError> {
        if self.inner.is_shut_down.load(Ordering::SeqCst) {
            return Err(EngineError::ShutDown);
        }
        Ok(())
    }

    fn send(&self, id: TunnelId, command: TunnelCommand) -> Result<(), EngineError> {
        self.ensure_running()?;
        if self.inner.catalog().send(id, command) {
            return Ok(());
        }
        Err(EngineError::UnknownTunnel(id))
    }

    fn send_to_tag(
        &self,
        tag: &str,
        command: fn() -> TunnelCommand,
    ) -> Result<Vec<TunnelId>, EngineError> {
        self.ensure_running()?;
        let catalog = self.inner.catalog();
        let ids = catalog.ids_with_tag(tag);
        if ids.is_empty() {
            return Err(EngineError::UnknownTag(tag.to_owned()));
        }
        for id in &ids {
            catalog.send(*id, command());
        }
        Ok(ids)
    }
}

fn ensure_valid_host(definition: &TunnelDefinition) -> Result<(), EngineError> {
    validate_tunnel_host(definition).map_err(StoreError::Validation)?;
    Ok(())
}
