use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;
use std::str::FromStr;
use std::time::Duration;

use serde::Deserialize;
use serde::de::IgnoredAny;
use toml_edit::DocumentMut;
use tracing::warn;
use ulid::Ulid;

use super::document_update;
use super::error::{SourceLocation, StoreError};
use super::migration::{CURRENT_VERSION, migrate};
use super::model::{
    DevslotStale, HostOverrides, Language, OpenDefault, OpenHost, OpenOptions, OpenScheme, Opener,
    Settings, StandbyNotify, StandbySound, StoreDocument, TunnelDefinition, TunnelId, TunnelKind,
    X11Launcher, X11ServerStart,
};
use super::validation::{is_devslot_host_alias, validate};

const IMPLICIT_VERSION: u32 = 1;

/// The result of reading the store file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoadOutcome {
    /// The parsed and validated content.
    pub document: StoreDocument,
    /// Whether reading had to fill gaps (ids generated for tunnels written
    /// by hand). The file on disk no longer matches the document until the
    /// caller saves it.
    pub was_normalized: bool,
}

#[derive(Deserialize)]
struct VersionProbe {
    version: Option<u32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredDocument {
    #[serde(rename = "version")]
    _version: Option<u32>,
    #[serde(default)]
    settings: StoredSettings,
    #[serde(default)]
    tunnels: Vec<StoredTunnel>,
    #[serde(default)]
    hosts: BTreeMap<String, StoredHostOverrides>,
    #[serde(default)]
    x11_launchers: Vec<StoredLauncher>,
    #[serde(default)]
    openers: Vec<StoredOpener>,
    #[serde(default)]
    devslot_trusted_hosts: Vec<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredOpener {
    id: String,
    name: String,
    command: String,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    ports: Vec<u16>,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredSettings {
    default_bind_address: Option<String>,
    default_remote_bind_address: Option<String>,
    keepalive_interval_s: Option<u64>,
    keepalive_max: Option<u32>,
    session_idle_grace_s: Option<u64>,
    reconnect_initial_delay_ms: Option<u64>,
    reconnect_max_delay_ms: Option<u64>,
    /// Accepted only so files written before the periodic health probe was
    /// removed keep loading; the value is ignored and dropped on the next save.
    #[serde(rename = "health_probe")]
    _deprecated_health_probe: Option<bool>,
    restore_on_launch: Option<bool>,
    start_on_launch_tags: Option<Vec<String>>,
    launch_at_login: Option<bool>,
    use_os_keyring: Option<bool>,
    x11_display: Option<String>,
    x11_server_start: Option<StoredX11ServerStart>,
    open_host: Option<StoredOpenHost>,
    open_default: Option<StoredOpenDefault>,
    standby: Option<bool>,
    standby_idle_s: Option<u64>,
    standby_notify: Option<StoredStandbyNotify>,
    standby_sound: Option<StoredStandbySound>,
    standby_volume: Option<u8>,
    language: Option<StoredLanguage>,
    check_for_updates: Option<bool>,
    devslot_persist: Option<bool>,
    devslot_stale: Option<StoredDevslotStale>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum StoredDevslotStale {
    Ask,
    Delete,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum StoredStandbyNotify {
    None,
    Visual,
    Sound,
    Both,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum StoredStandbySound {
    System,
    Chime,
    Marimba,
    Pluck,
}

#[derive(Clone, Copy, Deserialize)]
enum StoredLanguage {
    #[serde(rename = "system")]
    System,
    #[serde(rename = "en")]
    English,
    #[serde(rename = "fr")]
    French,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum StoredOpenHost {
    Localhost,
    Ip,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum StoredX11ServerStart {
    Ask,
    Always,
    Never,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum StoredOpenDefault {
    Suggested,
    Browser,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum StoredOpenScheme {
    Http,
    Https,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredOpen {
    scheme: Option<StoredOpenScheme>,
    path: Option<String>,
    host: Option<StoredOpenHost>,
    with: Option<String>,
    host_name: Option<String>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum StoredKind {
    Local,
    Remote,
    Dynamic,
}

/// A `[[tunnels]]` table as written in a file: the store, or a configuration
/// export, which share the layout.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct StoredTunnel {
    id: Option<Ulid>,
    #[serde(default, rename = "name")]
    _legacy_name: Option<IgnoredAny>,
    host: String,
    kind: StoredKind,
    listen_port: u16,
    listen_address: Option<String>,
    target_host: Option<String>,
    target_port: Option<u16>,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    open: StoredOpen,
    standby: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredHostOverrides {
    x11_display: Option<String>,
    devslot_path: Option<String>,
    devslot_persist: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredLauncher {
    host: String,
    name: String,
    command: String,
}

/// Reads, migrates, validates and converts the text of a store file.
pub(crate) fn parse_document(path: &Path, text: &str) -> Result<LoadOutcome, StoreError> {
    let migrated = parse_migrated(path, text)?.to_string();
    let stored: StoredDocument =
        toml_edit::de::from_str(&migrated).map_err(|error| parse_error(path, &migrated, &error))?;
    let outcome = stored.into_outcome();
    validate(&outcome.document).map_err(StoreError::Validation)?;
    Ok(outcome)
}

/// Produces the text of the store file for `document`, updating
/// `existing_text` in place so comments and formatting survive.
pub(crate) fn render_document(
    path: &Path,
    existing_text: Option<&str>,
    document: &StoreDocument,
) -> Result<String, StoreError> {
    let mut toml = match existing_text {
        Some(text) => parse_migrated(path, text)?,
        None => DocumentMut::new(),
    };
    document_update::apply(&mut toml, document);
    Ok(toml.to_string())
}

fn parse_migrated(path: &Path, text: &str) -> Result<DocumentMut, StoreError> {
    let probe: VersionProbe =
        toml_edit::de::from_str(text).map_err(|error| parse_error(path, text, &error))?;
    let version = probe.version.unwrap_or(IMPLICIT_VERSION);
    if version > CURRENT_VERSION {
        return Err(StoreError::UnsupportedVersion {
            found: version,
            supported: CURRENT_VERSION,
        });
    }
    let toml = DocumentMut::from_str(text).map_err(|error| StoreError::Parse {
        path: path.to_path_buf(),
        location: error.span().map(|span| locate(text, &span)),
        message: error.message().to_owned(),
    })?;
    migrate(toml, version)
}

fn parse_error(path: &Path, text: &str, error: &toml_edit::de::Error) -> StoreError {
    StoreError::Parse {
        path: path.to_path_buf(),
        location: error.span().map(|span| locate(text, &span)),
        message: error.message().to_owned(),
    }
}

pub(crate) fn locate(text: &str, span: &Range<usize>) -> SourceLocation {
    let before = &text[..span.start.min(text.len())];
    let line = before.matches('\n').count() + 1;
    let line_start = before.rfind('\n').map_or(0, |index| index + 1);
    SourceLocation {
        line,
        column: before[line_start..].chars().count() + 1,
    }
}

impl StoredDocument {
    fn into_outcome(self) -> LoadOutcome {
        let mut was_normalized = false;
        let tunnels = self
            .tunnels
            .into_iter()
            .map(|stored| {
                was_normalized |= stored.id.is_none();
                stored.into_definition()
            })
            .collect();
        let document = StoreDocument {
            settings: self.settings.into_settings(),
            tunnels,
            hosts: self
                .hosts
                .into_iter()
                .map(|(alias, stored)| (alias, stored.into_overrides()))
                .collect(),
            x11_launchers: self
                .x11_launchers
                .into_iter()
                .map(StoredLauncher::into_launcher)
                .collect(),
            openers: self
                .openers
                .into_iter()
                .map(StoredOpener::into_opener)
                .collect(),
            devslot_trusted_hosts: keep_valid_trusted_hosts(self.devslot_trusted_hosts),
        };
        LoadOutcome {
            document,
            was_normalized,
        }
    }
}

/// Drops the entries a link could never name (out of the bounds of a devslot
/// host alias) and the duplicates, with a warning for each.
fn keep_valid_trusted_hosts(hosts: Vec<String>) -> Vec<String> {
    let mut kept: Vec<String> = Vec::with_capacity(hosts.len());
    for host in hosts {
        if !is_devslot_host_alias(&host) {
            warn!("devslot_trusted_hosts: ignoring an entry that is not a host alias");
        } else if !kept.contains(&host) {
            kept.push(host);
        }
    }
    kept
}

impl StoredSettings {
    fn into_settings(self) -> Settings {
        let defaults = Settings::default();
        Settings {
            default_bind_address: self
                .default_bind_address
                .unwrap_or(defaults.default_bind_address),
            default_remote_bind_address: self
                .default_remote_bind_address
                .unwrap_or(defaults.default_remote_bind_address),
            keepalive_interval: self
                .keepalive_interval_s
                .map_or(defaults.keepalive_interval, Duration::from_secs),
            keepalive_max: self.keepalive_max.unwrap_or(defaults.keepalive_max),
            session_idle_grace: self
                .session_idle_grace_s
                .map_or(defaults.session_idle_grace, Duration::from_secs),
            reconnect_initial_delay: self
                .reconnect_initial_delay_ms
                .map_or(defaults.reconnect_initial_delay, Duration::from_millis),
            reconnect_max_delay: self
                .reconnect_max_delay_ms
                .map_or(defaults.reconnect_max_delay, Duration::from_millis),
            restore_on_launch: self.restore_on_launch.unwrap_or(defaults.restore_on_launch),
            start_on_launch_tags: self
                .start_on_launch_tags
                .unwrap_or(defaults.start_on_launch_tags),
            launch_at_login: self.launch_at_login.unwrap_or(defaults.launch_at_login),
            use_os_keyring: self.use_os_keyring.unwrap_or(defaults.use_os_keyring),
            x11_display: self.x11_display.filter(|display| !display.is_empty()),
            x11_server_start: self
                .x11_server_start
                .map_or(defaults.x11_server_start, X11ServerStart::from),
            open_host: self.open_host.map_or(defaults.open_host, OpenHost::from),
            open_default: self
                .open_default
                .map_or(defaults.open_default, OpenDefault::from),
            standby: self.standby.unwrap_or(defaults.standby),
            standby_idle: self
                .standby_idle_s
                .map_or(defaults.standby_idle, Duration::from_secs),
            standby_notify: self
                .standby_notify
                .map_or(defaults.standby_notify, StandbyNotify::from),
            standby_sound: self
                .standby_sound
                .map_or(defaults.standby_sound, StandbySound::from),
            standby_volume: self.standby_volume.unwrap_or(defaults.standby_volume),
            language: self.language.map_or(defaults.language, Language::from),
            check_for_updates: self.check_for_updates.unwrap_or(defaults.check_for_updates),
            devslot_persist: self.devslot_persist.unwrap_or(defaults.devslot_persist),
            devslot_stale: self
                .devslot_stale
                .map_or(defaults.devslot_stale, DevslotStale::from),
        }
    }
}

impl From<StoredDevslotStale> for DevslotStale {
    fn from(stale: StoredDevslotStale) -> Self {
        match stale {
            StoredDevslotStale::Ask => Self::Ask,
            StoredDevslotStale::Delete => Self::Delete,
        }
    }
}

impl From<StoredX11ServerStart> for X11ServerStart {
    fn from(start: StoredX11ServerStart) -> Self {
        match start {
            StoredX11ServerStart::Ask => Self::Ask,
            StoredX11ServerStart::Always => Self::Always,
            StoredX11ServerStart::Never => Self::Never,
        }
    }
}

impl From<StoredOpenDefault> for OpenDefault {
    fn from(default: StoredOpenDefault) -> Self {
        match default {
            StoredOpenDefault::Suggested => Self::Suggested,
            StoredOpenDefault::Browser => Self::Browser,
        }
    }
}

impl From<StoredOpenHost> for OpenHost {
    fn from(host: StoredOpenHost) -> Self {
        match host {
            StoredOpenHost::Localhost => Self::Localhost,
            StoredOpenHost::Ip => Self::Ip,
        }
    }
}

impl From<StoredStandbyNotify> for StandbyNotify {
    fn from(mode: StoredStandbyNotify) -> Self {
        match mode {
            StoredStandbyNotify::None => Self::None,
            StoredStandbyNotify::Visual => Self::Visual,
            StoredStandbyNotify::Sound => Self::Sound,
            StoredStandbyNotify::Both => Self::Both,
        }
    }
}

impl From<StoredStandbySound> for StandbySound {
    fn from(sound: StoredStandbySound) -> Self {
        match sound {
            StoredStandbySound::System => Self::System,
            StoredStandbySound::Chime => Self::Chime,
            StoredStandbySound::Marimba => Self::Marimba,
            StoredStandbySound::Pluck => Self::Pluck,
        }
    }
}

impl From<StoredLanguage> for Language {
    fn from(language: StoredLanguage) -> Self {
        match language {
            StoredLanguage::System => Self::System,
            StoredLanguage::English => Self::English,
            StoredLanguage::French => Self::French,
        }
    }
}

impl From<StoredOpenScheme> for OpenScheme {
    fn from(scheme: StoredOpenScheme) -> Self {
        match scheme {
            StoredOpenScheme::Http => Self::Http,
            StoredOpenScheme::Https => Self::Https,
        }
    }
}

impl StoredOpen {
    fn into_options(self) -> OpenOptions {
        OpenOptions {
            scheme: self.scheme.map(OpenScheme::from),
            path: self.path,
            host: self.host.map(OpenHost::from),
            with: self.with,
            host_name: self.host_name,
        }
    }
}

impl StoredTunnel {
    /// The text fields of the table with their names as written in the file,
    /// each tag under `tags`.
    pub(crate) fn text_fields(&self) -> Vec<(&'static str, &str)> {
        let mut fields = vec![("host", self.host.as_str())];
        let optional = [
            ("listen_address", self.listen_address.as_deref()),
            ("target_host", self.target_host.as_deref()),
            ("open.path", self.open.path.as_deref()),
            ("open.with", self.open.with.as_deref()),
            ("open.host_name", self.open.host_name.as_deref()),
        ];
        fields.extend(
            optional
                .into_iter()
                .filter_map(|(name, text)| Some((name, text?))),
        );
        fields.extend(self.tags.iter().map(|tag| ("tags", tag.as_str())));
        fields
    }

    /// The definition the table describes: the id written, else a generated
    /// one.
    pub(crate) fn into_definition(self) -> TunnelDefinition {
        TunnelDefinition {
            id: self.id.map_or_else(TunnelId::generate, TunnelId::from_ulid),
            host: self.host,
            kind: self.kind.into(),
            listen_port: self.listen_port,
            listen_address: self.listen_address,
            target_host: self.target_host,
            target_port: self.target_port,
            tags: self.tags,
            open: self.open.into_options(),
            standby: self.standby,
        }
    }
}

impl From<StoredKind> for TunnelKind {
    fn from(kind: StoredKind) -> Self {
        match kind {
            StoredKind::Local => Self::Local,
            StoredKind::Remote => Self::Remote,
            StoredKind::Dynamic => Self::Dynamic,
        }
    }
}

impl StoredHostOverrides {
    fn into_overrides(self) -> HostOverrides {
        HostOverrides {
            x11_display: self.x11_display.filter(|display| !display.is_empty()),
            devslot_path: self.devslot_path,
            devslot_persist: self.devslot_persist,
        }
    }
}

impl StoredOpener {
    fn into_opener(self) -> Opener {
        Opener {
            id: self.id,
            name: self.name,
            command: self.command,
            args: self.args,
            ports: self.ports,
        }
    }
}

impl StoredLauncher {
    fn into_launcher(self) -> X11Launcher {
        X11Launcher {
            host: self.host,
            name: self.name,
            command: self.command,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::test_support::tunnel_on;
    use pretty_assertions::assert_eq;
    use std::path::PathBuf;

    const PLAN_EXAMPLE: &str = include_str!("fixtures/plan_example.toml");

    fn path() -> PathBuf {
        PathBuf::from("tunnels.toml")
    }

    fn parse(text: &str) -> Result<LoadOutcome, StoreError> {
        parse_document(&path(), text)
    }

    fn render(existing_text: Option<&str>, document: &StoreDocument) -> String {
        render_document(&path(), existing_text, document).unwrap()
    }

    fn parse_error_message(text: &str) -> String {
        parse(text).unwrap_err().to_string()
    }

    #[test]
    fn should_parse_every_field_when_reading_the_plan_example() {
        let outcome = parse(PLAN_EXAMPLE).unwrap();

        let tunnel = &outcome.document.tunnels[0];
        assert_eq!(
            (
                tunnel.host.as_str(),
                tunnel.kind,
                tunnel.listen_port,
                tunnel.tags.clone()
            ),
            (
                "nova",
                TunnelKind::Local,
                3333,
                vec!["dev".to_owned(), "adonis".to_owned()]
            )
        );
    }

    #[test]
    fn should_load_a_tunnel_when_the_file_still_carries_a_legacy_name_key() {
        let outcome = parse(
            "[[tunnels]]\nname = \"Adonis\"\nhost = \"nova\"\nkind = \"local\"\nlisten_port = 3333\n",
        );

        assert_eq!(outcome.unwrap().document.tunnels[0].listen_port, 3333);
    }

    #[test]
    fn should_drop_the_legacy_name_key_when_the_file_is_rewritten() {
        let text = "[[tunnels]]\nid = \"01JA0000000000000000000000\"\nname = \"Adonis\"\nhost = \"nova\"\nkind = \"local\"\nlisten_port = 3333\n";
        let document = parse(text).unwrap().document;

        assert!(!render(Some(text), &document).contains("name"));
    }

    #[test]
    fn should_parse_hosts_and_launchers_when_reading_the_plan_example() {
        let document = parse(PLAN_EXAMPLE).unwrap().document;

        assert_eq!(
            (
                document.hosts["nova"].x11_display.clone(),
                document.x11_launchers[0].command.clone()
            ),
            (
                Some("198.51.100.135:0.0".to_owned()),
                "code --wait".to_owned()
            )
        );
    }

    #[test]
    fn should_parse_default_settings_when_reading_the_plan_example() {
        let document = parse(PLAN_EXAMPLE).unwrap().document;

        assert_eq!(document.settings, Settings::default());
    }

    #[test]
    fn should_not_normalize_when_every_tunnel_has_an_id() {
        assert!(!parse(PLAN_EXAMPLE).unwrap().was_normalized);
    }

    #[test]
    fn should_round_trip_the_plan_example_through_a_fresh_render() {
        let document = parse(PLAN_EXAMPLE).unwrap().document;

        let rendered = render(None, &document);

        assert_eq!(parse(&rendered).unwrap().document, document);
    }

    #[test]
    fn should_leave_text_untouched_when_rendering_an_unchanged_document() {
        let document = parse(PLAN_EXAMPLE).unwrap().document;

        assert_eq!(render(Some(PLAN_EXAMPLE), &document), PLAN_EXAMPLE);
    }

    #[test]
    fn should_apply_defaults_when_settings_keys_are_omitted() {
        let outcome = parse("version = 1\n").unwrap();

        assert_eq!(outcome.document, StoreDocument::default());
    }

    #[test]
    fn should_apply_defaults_when_the_file_is_empty() {
        assert_eq!(parse("").unwrap().document, StoreDocument::default());
    }

    #[test]
    fn should_keep_other_defaults_when_only_one_setting_is_given() {
        let outcome = parse("[settings]\nkeepalive_max = 5\n").unwrap();

        assert_eq!(
            outcome.document.settings,
            Settings {
                keepalive_max: 5,
                ..Settings::default()
            }
        );
    }

    #[test]
    fn should_load_the_file_when_it_still_carries_the_removed_health_probe_key() {
        let outcome = parse("[settings]\nhealth_probe = true\n").unwrap();

        assert_eq!(outcome.document.settings, Settings::default());
    }

    #[test]
    fn should_read_durations_in_their_unit_when_settings_are_given() {
        let outcome =
            parse("[settings]\nkeepalive_interval_s = 20\nreconnect_initial_delay_ms = 250\n")
                .unwrap();

        assert_eq!(
            (
                outcome.document.settings.keepalive_interval,
                outcome.document.settings.reconnect_initial_delay
            ),
            (Duration::from_secs(20), Duration::from_millis(250))
        );
    }

    #[test]
    fn should_leave_the_os_keyring_off_when_the_setting_is_omitted() {
        assert!(
            !parse("version = 1\n")
                .unwrap()
                .document
                .settings
                .use_os_keyring
        );
    }

    #[test]
    fn should_read_the_os_keyring_setting_when_it_is_given() {
        let outcome = parse("[settings]\nuse_os_keyring = true\n").unwrap();

        assert!(outcome.document.settings.use_os_keyring);
    }

    #[test]
    fn should_write_the_os_keyring_setting_when_rendering() {
        let mut document = StoreDocument::default();
        document.settings.use_os_keyring = true;

        assert!(render(None, &document).contains("use_os_keyring = true"));
    }

    #[test]
    fn should_report_the_line_when_a_key_is_unknown() {
        let message = parse_error_message(
            "version = 1\n\n[[tunnels]]\nhost = \"h\"\nkind = \"local\"\nlisen_port = 1\n",
        );

        assert!(message.starts_with("tunnels.toml:6:1:"), "{message}");
    }

    #[test]
    fn should_name_the_key_when_it_is_unknown() {
        let message = parse_error_message("[settings]\nkeepalive_intervall_s = 3\n");

        assert!(message.contains("keepalive_intervall_s"), "{message}");
    }

    #[test]
    fn should_reject_unknown_top_level_key() {
        assert!(matches!(
            parse("colour = 1\n"),
            Err(StoreError::Parse { .. })
        ));
    }

    #[test]
    fn should_report_the_position_when_toml_syntax_is_broken() {
        let message = parse_error_message("version = 1\n[[tunnels]\n");

        assert!(message.starts_with("tunnels.toml:2:"), "{message}");
    }

    #[test]
    fn should_reject_invalid_tunnel_id_with_its_position() {
        let message = parse_error_message(
            "[[tunnels]]\nid = \"nope\"\nhost = \"h\"\nkind = \"local\"\nlisten_port = 1\n",
        );

        assert!(message.starts_with("tunnels.toml:2:"), "{message}");
    }

    #[test]
    fn should_reject_unknown_tunnel_kind() {
        assert!(matches!(
            parse("[[tunnels]]\nhost = \"h\"\nkind = \"sideways\"\nlisten_port = 1\n"),
            Err(StoreError::Parse { .. })
        ));
    }

    #[test]
    fn should_reject_port_out_of_range() {
        assert!(matches!(
            parse("[[tunnels]]\nhost = \"h\"\nkind = \"local\"\nlisten_port = 70000\n"),
            Err(StoreError::Parse { .. })
        ));
    }

    #[test]
    fn should_generate_an_id_and_flag_normalization_when_a_tunnel_has_none() {
        let outcome =
            parse("[[tunnels]]\nhost = \"h\"\nkind = \"local\"\nlisten_port = 1\n").unwrap();

        assert!(outcome.was_normalized);
    }

    #[test]
    fn should_generate_distinct_ids_when_several_tunnels_have_none() {
        let outcome = parse(concat!(
            "[[tunnels]]\nhost = \"h\"\nkind = \"local\"\nlisten_port = 1\n",
            "[[tunnels]]\nhost = \"h\"\nkind = \"local\"\nlisten_port = 2\n",
        ))
        .unwrap();

        assert_ne!(
            outcome.document.tunnels[0].id,
            outcome.document.tunnels[1].id
        );
    }

    #[test]
    fn should_treat_missing_version_as_the_first_version() {
        assert!(parse("[settings]\n").is_ok());
    }

    #[test]
    fn should_refuse_file_when_its_version_is_newer() {
        let outcome = parse("version = 2\nfuture_key = true\n");

        assert!(matches!(
            outcome,
            Err(StoreError::UnsupportedVersion {
                found: 2,
                supported: 1
            })
        ));
    }

    #[test]
    fn should_refuse_to_render_over_a_file_written_by_a_newer_version() {
        let outcome = render_document(&path(), Some("version = 9\n"), &StoreDocument::default());

        assert!(matches!(
            outcome,
            Err(StoreError::UnsupportedVersion { found: 9, .. })
        ));
    }

    #[test]
    fn should_refuse_to_render_over_a_file_with_broken_syntax() {
        let outcome = render_document(&path(), Some("[[tunnels]\n"), &StoreDocument::default());

        assert!(matches!(outcome, Err(StoreError::Parse { .. })));
    }

    #[test]
    fn should_report_validation_errors_when_the_content_breaks_a_rule() {
        let outcome = parse("[[tunnels]]\nhost = \"h\"\nkind = \"local\"\nlisten_port = 0\n");

        assert!(matches!(outcome, Err(StoreError::Validation(_))));
    }

    #[test]
    fn should_write_version_and_sections_in_the_plan_layout_when_the_file_is_new() {
        let document = StoreDocument {
            tunnels: vec![TunnelDefinition {
                id: "01JA0000000000000000000000".parse().unwrap(),
                tags: vec!["dev".to_owned()],
                ..tunnel_on(TunnelKind::Local, 3333)
            }],
            ..StoreDocument::default()
        };

        let rendered = render(None, &document);

        assert!(
            rendered.starts_with("version = 1\n\n[settings]\n"),
            "{rendered}"
        );
        assert!(
            rendered.ends_with(
                "\n[[tunnels]]\nid = \"01JA0000000000000000000000\"\nhost = \"nova\"\nkind = \"local\"\nlisten_port = 3333\ntags = [\"dev\"]\n"
            ),
            "{rendered}"
        );
    }

    #[test]
    fn should_omit_optional_tunnel_fields_when_they_are_unset() {
        let document = StoreDocument {
            tunnels: vec![tunnel_on(TunnelKind::Local, 3333)],
            ..StoreDocument::default()
        };

        let rendered = render(None, &document);

        assert!(!rendered.contains("listen_address"), "{rendered}");
    }

    #[test]
    fn should_write_tags_when_the_tunnel_has_none() {
        let document = StoreDocument {
            tunnels: vec![tunnel_on(TunnelKind::Local, 3333)],
            ..StoreDocument::default()
        };

        assert!(render(None, &document).contains("tags = []"));
    }

    #[test]
    fn should_write_optional_fields_when_they_are_set() {
        let definition = TunnelDefinition {
            listen_address: Some("0.0.0.0".to_owned()),
            target_host: Some("db".to_owned()),
            target_port: Some(5432),
            ..tunnel_on(TunnelKind::Remote, 3333)
        };
        let document = StoreDocument {
            tunnels: vec![definition],
            ..StoreDocument::default()
        };

        let rendered = render(None, &document);

        assert_eq!(parse(&rendered).unwrap().document, document);
    }

    #[test]
    fn should_round_trip_host_aliases_that_need_quoting() {
        let mut document = StoreDocument::default();
        document.hosts.insert(
            "build.example.com".to_owned(),
            HostOverrides {
                x11_display: Some(":1".to_owned()),
                ..HostOverrides::default()
            },
        );

        let rendered = render(None, &document);

        assert_eq!(parse(&rendered).unwrap().document, document);
    }

    const OPEN_TUNNEL: &str = "[[tunnels]]\nhost = \"h\"\nkind = \"local\"\nlisten_port = 1\n";

    fn open_options_of(open_line: &str) -> Result<OpenOptions, StoreError> {
        parse(&format!("{OPEN_TUNNEL}{open_line}\n"))
            .map(|outcome| outcome.document.tunnels[0].open.clone())
    }

    #[test]
    fn should_read_every_open_field_when_the_inline_table_is_complete() {
        let options = open_options_of(
            "open = { scheme = \"https\", path = \"/admin\", host = \"ip\", with = \"remmina-vnc\" }",
        );

        assert_eq!(
            options.unwrap(),
            OpenOptions {
                scheme: Some(OpenScheme::Https),
                path: Some("/admin".to_owned()),
                host: Some(OpenHost::Ip),
                with: Some("remmina-vnc".to_owned()),
                host_name: None,
            }
        );
    }

    #[test]
    fn should_leave_open_options_empty_when_the_key_is_omitted() {
        assert_eq!(open_options_of("").unwrap(), OpenOptions::default());
    }

    #[test]
    fn should_read_open_options_written_as_a_sub_table() {
        let options = open_options_of("[tunnels.open]\nscheme = \"https\"");

        assert_eq!(options.unwrap().scheme, Some(OpenScheme::Https));
    }

    #[test]
    fn should_reject_an_unknown_open_scheme() {
        assert!(matches!(
            open_options_of("open = { scheme = \"ftp\" }"),
            Err(StoreError::Parse { .. })
        ));
    }

    #[test]
    fn should_reject_an_unknown_open_host() {
        assert!(matches!(
            open_options_of("open = { host = \"example.com\" }"),
            Err(StoreError::Parse { .. })
        ));
    }

    #[test]
    fn should_reject_an_unknown_open_key() {
        assert!(matches!(
            open_options_of("open = { colour = \"red\" }"),
            Err(StoreError::Parse { .. })
        ));
    }

    #[test]
    fn should_report_the_open_path_as_a_validation_error_when_it_is_invalid() {
        let outcome = open_options_of("open = { path = \"admin\" }");

        assert!(matches!(outcome, Err(StoreError::Validation(_))));
    }

    #[test]
    fn should_read_the_open_host_setting_when_it_is_given() {
        let outcome = parse("[settings]\nopen_host = \"ip\"\n").unwrap();

        assert_eq!(outcome.document.settings.open_host, OpenHost::Ip);
    }

    #[test]
    fn should_read_the_x11_server_start_setting_when_it_is_given() {
        let outcome = parse("[settings]\nx11_server_start = \"always\"\n").unwrap();

        assert_eq!(
            outcome.document.settings.x11_server_start,
            X11ServerStart::Always
        );
    }

    #[test]
    fn should_ask_before_starting_an_x_server_when_the_setting_is_absent() {
        let outcome = parse("[settings]\n").unwrap();

        assert_eq!(
            outcome.document.settings.x11_server_start,
            X11ServerStart::Ask
        );
    }

    #[test]
    fn should_reject_an_unknown_x11_server_start_setting() {
        assert!(matches!(
            parse("[settings]\nx11_server_start = \"sometimes\"\n"),
            Err(StoreError::Parse { .. })
        ));
    }

    #[test]
    fn should_read_the_open_default_setting_when_it_is_given() {
        let outcome = parse("[settings]\nopen_default = \"browser\"\n").unwrap();

        assert_eq!(outcome.document.settings.open_default, OpenDefault::Browser);
    }

    #[test]
    fn should_suggest_an_application_when_the_open_default_setting_is_absent() {
        let outcome = parse("[settings]\n").unwrap();

        assert_eq!(
            outcome.document.settings.open_default,
            OpenDefault::Suggested
        );
    }

    #[test]
    fn should_reject_an_unknown_open_default_setting() {
        assert!(matches!(
            parse("[settings]\nopen_default = \"firefox\"\n"),
            Err(StoreError::Parse { .. })
        ));
    }

    #[test]
    fn should_read_the_standby_settings_when_they_are_given() {
        let outcome = parse("[settings]\nstandby = true\nstandby_idle_s = 60\n").unwrap();

        assert_eq!(
            (
                outcome.document.settings.standby,
                outcome.document.settings.standby_idle
            ),
            (true, Duration::from_secs(60))
        );
    }

    #[test]
    fn should_read_the_standby_notify_setting_when_it_is_given() {
        let outcome = parse("[settings]\nstandby_notify = \"both\"\n").unwrap();

        assert_eq!(
            outcome.document.settings.standby_notify,
            StandbyNotify::Both
        );
    }

    #[test]
    fn should_notify_visually_when_the_standby_notify_setting_is_absent() {
        let outcome = parse("version = 1\n").unwrap();

        assert_eq!(
            outcome.document.settings.standby_notify,
            StandbyNotify::Visual
        );
    }

    #[test]
    fn should_read_the_standby_sound_setting_when_it_is_given() {
        let outcome = parse("[settings]\nstandby_sound = \"marimba\"\n").unwrap();

        assert_eq!(
            outcome.document.settings.standby_sound,
            StandbySound::Marimba
        );
    }

    #[test]
    fn should_pluck_when_the_standby_sound_setting_is_absent() {
        let outcome = parse("version = 1\n").unwrap();

        assert_eq!(outcome.document.settings.standby_sound, StandbySound::Pluck);
    }

    #[test]
    fn should_read_the_standby_volume_setting_when_it_is_given() {
        let outcome = parse("[settings]\nstandby_volume = 80\n").unwrap();

        assert_eq!(outcome.document.settings.standby_volume, 80);
    }

    #[test]
    fn should_use_half_volume_when_the_standby_volume_setting_is_absent() {
        let outcome = parse("version = 1\n").unwrap();

        assert_eq!(outcome.document.settings.standby_volume, 50);
    }

    #[test]
    fn should_reject_an_unknown_standby_sound_setting() {
        assert!(matches!(
            parse("[settings]\nstandby_sound = \"siren\"\n"),
            Err(StoreError::Parse { .. })
        ));
    }

    #[test]
    fn should_read_the_language_setting_when_it_is_given() {
        let outcome = parse("[settings]\nlanguage = \"fr\"\n").unwrap();

        assert_eq!(outcome.document.settings.language, Language::French);
    }

    #[test]
    fn should_follow_the_system_language_when_the_language_setting_is_absent() {
        let outcome = parse("version = 1\n").unwrap();

        assert_eq!(outcome.document.settings.language, Language::System);
    }

    #[test]
    fn should_reject_an_unknown_language_setting() {
        assert!(matches!(
            parse("[settings]\nlanguage = \"de\"\n"),
            Err(StoreError::Parse { .. })
        ));
    }

    #[test]
    fn should_check_for_updates_when_the_setting_is_absent() {
        let outcome = parse("version = 1\n").unwrap();

        assert!(outcome.document.settings.check_for_updates);
    }

    #[test]
    fn should_not_check_for_updates_when_the_setting_is_off() {
        let outcome = parse("[settings]\ncheck_for_updates = false\n").unwrap();

        assert!(!outcome.document.settings.check_for_updates);
    }

    #[test]
    fn should_reject_an_unknown_standby_notify_setting() {
        assert!(matches!(
            parse("[settings]\nstandby_notify = \"loud\"\n"),
            Err(StoreError::Parse { .. })
        ));
    }

    #[test]
    fn should_read_the_standby_override_of_a_tunnel_when_it_is_given() {
        let outcome = parse(
            "[[tunnels]]\nhost = \"nova\"\nkind = \"local\"\nlisten_port = 3333\nstandby = true\n",
        )
        .unwrap();

        assert_eq!(outcome.document.tunnels[0].standby, Some(true));
    }

    #[test]
    fn should_leave_the_standby_override_absent_when_a_tunnel_does_not_set_it() {
        let outcome =
            parse("[[tunnels]]\nhost = \"nova\"\nkind = \"local\"\nlisten_port = 3333\n").unwrap();

        assert_eq!(outcome.document.tunnels[0].standby, None);
    }

    #[test]
    fn should_reject_an_unknown_open_host_setting() {
        assert!(matches!(
            parse("[settings]\nopen_host = \"lan\"\n"),
            Err(StoreError::Parse { .. })
        ));
    }

    #[test]
    fn should_round_trip_open_options_through_a_fresh_render() {
        let document = StoreDocument {
            tunnels: vec![TunnelDefinition {
                open: OpenOptions {
                    scheme: Some(OpenScheme::Https),
                    path: Some("/admin".to_owned()),
                    host: None,
                    with: Some("browser".to_owned()),
                    host_name: None,
                },
                ..tunnel_on(TunnelKind::Local, 3333)
            }],
            ..StoreDocument::default()
        };

        let rendered = render(None, &document);

        assert_eq!(parse(&rendered).unwrap().document, document);
    }

    #[test]
    fn should_read_the_openers_of_the_user() {
        let outcome = parse(concat!(
            "[[openers]]\nid = \"dbeaver\"\nname = \"DBeaver\"\ncommand = \"dbeaver\"\n",
            "args = [\"-con\", \"host={host}\"]\nports = [5432, 3306]\n",
            "[[openers]]\nid = \"bare\"\nname = \"Bare\"\ncommand = \"bare\"\n",
        ))
        .unwrap();

        assert_eq!(
            outcome.document.openers,
            vec![
                Opener {
                    id: "dbeaver".to_owned(),
                    name: "DBeaver".to_owned(),
                    command: "dbeaver".to_owned(),
                    args: vec!["-con".to_owned(), "host={host}".to_owned()],
                    ports: vec![5432, 3306],
                },
                Opener {
                    id: "bare".to_owned(),
                    name: "Bare".to_owned(),
                    command: "bare".to_owned(),
                    args: Vec::new(),
                    ports: Vec::new(),
                },
            ]
        );
    }

    #[test]
    fn should_reject_an_opener_with_an_unknown_placeholder_when_loading() {
        let outcome =
            parse("[[openers]]\nid = \"a\"\nname = \"A\"\ncommand = \"a\"\nargs = [\"{nope}\"]\n");

        assert!(matches!(outcome, Err(StoreError::Validation(_))));
    }

    #[test]
    fn should_reject_an_unknown_opener_key() {
        assert!(matches!(
            parse("[[openers]]\nid = \"a\"\nname = \"A\"\ncommand = \"a\"\nshell = true\n"),
            Err(StoreError::Parse { .. })
        ));
    }

    #[test]
    fn should_round_trip_the_openers_through_a_fresh_render() {
        let document = StoreDocument {
            openers: vec![Opener {
                id: "dbeaver".to_owned(),
                name: "DBeaver".to_owned(),
                command: "dbeaver".to_owned(),
                args: vec!["{host}".to_owned()],
                ports: vec![5432],
            }],
            ..StoreDocument::default()
        };

        let rendered = render(None, &document);

        assert_eq!(parse(&rendered).unwrap().document, document);
    }

    #[test]
    fn should_omit_the_ports_key_when_an_opener_has_none() {
        let document = StoreDocument {
            openers: vec![Opener {
                id: "a".to_owned(),
                name: "A".to_owned(),
                command: "a".to_owned(),
                args: Vec::new(),
                ports: Vec::new(),
            }],
            ..StoreDocument::default()
        };

        assert!(!render(None, &document).contains("ports"));
    }

    #[test]
    fn should_remove_the_openers_section_when_the_last_opener_is_deleted() {
        let text = "[[openers]]\nid = \"a\"\nname = \"A\"\ncommand = \"a\"\n";
        let mut document = parse(text).unwrap().document;
        document.openers.clear();

        assert!(!render(Some(text), &document).contains("openers"));
    }

    #[test]
    fn should_read_the_trusted_devslot_hosts_in_order() {
        let outcome = parse("devslot_trusted_hosts = [\"nova\", \"vega\"]\n").unwrap();

        assert_eq!(
            outcome.document.devslot_trusted_hosts,
            vec!["nova".to_owned(), "vega".to_owned()]
        );
    }

    #[test]
    fn should_ignore_a_trusted_devslot_host_out_of_bounds_and_a_duplicate() {
        let outcome =
            parse("devslot_trusted_hosts = [\"nova\", \"-bad\", \"nova\", \"\", \"a b\"]\n")
                .unwrap();

        assert_eq!(
            outcome.document.devslot_trusted_hosts,
            vec!["nova".to_owned()]
        );
    }

    #[test]
    fn should_start_with_no_trusted_devslot_host_when_the_key_is_absent() {
        assert_eq!(
            parse("").unwrap().document.devslot_trusted_hosts,
            Vec::<String>::new()
        );
    }

    #[test]
    fn should_write_the_trusted_devslot_hosts_before_the_tables_and_read_them_back() {
        let document = StoreDocument {
            devslot_trusted_hosts: vec!["nova".to_owned()],
            ..StoreDocument::default()
        };

        let text = render(None, &document);

        assert_eq!(
            (
                text.find("devslot_trusted_hosts") < text.find("[settings]"),
                parse(&text).unwrap().document.devslot_trusted_hosts
            ),
            (true, vec!["nova".to_owned()])
        );
    }

    #[test]
    fn should_remove_the_trusted_devslot_hosts_key_when_the_last_host_is_revoked() {
        let text = "devslot_trusted_hosts = [\"nova\"]\n";
        let mut document = parse(text).unwrap().document;
        document.devslot_trusted_hosts.clear();

        assert!(!render(Some(text), &document).contains("devslot_trusted_hosts"));
    }

    #[test]
    fn should_locate_the_offset_in_lines_and_characters() {
        let location = locate("ab\ncdé\nfg", &(7..8));

        assert_eq!(location, SourceLocation { line: 2, column: 4 });
    }

    #[test]
    fn should_read_the_devslot_settings_when_they_are_given() {
        let outcome =
            parse("[settings]\ndevslot_persist = true\ndevslot_stale = \"delete\"\n").unwrap();

        assert_eq!(
            (
                outcome.document.settings.devslot_persist,
                outcome.document.settings.devslot_stale
            ),
            (true, DevslotStale::Delete)
        );
    }

    #[test]
    fn should_default_the_devslot_settings_when_they_are_omitted() {
        let settings = parse("version = 1\n").unwrap().document.settings;

        assert_eq!(
            (settings.devslot_persist, settings.devslot_stale),
            (false, DevslotStale::Ask)
        );
    }

    #[test]
    fn should_reject_an_unknown_devslot_stale_value() {
        assert!(matches!(
            parse("[settings]\ndevslot_stale = \"maybe\"\n"),
            Err(StoreError::Parse { .. })
        ));
    }

    #[test]
    fn should_read_the_devslot_overrides_of_a_host_when_they_are_given() {
        let document =
            parse("[hosts.vega]\ndevslot_path = \"~/.cargo/bin/ds\"\ndevslot_persist = true\n")
                .unwrap()
                .document;
        let overrides = &document.hosts["vega"];

        assert_eq!(
            (&overrides.devslot_path, overrides.devslot_persist),
            (&Some("~/.cargo/bin/ds".to_owned()), Some(true))
        );
    }

    #[test]
    fn should_reject_a_host_when_its_devslot_path_is_empty() {
        assert!(matches!(
            parse("[hosts.vega]\ndevslot_path = \"\"\n"),
            Err(StoreError::Validation(_))
        ));
    }

    #[test]
    fn should_read_the_open_host_name_when_it_is_given() {
        let options = open_options_of("open = { host_name = \"my-app.localhost\" }").unwrap();

        assert_eq!(options.host_name.as_deref(), Some("my-app.localhost"));
    }

    #[test]
    fn should_reject_a_tunnel_when_its_open_host_name_is_invalid() {
        assert!(matches!(
            open_options_of("open = { host_name = \"evil.example\" }"),
            Err(StoreError::Validation(_))
        ));
    }

    #[test]
    fn should_not_write_the_devslot_settings_when_they_hold_their_defaults() {
        let rendered = render(None, &StoreDocument::default());

        assert!(!rendered.contains("devslot"), "{rendered}");
    }

    #[test]
    fn should_write_the_devslot_settings_when_they_differ_from_the_defaults() {
        let mut document = StoreDocument::default();
        document.settings.devslot_persist = true;
        document.settings.devslot_stale = DevslotStale::Delete;

        let rendered = render(None, &document);

        assert!(
            rendered.contains("devslot_persist = true")
                && rendered.contains("devslot_stale = \"delete\""),
            "{rendered}"
        );
    }

    #[test]
    fn should_keep_the_devslot_settings_in_the_file_when_they_return_to_their_defaults() {
        let text = "[settings]\ndevslot_persist = true # mine\n";
        let mut document = parse(text).unwrap().document;
        document.settings.devslot_persist = false;

        let rendered = render(Some(text), &document);

        assert!(
            rendered.contains("devslot_persist = false # mine"),
            "{rendered}"
        );
    }

    #[test]
    fn should_round_trip_the_devslot_keys_through_a_fresh_render() {
        let mut document = StoreDocument::default();
        document.settings.devslot_persist = true;
        document.settings.devslot_stale = DevslotStale::Delete;
        document.hosts.insert(
            "vega".to_owned(),
            HostOverrides {
                devslot_path: Some("~/bin/ds".to_owned()),
                devslot_persist: Some(false),
                ..HostOverrides::default()
            },
        );
        document.tunnels.push(TunnelDefinition {
            open: OpenOptions {
                host_name: Some("my-app.localhost".to_owned()),
                ..OpenOptions::default()
            },
            ..tunnel_on(TunnelKind::Local, 3333)
        });

        let rendered = render(None, &document);

        assert_eq!(parse(&rendered).unwrap().document, document);
    }
}
