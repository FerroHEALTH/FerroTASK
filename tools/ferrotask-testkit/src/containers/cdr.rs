// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! The reference CDR container: its configuration, its TLS and its reads.

use super::launch::{cdr_request, origin};
use super::runtime::start;
use super::{
    CDR, CDR_API_PATH, CDR_EXTENSIONS_PATH, CDR_READER_ISSUER, Cdr, CdrKind, FEED_ATTEMPTS,
    FEED_INTERVAL, HarnessError, await_readiness, container_error, mutual_tls_client,
};
use crate::tls::TlsMaterial;
use testcontainers::core::{CmdWaitFor, ExecCommand};
use testcontainers::{ContainerAsync, GenericImage, ImageExt};

/// Where the configuration file of an authenticated restart is copied in the
/// CDR container.
const CDR_AUTH_CONFIG: &str = "/etc/ferroehr-e2e/ferroehr.toml";

/// Where the listener's certificate, key and client authority of a mutual
/// TLS restart are copied in the CDR container.
const CDR_TLS_CERTIFICATE: &str = "/etc/ferroehr-e2e/tls/server.pem";
const CDR_TLS_KEY: &str = "/etc/ferroehr-e2e/tls/server.key";
const CDR_TLS_CLIENT_CA: &str = "/etc/ferroehr-e2e/tls/client-ca.pem";

impl Cdr {
    /// Returns which CDR was started.
    #[must_use]
    pub fn kind(&self) -> CdrKind {
        self.kind
    }

    /// Replaces the server with one that runs with authentication on,
    /// against the same database, its listener serving mutual TLS under
    /// `listener` when given, and returns once it is ready.
    ///
    /// It trusts `issuer` alone, with the rest of its `ferroehr.toml`
    /// (`FERROEHR_CONFIG`) in `extra`, such as `[authz.rbac]
    /// ehr_access_default = "restricted"`, which FerroEHR refuses while
    /// authentication is off. What the first server stored, the seed, the
    /// restrictions and the grants, stays; the base URL moves to the new
    /// server.
    ///
    /// # Errors
    ///
    /// Returns [`HarnessError::NotOffered`] on EHRbase,
    /// [`HarnessError::Container`] when the old server cannot be stopped or
    /// the new one started, and [`HarnessError::CdrNotReady`],
    /// with the tail of its log, when it does not become ready.
    pub async fn restart_authenticated(
        &mut self,
        issuer: &crate::issuer::TestIssuer,
        extra: &str,
        listener: Option<&TlsMaterial>,
    ) -> Result<(), HarnessError> {
        self.reference("an authenticated restart")?;
        self.server
            .stop()
            .await
            .map_err(|source| container_error(CDR, source))?;
        let extra = if listener.is_some() {
            format!(
                "{extra}\n[server.tls]\ncertificate_file = \"{CDR_TLS_CERTIFICATE}\"\n\
                 key_file = \"{CDR_TLS_KEY}\"\nclient_auth = \"required\"\n\
                 client_ca_file = \"{CDR_TLS_CLIENT_CA}\"\n"
            )
        } else {
            extra.to_owned()
        };
        let mut request = cdr_request(
            &self.database_name,
            &self.network,
            &self.material,
            self.options,
        )
        .with_env_var("FERROEHR__AUTH__ENABLED", "true")
        .with_env_var("FERROEHR_CONFIG", CDR_AUTH_CONFIG)
        .with_copy_to(
            CDR_AUTH_CONFIG,
            crate::issuer::TestIssuer::config(&extra).into_bytes(),
        );
        for (path, bytes) in issuer.files() {
            request = request.with_copy_to(path, bytes);
        }
        let mut probe = reqwest::Client::builder();
        if let Some(listener) = listener {
            request = request
                .with_copy_to(
                    CDR_TLS_CERTIFICATE,
                    listener.server_certificate().as_bytes().to_vec(),
                )
                .with_copy_to(CDR_TLS_KEY, listener.server_key().as_bytes().to_vec())
                .with_copy_to(CDR_TLS_CLIENT_CA, listener.ca().as_bytes().to_vec());
            probe = mutual_tls_client(listener)?;
        }
        let server = start(CDR, request, Vec::new()).await?;
        let origin = origin(&server, listener.is_some()).await?;
        if await_readiness(&format!("{origin}/health/readiness"), Some(probe))
            .await
            .is_err()
        {
            let mut log = server.stdout_to_vec().await.unwrap_or_default();
            log.extend(server.stderr_to_vec().await.unwrap_or_default());
            let text = String::from_utf8_lossy(&log);
            let tail: String = text
                .chars()
                .rev()
                .take(4000)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
                .collect();
            return Err(HarnessError::CdrNotReady { log: tail });
        }
        self.server = server;
        self.base_url = format!("{origin}{CDR_API_PATH}");
        self.extensions_url = format!("{origin}{CDR_EXTENSIONS_PATH}");
        Ok(())
    }

    /// Replaces the server as [`Cdr::restart_authenticated`] does, with its
    /// listener serving TLS 1.3 and requiring a client certificate
    /// (FerroEHR's `[server.tls] client_auth = "required"`), and returns the
    /// material a client trusts it by and presents: the authority that
    /// signed both certificates, and the client certificate and key. The
    /// base URL moves to `https`.
    ///
    /// # Errors
    ///
    /// Returns [`HarnessError::Tls`] when the material cannot be made, and
    /// otherwise as [`Cdr::restart_authenticated`].
    pub async fn restart_authenticated_mutual_tls(
        &mut self,
        issuer: &crate::issuer::TestIssuer,
        extra: &str,
    ) -> Result<TlsMaterial, HarnessError> {
        let listener =
            TlsMaterial::generate(&["localhost", "127.0.0.1"]).map_err(HarnessError::Tls)?;
        self.restart_authenticated(issuer, extra, Some(&listener))
            .await?;
        Ok(listener)
    }

    /// Returns the openEHR REST API root of the started CDR.
    #[must_use]
    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// Returns the root of the reference CDR's own extensions, the path its
    /// change feed (`/admin/outbox/{reader}`) lives under; on EHRbase, the
    /// same path below its REST root, where nothing is served.
    #[must_use]
    pub fn extensions_url(&self) -> &str {
        &self.extensions_url
    }

    /// Returns the CDR container.
    #[must_use]
    pub fn container(&self) -> &ContainerAsync<GenericImage> {
        &self.server
    }

    /// Deletes the EHR `ehr_id` through the ITS-REST admin group, which a
    /// CDR started with [`super::CdrOptions::admin`] serves; the CDR writes the
    /// EHR's `erase` tombstone in the deleting transaction.
    ///
    /// # Errors
    ///
    /// Returns [`HarnessError::NotOffered`] on EHRbase,
    /// [`HarnessError::Probe`] when the request cannot be sent and
    /// [`HarnessError::DeleteRefused`] for any answer but `204`.
    pub async fn delete_ehr(&self, ehr_id: &str) -> Result<(), HarnessError> {
        self.reference("the deletion that writes an erase tombstone")?;
        let url = format!("{}/admin/ehr/{ehr_id}", self.base_url);
        let probe = |source| HarnessError::Probe {
            url: url.clone(),
            source,
        };
        let response = reqwest::Client::builder()
            .build()
            .map_err(probe)?
            .delete(&url)
            .send()
            .await
            .map_err(probe)?;
        let status = response.status();
        if status == reqwest::StatusCode::NO_CONTENT {
            Ok(())
        } else {
            Err(HarnessError::DeleteRefused { status })
        }
    }

    /// Grants `reader` the CDR's change feed and returns once the CDR
    /// serves it, so every later commit writes its outbox row for `reader`.
    ///
    /// The grant is committed in the CDR's party store on the operator's
    /// authority, as its documentation states for a deployment's first
    /// grant (`ferroehr party-binding grant`), and the CDR takes it up on a
    /// later request: until then it answers the feed `404`.
    ///
    /// # Errors
    ///
    /// Returns [`HarnessError::NotOffered`] on EHRbase,
    /// [`HarnessError::Container`] when the command cannot be run,
    /// [`HarnessError::GrantRefused`] when it fails, [`HarnessError::Probe`]
    /// when a feed read cannot be sent, and [`HarnessError::FeedRefused`]
    /// when the CDR does not serve the feed within twenty reads.
    pub async fn grant_change_feed(&self, reader: &str) -> Result<(), HarnessError> {
        self.grant_change_feed_to(CDR_READER_ISSUER, reader, reader)
            .await
    }

    /// Grants `reader` the CDR's change feed for the OAuth 2.0 client
    /// `client_id` of `issuer`, which binds that client to an `AGENT` of the
    /// CDR's party store, and returns once the CDR serves the feed, so
    /// every later commit writes its outbox row for `reader`. It is run
    /// while authentication is off, before a restart with it on.
    ///
    /// # Errors
    ///
    /// As [`Cdr::grant_change_feed`].
    pub async fn grant_change_feed_to(
        &self,
        issuer: &str,
        client_id: &str,
        reader: &str,
    ) -> Result<(), HarnessError> {
        self.reference("the change feed")?;
        let element = format!("reader={reader}");
        self.grant(
            reader,
            &[
                "--issuer",
                issuer,
                "--client-id",
                client_id,
                "--operation",
                "read_change_feed",
                "--element",
                &element,
            ],
        )
        .await?;
        let url = format!(
            "{}/admin/outbox/{reader}?limit=1&domain=clinical",
            self.extensions_url
        );
        let http = reqwest::Client::new();
        let mut attempt = 1;
        loop {
            let response = http
                .get(&url)
                .send()
                .await
                .map_err(|source| HarnessError::Probe {
                    url: url.clone(),
                    source,
                })?;
            let status = response.status();
            if status == reqwest::StatusCode::OK {
                return Ok(());
            }
            if status != reqwest::StatusCode::NOT_FOUND || attempt >= FEED_ATTEMPTS {
                return Err(HarnessError::FeedRefused { url, status });
            }
            attempt += 1;
            tokio::time::sleep(FEED_INTERVAL).await;
        }
    }

    /// Grants the OAuth 2.0 client `client_id` of `issuer` the CDR's
    /// `commit_composition` with the origin `relay` and the one facility
    /// `facility_issuer` and `facility_id` name, and returns the id of the
    /// `AGENT` the grant binds the client to, which the CDR names as the
    /// committer of the client's commits. It is run while authentication is
    /// off, before a restart with it on.
    ///
    /// `ferroehr party-binding grant` writes a text element alone, so the
    /// facility, an identifier element, is added to the `ROLE` through the
    /// Demographic API (FerroEHR book, "Operational policy", "What a system
    /// client may do").
    ///
    /// # Errors
    ///
    /// As [`Cdr::grant_change_feed`], [`HarnessError::RoleRefused`] when the
    /// `ROLE` cannot be read or written, and [`HarnessError::NotOffered`] on
    /// a CDR other than the reference CDR.
    #[expect(
        clippy::disallowed_types,
        reason = "the grant's report and the ROLE are JSON on the wire"
    )]
    pub async fn grant_commit_composition(
        &self,
        issuer: &str,
        client_id: &str,
        facility_issuer: &str,
        facility_id: &str,
    ) -> Result<String, HarnessError> {
        self.reference("a system client's commit grant")?;
        let report = self
            .grant(
                client_id,
                &[
                    "--issuer",
                    issuer,
                    "--client-id",
                    client_id,
                    "--operation",
                    "commit_composition",
                    "--element",
                    "origin=relay",
                ],
            )
            .await?;
        let report: serde_json::Value =
            serde_json::from_slice(&report).map_err(|error| HarnessError::GrantRefused {
                what: client_id.to_owned(),
                stderr: format!("an unreadable report: {error}"),
            })?;
        let named = |key| report.get(key).and_then(serde_json::Value::as_str);
        let (Some(agent), Some(role)) = (named("agent"), named("role")) else {
            return Err(HarnessError::GrantRefused {
                what: client_id.to_owned(),
                stderr: format!("a report naming no AGENT and ROLE: {report}"),
            });
        };
        let refused = |what, status, body| HarnessError::RoleRefused { what, status, body };
        let url = format!("{}/demographic/role/{role}", self.base_url);
        let probe = |source| HarnessError::Probe {
            url: url.clone(),
            source,
        };
        let http = reqwest::Client::new();
        let read = http.get(&url).send().await.map_err(probe)?;
        let status = read.status();
        let version = read
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|value| value.to_str().ok())
            .map(str::to_owned);
        let body = read.text().await.map_err(probe)?;
        let (Some(version), true) = (version, status.is_success()) else {
            return Err(refused("read", status, body));
        };
        let mut role: serde_json::Value = serde_json::from_str(&body)
            .map_err(|error| refused("read", status, error.to_string()))?;
        let Some(items) = role
            .pointer_mut("/capabilities/0/credentials/items")
            .and_then(serde_json::Value::as_array_mut)
        else {
            return Err(refused("read", status, body));
        };
        // NOTE: FerroEHR's openEHR-DEMOGRAPHIC-ROLE.grant.v1.0.0: id10 is the slot of a scope element whose value is an identifier.
        items.push(serde_json::json!({
            "_type": "ELEMENT", "archetype_node_id": "id10",
            "name": { "_type": "DV_CODED_TEXT", "value": "facility",
                "defining_code": { "_type": "CODE_PHRASE",
                    "terminology_id": { "_type": "TERMINOLOGY_ID", "value": "openehr_access" },
                    "code_string": "facility" } },
            "value": { "_type": "DV_IDENTIFIER", "issuer": facility_issuer, "id": facility_id },
        }));
        let written = http
            .put(&url)
            .header(reqwest::header::IF_MATCH, version)
            .json(&role)
            .send()
            .await
            .map_err(probe)?;
        let status = written.status();
        if !status.is_success() {
            let body = written.text().await.map_err(probe)?;
            return Err(refused("write", status, body));
        }
        Ok(agent.to_owned())
    }

    /// Grants the OAuth 2.0 client `client_id` of `issuer` the CDR's
    /// `query_system_wide`, without which its `system/aql-*` scopes count for
    /// nothing (FerroEHR book, "SMART scopes"), so it registers and runs its
    /// stored queries. It is run while authentication is off, before a
    /// restart with it on.
    ///
    /// # Errors
    ///
    /// Returns [`HarnessError::Container`] when the command cannot be run,
    /// [`HarnessError::GrantRefused`] when it fails, and
    /// [`HarnessError::NotOffered`] on a CDR other than the reference CDR.
    pub async fn grant_system_queries(
        &self,
        issuer: &str,
        client_id: &str,
    ) -> Result<(), HarnessError> {
        self.reference("a system client's query grant")?;
        self.grant(
            client_id,
            &[
                "--issuer",
                issuer,
                "--client-id",
                client_id,
                "--operation",
                "query_system_wide",
            ],
        )
        .await
        .map(drop)
    }

    /// Grants the OAuth 2.0 client `client_id` of `issuer` the CDR's
    /// `scim_provision` for logins of `binding_issuer` under the scope
    /// `ferroehr/scim`, handing out the one role `NURSE` of
    /// `role_terminology` (FerroEHR book, "SCIM 2.0"). It is run while
    /// authentication is off, before a restart with it on.
    ///
    /// # Errors
    ///
    /// As [`Cdr::grant_system_queries`].
    pub async fn grant_provisioning(
        &self,
        issuer: &str,
        client_id: &str,
        binding_issuer: &str,
        role_terminology: &str,
    ) -> Result<(), HarnessError> {
        self.reference("the provisioning of people")?;
        self.grant(
            client_id,
            &[
                "--issuer",
                issuer,
                "--client-id",
                client_id,
                "--operation",
                "scim_provision",
                "--element",
                &format!("binding_issuer={binding_issuer}"),
                "--element",
                "token_scope=ferroehr/scim",
                "--element",
                &format!("role_terminology={role_terminology}"),
                "--element",
                "role=NURSE",
            ],
        )
        .await
        .map(drop)
    }

    /// Commits a grant in the CDR's party store on the operator's authority,
    /// running `ferroehr party-binding grant` with `arguments` in its
    /// container, and returns what it printed: its JSON report.
    async fn grant(&self, what: &str, arguments: &[&str]) -> Result<Vec<u8>, HarnessError> {
        let failed = |source| container_error(CDR, source);
        let mut command = vec!["/usr/local/bin/ferroehr", "party-binding", "grant"];
        command.extend_from_slice(arguments);
        let mut exec = self
            .server
            .exec(ExecCommand::new(command).with_cmd_ready_condition(CmdWaitFor::exit()))
            .await
            .map_err(failed)?;
        if exec.exit_code().await.map_err(failed)? != Some(0) {
            let stderr = exec.stderr_to_vec().await.map_err(failed)?;
            return Err(HarnessError::GrantRefused {
                what: what.to_owned(),
                stderr: String::from_utf8_lossy(&stderr).into_owned(),
            });
        }
        exec.stdout_to_vec().await.map_err(failed)
    }

    /// Returns the database container the CDR was started against.
    #[must_use]
    pub fn database(&self) -> &ContainerAsync<GenericImage> {
        &self.database
    }

    /// Refuses `what` unless this is the reference CDR, which alone offers
    /// its extensions.
    fn reference(&self, what: &'static str) -> Result<(), HarnessError> {
        match self.kind {
            CdrKind::Reference => Ok(()),
            CdrKind::Ehrbase => Err(HarnessError::NotOffered {
                cdr: CdrKind::Ehrbase.name(),
                what,
            }),
        }
    }
}
