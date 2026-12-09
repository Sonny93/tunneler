use serde::{Deserialize, Serialize};

use crate::protocol::config_transfer::{
    ConfigExportResult, ConfigImportPlanDto, ConfigImportReportDto, ImportClassifyResult,
};
use crate::protocol::devslot::{DevslotDiscoveryDto, DevslotResyncResultDto};
use crate::protocol::devslot_up::{DevslotOpenLinkResultDto, DevslotUpResultDto};
use crate::protocol::dto::{
    AvailableOpenerDto, ImportPreviewDto, LogEntryDto, ResolvedHostDto, SnapshotDto,
    TargetHealthDto, TunnelDto, X11ProbeDto,
};
use crate::protocol::hello::HelloResult;

/// The result of a method that has nothing to return: `{}`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EmptyResult {}

/// The result of `tunnel.logs`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LogsResult {
    /// The recent entries, oldest first.
    pub entries: Vec<LogEntryDto>,
}

/// The result of `tunnel.check_target`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckTargetResult {
    /// The health of the target after the check.
    pub health: TargetHealthDto,
}

/// The result of `tunnel.open`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenTunnelResult {
    /// What was opened: the URL for the browser.
    pub target: String,
}

/// The result of `settings.update`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OpenersResult {
    /// The openers that can be used after the update.
    pub openers: Vec<AvailableOpenerDto>,
}

/// The result of `hosts.list`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostsResult {
    /// The concrete `Host` aliases, in the order the `ssh_config` declares them.
    pub hosts: Vec<String>,
}

/// The result of `external.adopt`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AdoptResult {
    /// The identifiers of the tunnels that were started.
    pub ids: Vec<String>,
}

/// The result of `secrets.forget`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ForgetSecretsResult {
    /// How many identity files had a remembered passphrase.
    pub forgotten_count: u64,
}

/// The result of `ui.claim`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UiClaimResult {
    /// Whether the caller is the UI that stays open; `false` when an older
    /// UI is connected and was asked to show itself.
    pub claimed: bool,
}

/// The result of `tags.rename`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RenameTagResult {
    /// How many tunnels carried the tag.
    pub renamed_count: u64,
}

/// The result of `tags.delete`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeleteTagResult {
    /// How many tunnels carried the tag.
    pub removed_count: u64,
}

/// The result of `daemon.paths`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DaemonPathsResult {
    /// The absolute path of the configuration file (`tunnels.toml`).
    pub config_file: String,
}

/// What a handler answers on success; serialized as the bare `result` value.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum ResponsePayload {
    /// Nothing to report.
    Empty(EmptyResult),
    /// The answer to `hello`.
    Hello(HelloResult),
    /// The answer to `state.snapshot`.
    Snapshot(SnapshotDto),
    /// The answer to `tunnel.create`, `tunnel.update` and `tunnel.start_temporary`.
    Tunnel(TunnelDto),
    /// The answer to `tunnel.logs`.
    Logs(LogsResult),
    /// The answer to `tunnel.check_target`.
    CheckTarget(CheckTargetResult),
    /// The answer to `tunnel.open`.
    OpenTunnel(OpenTunnelResult),
    /// The answer to `settings.update`.
    Openers(OpenersResult),
    /// The answer to `hosts.list`.
    Hosts(HostsResult),
    /// The answer to `hosts.resolve`.
    ResolvedHost(ResolvedHostDto),
    /// The answer to `import.ssh_config` and `import.script`.
    ImportPreview(ImportPreviewDto),
    /// The answer to `config.export`.
    ConfigExport(ConfigExportResult),
    /// The answer to `config.import_preview`.
    ConfigImportPlan(ConfigImportPlanDto),
    /// The answer to `config.import_apply`.
    ConfigImportReport(ConfigImportReportDto),
    /// The answer to `import.classify`.
    ImportClassify(ImportClassifyResult),
    /// The answer to `external.adopt`.
    Adopt(AdoptResult),
    /// The answer to `secrets.forget`.
    ForgetSecrets(ForgetSecretsResult),
    /// The answer to `ui.claim`.
    UiClaim(UiClaimResult),
    /// The answer to `tags.rename`.
    RenameTag(RenameTagResult),
    /// The answer to `tags.delete`.
    DeleteTag(DeleteTagResult),
    /// The answer to `daemon.paths`.
    DaemonPaths(DaemonPathsResult),
    /// The answer to `x11.probe`.
    X11Probe(X11ProbeDto),
    /// The answer to `devslot.discover`.
    DevslotDiscovery(DevslotDiscoveryDto),
    /// The answer to `devslot.resync`.
    DevslotResync(DevslotResyncResultDto),
    /// The answer to `devslot.up`.
    DevslotUp(DevslotUpResultDto),
    /// The answer to `devslot.open_link`.
    DevslotOpenLink(DevslotOpenLinkResultDto),
}

impl ResponsePayload {
    /// The payload of methods that have nothing to return.
    pub const fn empty() -> Self {
        Self::Empty(EmptyResult {})
    }
}
