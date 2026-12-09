//! The hosts whose devslot links open without a confirmation.

use std::sync::Arc;

use crate::blocking::run_blocking;
use crate::runtime::engine::{Engine, EngineError};
use crate::runtime::events::EngineEvent;
use crate::store::is_devslot_host_alias;

impl Engine {
    /// The hosts whose devslot links open without a confirmation, in the
    /// order they were trusted.
    #[must_use]
    pub fn devslot_trusted_hosts(&self) -> Vec<String> {
        self.inner.store.document().devslot_trusted_hosts
    }

    /// Trusts a host: its devslot links open without a confirmation from
    /// now on. Does nothing when the host is already trusted. Other trusted
    /// hosts and the settings are never touched.
    ///
    /// # Errors
    ///
    /// [`EngineError::InvalidDevslotHost`] when `host` is out of the bounds
    /// of a devslot link, and a store error when the file cannot be written.
    pub async fn trust_devslot_host(&self, host: &str) -> Result<(), EngineError> {
        if !is_devslot_host_alias(host) {
            return Err(EngineError::InvalidDevslotHost(host.to_owned()));
        }
        self.change_trusted_hosts(|hosts| {
            if hosts.iter().any(|trusted| trusted == host) {
                return false;
            }
            hosts.push(host.to_owned());
            true
        })
        .await
    }

    /// Stops trusting a host: its links ask for a confirmation again. Does
    /// nothing when the host is not trusted. Other trusted hosts and the
    /// settings are never touched.
    ///
    /// # Errors
    ///
    /// A store error when the file cannot be written.
    pub async fn untrust_devslot_host(&self, host: &str) -> Result<(), EngineError> {
        self.change_trusted_hosts(|hosts| {
            let before = hosts.len();
            hosts.retain(|trusted| trusted != host);
            hosts.len() != before
        })
        .await
    }

    /// Reads the list, changes it and writes it back under the mutation
    /// lock, so that two changes never overwrite each other. `change` tells
    /// whether it modified the list; nothing is written when it did not.
    async fn change_trusted_hosts(
        &self,
        change: impl FnOnce(&mut Vec<String>) -> bool,
    ) -> Result<(), EngineError> {
        let _serialized = self.inner.mutation.lock().await;
        self.ensure_running()?;
        let mut document = self.inner.store.document();
        if !change(&mut document.devslot_trusted_hosts) {
            return Ok(());
        }
        let store = Arc::clone(&self.inner.store);
        run_blocking(move || store.save(document)).await?;
        self.inner.bus.publish(EngineEvent::ConfigReloaded);
        Ok(())
    }
}
