//! Opening one devslot instance in one step: listing the host, removing the
//! stale routes that need no question, tunneling the web ports of the
//! instance and waiting for the tunnels.

use std::time::Duration;

use tokio::task::JoinSet;
use tokio::time::timeout;

use crate::devslot::{
    DevslotAppCheck, DevslotError, DevslotFailedPort, DevslotInstance, DevslotInstanceRef,
    DevslotRemovedRoute, DevslotResyncTunnel, DevslotStaleAction, DevslotStaleTunnel, DevslotUp,
    DevslotUpPlan, DevslotUpPort, PlannedTunnel, UpPlanInput, UpTunnelKind, plan_devslot_up,
};
use crate::runtime::devslot_service::{DevslotAnalysis, RemoteDevslotListing};
use crate::runtime::engine::{Engine, EngineError};
use crate::runtime::state::TargetHealth;
use crate::store::TunnelId;

/// How long the test of the application port may take. A closed port is
/// refused in one round trip over the session, far below this.
pub const DEVSLOT_APP_CHECK_TIMEOUT: Duration = Duration::from_secs(2);

const WAIT_ENDED_MESSAGE: &str = "waiting for the tunnel ended unexpectedly";

/// Which stale tunnels the opening may remove.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StaleRemoval {
    /// What `devslot_stale` says: temporary tunnels, and saved ones when
    /// the setting is `delete`.
    BySetting,
    /// Temporary tunnels only: a saved tunnel is left for the user to review.
    TemporaryOnly,
}

/// What the locked part of the opening decided and did.
struct Applied {
    host: String,
    instance: String,
    plan: DevslotUpPlan,
    app_url: Option<String>,
    removed: Vec<DevslotRemovedRoute>,
    needs_review: usize,
    started: Vec<DevslotUpPort>,
    existing: Vec<DevslotUpPort>,
    failed: Vec<DevslotFailedPort>,
}

impl Engine {
    /// Opens one devslot instance of a host: lists the instances there (one
    /// `ds ls --json`, over the shared SSH session, shared with the calls
    /// that overlap it), removes the stale routes that need no question,
    /// starts a tunnel for each web port of the instance that has none,
    /// starts the stopped tunnels it already has, and waits until they are
    /// ready.
    ///
    /// Only the automatic part of the resync runs: temporary tunnels whose
    /// port is gone, and saved ones when `devslot_stale` says to delete them,
    /// under the guard against deleting every saved tunnel. A port held by a
    /// tunnel that waits for the user's decision is left alone and reported.
    /// A port that fails is reported in the result, not as an error.
    ///
    /// The listing runs before any lock is taken, and concurrent calls for
    /// the same host share one listing (each still analyses it on its own,
    /// under the lock). The steps that read and change the tunnels of this
    /// machine are serialised, so that two calls for the same instance create
    /// each tunnel once; the lock is released before the wait.
    ///
    /// The instance is found once, at the start of the locked part, and the
    /// name it resolves to is the one used from then on and reported in the
    /// result. By code, the host must list exactly one instance whose name
    /// ends with `-<code>`: none is `InstanceCodeNotFound`, several is
    /// `InstanceCodeAmbiguous`, and no instance is ever picked among several.
    pub async fn devslot_up(
        &self,
        host: &str,
        instance: DevslotInstanceRef,
    ) -> Result<DevslotUp, EngineError> {
        self.open_devslot_instance(host, instance, StaleRemoval::BySetting)
            .await
    }

    /// Opens one devslot instance like [`devslot_up`](Self::devslot_up), for
    /// a link that nobody confirmed: it never removes a saved tunnel, stale
    /// or not. A stale saved tunnel is kept and counted in `needs_review`,
    /// whatever `devslot_stale` says.
    pub async fn devslot_up_unattended(
        &self,
        host: &str,
        instance: DevslotInstanceRef,
    ) -> Result<DevslotUp, EngineError> {
        self.open_devslot_instance(host, instance, StaleRemoval::TemporaryOnly)
            .await
    }

    async fn open_devslot_instance(
        &self,
        host: &str,
        instance: DevslotInstanceRef,
        removal: StaleRemoval,
    ) -> Result<DevslotUp, EngineError> {
        self.ensure_running()?;
        let listing = self.inner.list_devslot(host).await?;
        let applied = self
            .apply_devslot_up(host, instance, listing, removal)
            .await?;
        Ok(self.wait_for_devslot_up(applied).await)
    }

    /// Tests once whether the application of an instance answers, through
    /// the tunnel of its application port: the probe is a channel opened
    /// from the host, so a connection to the local end would always succeed.
    ///
    /// Only a refusal from the host counts as `NotAnswering`. A delay that
    /// runs out, a failed session or a tunnel that is not active leave the
    /// test `Inconclusive`, so that it never makes things worse than not
    /// testing.
    pub async fn check_devslot_app(&self, tunnel_id: TunnelId) -> DevslotAppCheck {
        match timeout(DEVSLOT_APP_CHECK_TIMEOUT, self.check_target(tunnel_id)).await {
            Ok(Ok(TargetHealth::Reachable)) => DevslotAppCheck::Answering,
            Ok(Ok(TargetHealth::Unreachable { .. })) => DevslotAppCheck::NotAnswering,
            Ok(Ok(TargetHealth::Unknown) | Err(_)) | Err(_) => DevslotAppCheck::Inconclusive,
        }
    }

    /// Runs the locked steps in a task of their own: a caller that goes away
    /// (a dropped connection) must not leave a store write half applied.
    async fn apply_devslot_up(
        &self,
        host: &str,
        instance: DevslotInstanceRef,
        listing: RemoteDevslotListing,
        removal: StaleRemoval,
    ) -> Result<Applied, EngineError> {
        let engine = self.clone();
        let host = host.to_owned();
        tokio::spawn(async move {
            engine
                .apply_devslot_up_locked(&host, &instance, &listing, removal)
                .await
        })
        .await
        .map_err(|_| EngineError::DevslotTaskFailed)?
    }

    async fn apply_devslot_up_locked(
        &self,
        host: &str,
        instance: &DevslotInstanceRef,
        listing: &RemoteDevslotListing,
        removal: StaleRemoval,
    ) -> Result<Applied, EngineError> {
        let _exclusive = self.inner.devslot_up_lock.lock().await;
        self.ensure_running()?;
        let first = self.inner.analyse_devslot(host, listing).await;
        let name = find_instance(host, instance, &first)?.name.clone();
        let resolved = DevslotInstanceRef::Name(name.clone());
        let removed = self.remove_stale_routes(host, &first, removal).await?;
        let analysis = if removed.is_empty() {
            first
        } else {
            self.inner.analyse_devslot(host, listing).await
        };
        let target = find_instance(host, &resolved, &analysis)?;
        let default_bind_address = self.inner.settings.borrow().default_bind_address.clone();
        let plan = plan_devslot_up(&UpPlanInput {
            host,
            instance: target,
            all_instances: &analysis.discovery.instances,
            is_persisted: analysis.discovery.persist_default,
            stale: &analysis.discovery.stale,
            known: &analysis.known,
            default_bind_address: &default_bind_address,
        });
        let tunnels = self.create_planned_tunnels(&plan).await;
        Ok(Applied {
            host: host.to_owned(),
            instance: name,
            app_url: target.app_url.clone(),
            removed,
            needs_review: analysis.discovery.stale.len(),
            started: tunnels.started,
            existing: tunnels.existing,
            failed: tunnels.failed,
            plan,
        })
    }

    async fn remove_stale_routes(
        &self,
        host: &str,
        analysis: &DevslotAnalysis,
        removal: StaleRemoval,
    ) -> Result<Vec<DevslotRemovedRoute>, EngineError> {
        let stale = &analysis.discovery.stale;
        let requested: Vec<DevslotResyncTunnel> = stale
            .iter()
            .filter(|tunnel| tunnel.action == DevslotStaleAction::Remove)
            .filter(|tunnel| removal == StaleRemoval::BySetting || tunnel.is_temporary)
            .map(|tunnel| DevslotResyncTunnel {
                definition: tunnel.definition.clone(),
                is_temporary: tunnel.is_temporary,
            })
            .collect();
        if requested.is_empty() {
            return Ok(Vec::new());
        }
        let resync = self.inner.resync_devslot(host, requested).await?;
        Ok(stale
            .iter()
            .filter(|tunnel| resync.removed.contains(&tunnel.definition.id))
            .map(describe_removed_route)
            .collect())
    }

    async fn create_planned_tunnels(&self, plan: &DevslotUpPlan) -> CreatedTunnels {
        let mut created = CreatedTunnels::default();
        for planned in &plan.to_start {
            match self.create_planned_tunnel(planned).await {
                Ok(tunnel_id) => created.started.push(DevslotUpPort {
                    remote_port: planned.remote_port,
                    listen_port: planned.tunnel.listen_port,
                    tunnel_id,
                }),
                Err(error) => created
                    .failed
                    .push(describe_failure(planned.remote_port, &error)),
            }
        }
        for existing in &plan.existing {
            match self.start_tunnel(existing.tunnel_id) {
                Ok(()) => created.existing.push(*existing),
                Err(error) => created
                    .failed
                    .push(describe_failure(existing.remote_port, &error)),
            }
        }
        created
    }

    async fn create_planned_tunnel(
        &self,
        planned: &PlannedTunnel,
    ) -> Result<TunnelId, EngineError> {
        match &planned.kind {
            UpTunnelKind::Temporary(origin) => {
                self.start_temporary_tunnel(planned.tunnel.clone(), Some(origin.clone()))
                    .await
            }
            UpTunnelKind::Saved => {
                let id = self.create_tunnel(planned.tunnel.clone()).await?;
                self.start_tunnel(id)?;
                Ok(id)
            }
        }
    }

    async fn wait_for_devslot_up(&self, applied: Applied) -> DevslotUp {
        let Applied {
            host,
            instance,
            plan,
            app_url,
            removed,
            needs_review,
            started,
            existing,
            mut failed,
        } = applied;
        let created: Vec<TunnelId> = started.iter().map(|port| port.tunnel_id).collect();
        let tunneled: Vec<DevslotUpPort> = started.iter().chain(&existing).copied().collect();
        let outcomes = self.wait_for_tunnels(&tunneled).await;
        let (ready, not_ready) = split_by_outcome(&tunneled, outcomes);
        failed.extend(not_ready);
        failed.sort_by_key(|port| port.remote_port);
        let is_ready = |port: &DevslotUpPort| ready.contains(port);
        let app_tunnel = plan.app_port.and_then(|app_port| {
            ready
                .iter()
                .find(|port| port.remote_port == app_port)
                .map(|port| port.tunnel_id)
        });
        DevslotUp {
            host,
            instance,
            started: started.into_iter().filter(is_ready).collect(),
            existing: existing.into_iter().filter(is_ready).collect(),
            skipped: plan.skipped,
            failed,
            removed,
            needs_review,
            created,
            app_tunnel,
            app_url,
            is_app_port_shared: plan.is_app_port_shared,
        }
    }

    async fn wait_for_tunnels(&self, ports: &[DevslotUpPort]) -> Vec<Result<(), String>> {
        let mut waiting = JoinSet::new();
        for (index, port) in ports.iter().enumerate() {
            let engine = self.clone();
            let tunnel_id = port.tunnel_id;
            waiting.spawn(async move {
                let outcome = engine.start_tunnel_and_wait(tunnel_id).await;
                (index, outcome.map_err(|error| error.to_string()))
            });
        }
        let mut outcomes: Vec<Option<Result<(), String>>> = vec![None; ports.len()];
        while let Some(joined) = waiting.join_next().await {
            if let Ok((index, outcome)) = joined {
                outcomes[index] = Some(outcome);
            }
        }
        outcomes
            .into_iter()
            .map(|outcome| outcome.unwrap_or_else(|| Err(WAIT_ENDED_MESSAGE.to_owned())))
            .collect()
    }
}

#[derive(Default)]
struct CreatedTunnels {
    started: Vec<DevslotUpPort>,
    existing: Vec<DevslotUpPort>,
    failed: Vec<DevslotFailedPort>,
}

fn find_instance<'analysis>(
    host: &str,
    instance: &DevslotInstanceRef,
    analysis: &'analysis DevslotAnalysis,
) -> Result<&'analysis DevslotInstance, DevslotError> {
    let instances = &analysis.discovery.instances;
    match instance {
        DevslotInstanceRef::Name(name) => instances
            .iter()
            .find(|listed| listed.name == *name)
            .ok_or_else(|| DevslotError::InstanceNotFound {
                host: host.to_owned(),
                instance: name.clone(),
            }),
        DevslotInstanceRef::Code(code) => find_instance_by_code(host, code, instances),
    }
}

fn find_instance_by_code<'listing>(
    host: &str,
    code: &str,
    instances: &'listing [DevslotInstance],
) -> Result<&'listing DevslotInstance, DevslotError> {
    let matching: Vec<&DevslotInstance> = instances
        .iter()
        .filter(|listed| ends_with_code(&listed.name, code))
        .collect();
    match matching.as_slice() {
        [] => Err(DevslotError::InstanceCodeNotFound {
            host: host.to_owned(),
            code: code.to_owned(),
        }),
        [only] => Ok(only),
        several => Err(DevslotError::InstanceCodeAmbiguous {
            host: host.to_owned(),
            code: code.to_owned(),
            names: several.iter().map(|listed| listed.name.clone()).collect(),
        }),
    }
}

fn ends_with_code(name: &str, code: &str) -> bool {
    name.rsplit_once('-')
        .is_some_and(|(_, last_segment)| last_segment == code)
}

fn describe_removed_route(tunnel: &DevslotStaleTunnel) -> DevslotRemovedRoute {
    DevslotRemovedRoute {
        listen_port: tunnel.definition.listen_port,
        remote_port: tunnel.definition.effective_target_port(),
        is_temporary: tunnel.is_temporary,
    }
}

fn describe_failure(remote_port: u16, error: &EngineError) -> DevslotFailedPort {
    DevslotFailedPort {
        remote_port,
        message: error.to_string(),
    }
}

fn split_by_outcome(
    ports: &[DevslotUpPort],
    outcomes: Vec<Result<(), String>>,
) -> (Vec<DevslotUpPort>, Vec<DevslotFailedPort>) {
    let mut ready = Vec::new();
    let mut not_ready = Vec::new();
    for (port, outcome) in ports.iter().zip(outcomes) {
        match outcome {
            Ok(()) => ready.push(*port),
            Err(message) => not_ready.push(DevslotFailedPort {
                remote_port: port.remote_port,
                message,
            }),
        }
    }
    (ready, not_ready)
}
