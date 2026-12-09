//! The requests of the devslot links that open without a confirmation: the
//! decision, and the list of trusted hosts.

use std::net::IpAddr;
use std::time::Instant;

use ipc::protocol::{
    DevslotConfirmationReasonDto, DevslotOpenLinkParams, DevslotOpenLinkResultDto,
    DevslotTrustParams, IpcError, ResponsePayload,
};

use super::{DaemonHandler, engine_error_to_ipc};
use crate::daemon::devslot_mapping::{instance_ref_from_dto, up_to_payload};

const LOCALHOST_NAME: &str = "localhost";

impl DaemonHandler {
    /// Opens the instance of a link when the daemon may decide alone, in
    /// this order: the host must be in the `ssh_config`, the user must trust
    /// it, the tunnels must listen on this computer only, and the host must
    /// not be over its limit. Nothing connects before every check passed.
    /// The attempt counts against the limit as soon as it is allowed, so a
    /// link that fails (an instance that does not exist, a code that
    /// resolves to nothing) counts like one that succeeds.
    pub(super) async fn open_devslot_link(
        &self,
        params: &DevslotOpenLinkParams,
    ) -> Result<ResponsePayload, IpcError> {
        let host = params.host.as_str();
        self.ensure_known_host(host).await?;
        if let Some(reason) = self.find_reason_to_confirm(host) {
            return Ok(needs_confirmation(reason));
        }
        let up = self
            .engine
            .devslot_up_unattended(host, instance_ref_from_dto(&params.instance))
            .await
            .map_err(engine_error_to_ipc)?;
        let opening = self.open_devslot_application(&up, true).await;
        let result = up_to_payload(&up, opening)?;
        Ok(ResponsePayload::DevslotOpenLink(
            DevslotOpenLinkResultDto::Opened {
                result: Box::new(result),
            },
        ))
    }

    fn find_reason_to_confirm(&self, host: &str) -> Option<DevslotConfirmationReasonDto> {
        if !self
            .engine
            .devslot_trusted_hosts()
            .iter()
            .any(|trusted| trusted == host)
        {
            return Some(DevslotConfirmationReasonDto::Untrusted);
        }
        let bind_address = self.engine.snapshot().settings.default_bind_address;
        if !is_loopback_address(&bind_address) {
            return Some(DevslotConfirmationReasonDto::NotLoopback);
        }
        if !self.devslot_link_limiter.try_acquire(host, Instant::now()) {
            return Some(DevslotConfirmationReasonDto::RateLimited);
        }
        None
    }

    pub(super) async fn trust_devslot_host(
        &self,
        params: &DevslotTrustParams,
    ) -> Result<ResponsePayload, IpcError> {
        let host = params.host.as_str();
        self.ensure_known_host(host).await?;
        self.engine
            .trust_devslot_host(host)
            .await
            .map_err(engine_error_to_ipc)?;
        Ok(ResponsePayload::empty())
    }

    pub(super) async fn untrust_devslot_host(
        &self,
        params: &DevslotTrustParams,
    ) -> Result<ResponsePayload, IpcError> {
        self.engine
            .untrust_devslot_host(params.host.as_str())
            .await
            .map_err(engine_error_to_ipc)?;
        Ok(ResponsePayload::empty())
    }
}

fn needs_confirmation(reason: DevslotConfirmationReasonDto) -> ResponsePayload {
    ResponsePayload::DevslotOpenLink(DevslotOpenLinkResultDto::NeedsConfirmation { reason })
}

/// Whether tunnels listening on `address` stay on this computer.
fn is_loopback_address(address: &str) -> bool {
    let bare = address
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(address);
    bare.eq_ignore_ascii_case(LOCALHOST_NAME)
        || bare
            .parse::<IpAddr>()
            .is_ok_and(|parsed| parsed.is_loopback())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn should_accept_the_loopback_addresses() {
        for address in [
            "127.0.0.1",
            "127.1.2.3",
            "::1",
            "[::1]",
            "localhost",
            "LocalHost",
        ] {
            assert!(is_loopback_address(address), "{address}");
        }
    }

    #[test]
    fn should_refuse_the_addresses_that_leave_the_computer() {
        for address in ["0.0.0.0", "::", "192.0.2.10", "", "example.com", "*"] {
            assert!(!is_loopback_address(address), "{address}");
        }
    }
}
