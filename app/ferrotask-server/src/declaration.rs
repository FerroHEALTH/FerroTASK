// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! Whether A2b may run: the CDR's declaration that it binds a system caller
//! by every EHDS Art 8 restriction (`docs/architecture.md` sections 10.3 and
//! 11.3).
//!
//! Start never waits on the CDR. The declaration is unread until the
//! service identity's adapter reads the CDR's discovery document, which it
//! does at once and then every `capability_interval_seconds` of the `cdr`
//! runtime setting. Only a read that finds the capability enables A2b; while
//! the declaration is unread, missing, or unknown after a failed read, every
//! A2b action becomes an A2a proposal and the health document says why. The
//! settings validation refuses turning `unattended_clinical` on only against
//! a CDR that answered without the declaration. FerroTASK's own design.

use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use ferrohealth_health::registry::{Check, HealthIndicator, Outcome};
use ferrotask_cdr::capability::RESTRICTION_BINDS_SYSTEM;
use ferrotask_cdr::credentials::ServiceCdr;
use tokio::sync::watch;

use crate::config::credentials::PrivacyCdr;
use crate::settings::snapshot::{SettingsCache, first_read};

/// What FerroTASK knows of the CDR's declaration.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Declaration {
    /// Not read yet, or unknown since the last read failed.
    #[default]
    Unread,
    /// The CDR declares the capability.
    Declared,
    /// The CDR answered without the capability.
    Undeclared,
}

/// The replica's view of the declaration; cheap to clone, clones share it.
#[derive(Debug, Clone, Default)]
pub struct CdrDeclaration {
    state: Arc<Mutex<Declaration>>,
}

impl CdrDeclaration {
    /// Returns a view that starts at `state`.
    #[must_use]
    pub fn new(state: Declaration) -> Self {
        Self {
            state: Arc::new(Mutex::new(state)),
        }
    }

    /// Returns what is known now.
    #[must_use]
    pub fn state(&self) -> Declaration {
        *self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Returns whether an A2b action may apply: only after a read found the
    /// capability, the `cdr_binds_system_caller` of an A2b check.
    #[must_use]
    pub fn binds_system_caller(&self) -> bool {
        self.state() == Declaration::Declared
    }

    /// Reads the declaration through `cdr` and returns what is known after
    /// it; a failed read leaves it unknown, so A2b is suspended.
    pub async fn refresh(&self, cdr: &ServiceCdr) -> Declaration {
        let read = match cdr.cdr().binds_system_caller().await {
            Ok(true) => Declaration::Declared,
            Ok(false) => Declaration::Undeclared,
            Err(error) => {
                tracing::warn!(error = %error, "the CDR's declaration could not be read; A2b is suspended");
                Declaration::Unread
            }
        };
        let previous = std::mem::replace(
            &mut *self.state.lock().unwrap_or_else(PoisonError::into_inner),
            read,
        );
        if previous == Declaration::Declared && read == Declaration::Undeclared {
            tracing::error!(
                capability = RESTRICTION_BINDS_SYSTEM,
                "the CDR no longer declares that it binds a system caller by every restriction; every A2b action becomes an A2a proposal"
            );
        }
        read
    }

    /// Reads the declaration once the settings are read, so the first read
    /// asks the CDR they name, and then every `capability_interval_seconds`
    /// until `stop` is set.
    pub async fn run(
        self,
        cdr: ServiceCdr,
        settings: Arc<SettingsCache>,
        mut stop: watch::Receiver<bool>,
    ) {
        if !first_read(settings.read(), &mut stop).await {
            return;
        }
        loop {
            self.refresh(&cdr).await;
            let seconds = settings.in_force(|groups| groups.cdr.capability_interval_seconds);
            tokio::select! {
                () = tokio::time::sleep(Duration::from_secs(u64::from(seconds.max(1)))) => {}
                changed = stop.changed() => {
                    if changed.is_err() || *stop.borrow() {
                        return;
                    }
                }
            }
        }
    }
}

/// Starts reading the declaration into `declaration` under the service
/// identity `identity`, at the CDR the `cdr` setting names.
///
/// An adapter that does not build is logged and nothing reads, so A2b stays
/// suspended.
#[must_use]
pub fn start(
    identity: &PrivacyCdr,
    settings: &Arc<SettingsCache>,
    declaration: CdrDeclaration,
    stop: watch::Receiver<bool>,
) -> Option<tokio::task::JoinHandle<()>> {
    match crate::cdr::service_cdr(identity, settings, None) {
        Ok(cdr) => Some(tokio::spawn(declaration.run(
            cdr,
            Arc::clone(settings),
            stop,
        ))),
        Err(error) => {
            tracing::error!(error = %error, "the CDR declaration reader does not start; A2b stays suspended");
            None
        }
    }
}

/// The name the declaration indicator answers under in the readiness
/// document.
pub const NAME: &str = "cdr_declaration";

/// Returns the declaration indicator's outcome: up while
/// `unattended_clinical` is off or the CDR declares the capability, and
/// degraded naming why A2b actions become proposals otherwise.
#[must_use]
pub fn outcome(unattended_clinical: bool, declaration: Declaration) -> Outcome {
    match (unattended_clinical, declaration) {
        (false, _) | (true, Declaration::Declared) => Outcome::up(),
        (true, Declaration::Unread) => Outcome::degraded(
            "A2b is suspended: the CDR's declaration that it binds a system caller by every \
             restriction is not read; every A2b action becomes an A2a proposal",
        ),
        (true, Declaration::Undeclared) => Outcome::degraded(format!(
            "A2b is off: the CDR's discovery document does not declare {RESTRICTION_BINDS_SYSTEM}; \
             every A2b action becomes an A2a proposal"
        )),
    }
}

/// Degraded while `unattended_clinical` is on and A2b cannot apply.
///
/// Degraded keeps the replica ready, since A2a proposals and every other
/// output still serve. No specification governs this: our own design.
#[derive(Debug, Clone)]
pub struct DeclarationIndicator {
    declaration: CdrDeclaration,
    settings: Arc<SettingsCache>,
}

impl DeclarationIndicator {
    /// Returns the indicator over `declaration` and the `automation`
    /// setting of `settings`.
    #[must_use]
    pub fn new(declaration: CdrDeclaration, settings: Arc<SettingsCache>) -> Self {
        Self {
            declaration,
            settings,
        }
    }
}

impl HealthIndicator for DeclarationIndicator {
    fn name(&self) -> &'static str {
        NAME
    }

    fn check(&self) -> Check<'_> {
        Box::pin(async move {
            let unattended = self
                .settings
                .current()
                .is_ok_and(|snapshot| snapshot.groups().automation.unattended_clinical);
            outcome(unattended, self.declaration.state())
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use crate::config::credentials::PrivacyCdr;
    use crate::settings::snapshot::{SettingsCache, assert_waits_for_the_first_read};

    use super::CdrDeclaration;

    #[tokio::test]
    async fn the_declaration_reader_reads_nothing_before_the_first_read() {
        let cache = SettingsCache::unread().await;
        let cdr = crate::cdr::service_cdr(&PrivacyCdr::invented(), &cache, None).unwrap();
        let (stopping, stop) = tokio::sync::watch::channel(false);
        assert_waits_for_the_first_read(
            &cache,
            &stopping,
            CdrDeclaration::default().run(cdr, Arc::clone(&cache), stop),
        );
    }
}
