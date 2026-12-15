// SPDX-FileCopyrightText: Cadasto B.V.
// SPDX-License-Identifier: BUSL-1.1

//! A store primary with a streaming standby behind one address, for a case
//! that promotes the standby under running servers.
//!
//! [`standby_pair`] starts the store's pinned PostgreSQL twice on one
//! network under the same TLS material: the primary, and a standby made by
//! `pg_basebackup` over TLS with the primary verified, streaming from it
//! (PostgreSQL 19 documentation, section 26.2). The servers reach them
//! through one address, a TCP forwarder in the test process, as a cluster
//! manager's virtual address does. [`StandbyPair::promote`] waits until
//! the standby has replayed everything the primary wrote, fences the
//! primary by stopping it, moves the address to the standby, closing every
//! connection through it, and promotes the standby with `pg_promote()`
//! (section 26.2.8), which starts a new timeline. No specification governs
//! the topology: our own design.

use std::net::SocketAddr;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use testcontainers::core::{CmdWaitFor, ExecCommand, IntoContainerPort, WaitFor};
use testcontainers::{ContainerAsync, GenericImage, ImageExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::{AbortHandle, JoinHandle};

use crate::containers::runtime::start;
use crate::containers::tls_postgres::{
    TLS_HBA, postgres_health_check, tls_entrypoint_with, tls_postgres_request,
};
use crate::containers::{
    HarnessError, POSTGRES_DB, POSTGRES_PORT, POSTGRES_ROLE, PinnedImage, container_error,
    store_postgres,
};
use crate::tls::TlsMaterial;

/// How long a promotion waits for the standby to replay the primary's WAL.
const CATCH_UP_BUDGET: Duration = Duration::from_secs(60);

/// How long a promotion sleeps between two reads of the replay position.
const CATCH_UP_INTERVAL: Duration = Duration::from_millis(200);

/// The `pg_hba.conf` of the primary: [`TLS_HBA`] and the standby's
/// replication connection over TLS with a password.
fn primary_hba() -> String {
    format!("hostssl replication all all scram-sha-256\\n{TLS_HBA}")
}

/// The standby's preparation: it waits for the primary, copies it with
/// `pg_basebackup` over TLS with the primary verified, and streams from it.
fn standby_prepare(primary: &str) -> String {
    let conninfo = format!(
        "host={primary} port={POSTGRES_PORT} user={POSTGRES_ROLE} password={POSTGRES_ROLE} \
         sslmode=verify-full sslrootcert=/run/ferrotask-tls/ca.crt"
    );
    format!(
        "install -o postgres -g postgres -m 644 /tls/ca.crt /run/ferrotask-tls/ca.crt; \
         until pg_isready -h {primary} -p {POSTGRES_PORT}; do sleep 1; done; \
         if [ ! -s \"$PGDATA/PG_VERSION\" ]; then \
           install -d -o postgres -g postgres -m 700 \"$PGDATA\"; \
           gosu postgres pg_basebackup -d '{conninfo}' -D \"$PGDATA\" -X stream -R; \
           echo \"primary_conninfo = '{conninfo}'\" >> \"$PGDATA/postgresql.auto.conf\"; \
         fi; "
    )
}

/// The address the servers reach the store by, moved from the primary to
/// the standby on promotion.
#[derive(Debug)]
struct Address {
    local: SocketAddr,
    target: Arc<Mutex<u16>>,
    connections: Arc<Mutex<Vec<AbortHandle>>>,
    accept: JoinHandle<()>,
}

impl Address {
    /// Listens on the loopback and forwards each connection to `target`, a
    /// host port.
    async fn forward(image: PinnedImage, target: u16) -> Result<Self, HarnessError> {
        let listener = TcpListener::bind(("127.0.0.1", 0))
            .await
            .map_err(|source| HarnessError::Forwarder {
                image: image.repository,
                source,
            })?;
        let local = listener
            .local_addr()
            .map_err(|source| HarnessError::Forwarder {
                image: image.repository,
                source,
            })?;
        let target = Arc::new(Mutex::new(target));
        let connections = Arc::new(Mutex::new(Vec::new()));
        let accept = tokio::spawn(accept(
            listener,
            Arc::clone(&target),
            Arc::clone(&connections),
        ));
        Ok(Self {
            local,
            target,
            connections,
            accept,
        })
    }

    /// Moves the address to `target` and closes every connection made
    /// through it before.
    fn move_to(&self, target: u16) {
        *self.target.lock().unwrap_or_else(PoisonError::into_inner) = target;
        for connection in self
            .connections
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain(..)
        {
            connection.abort();
        }
    }
}

impl Drop for Address {
    fn drop(&mut self) {
        self.accept.abort();
        self.move_to(0);
    }
}

/// Accepts each connection and copies it both ways to the current target.
async fn accept(
    listener: TcpListener,
    target: Arc<Mutex<u16>>,
    connections: Arc<Mutex<Vec<AbortHandle>>>,
) {
    while let Ok((mut client, _)) = listener.accept().await {
        let port = *target.lock().unwrap_or_else(PoisonError::into_inner);
        let copy = tokio::spawn(async move {
            // NOTE: no specification governs this: our own design; a target that refuses closes
            // the client's connection, as a virtual address with no server behind it does.
            if let Ok(mut server) = TcpStream::connect(("127.0.0.1", port)).await {
                let _copied = tokio::io::copy_bidirectional(&mut client, &mut server).await;
            }
        });
        connections
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(copy.abort_handle());
    }
}

/// A store primary with a streaming standby behind one address, torn down
/// when it is dropped.
#[derive(Debug)]
pub struct StandbyPair {
    image: PinnedImage,
    primary: ContainerAsync<GenericImage>,
    standby: ContainerAsync<GenericImage>,
    standby_port: u16,
    address: Address,
    material: TlsMaterial,
}

impl StandbyPair {
    /// Returns the connection URL of the superuser through the one address,
    /// with the server verified (`sslmode=verify-full`).
    #[must_use]
    pub fn url(&self) -> String {
        format!(
            "postgres://{POSTGRES_ROLE}:{POSTGRES_ROLE}@localhost:{}/{POSTGRES_DB}?sslmode=verify-full",
            self.address.local.port()
        )
    }

    /// Returns the PEM certificate of the authority both servers'
    /// certificates chain to.
    #[must_use]
    pub fn ca(&self) -> &str {
        self.material.ca()
    }

    /// Waits until the standby has replayed everything the primary wrote,
    /// stops the primary, moves the address to the standby, closing every
    /// connection through it, and promotes the standby.
    ///
    /// # Errors
    ///
    /// Returns [`HarnessError::Container`] when a container command fails,
    /// [`HarnessError::NotReady`] when the standby does not catch up in time
    /// and [`HarnessError::Promotion`] when `pg_promote()` does not report a
    /// promotion.
    pub async fn promote(&self) -> Result<(), HarnessError> {
        let written = psql(self.image, &self.primary, "SELECT pg_current_wal_lsn()").await?;
        let caught_up = format!("SELECT pg_last_wal_replay_lsn() >= '{written}'::pg_lsn");
        let deadline = tokio::time::Instant::now() + CATCH_UP_BUDGET;
        while psql(self.image, &self.standby, &caught_up).await? != "t" {
            if tokio::time::Instant::now() >= deadline {
                return Err(HarnessError::NotReady {
                    url: format!("the standby replaying to {written}"),
                    budget: CATCH_UP_BUDGET,
                });
            }
            tokio::time::sleep(CATCH_UP_INTERVAL).await;
        }
        self.primary
            .stop()
            .await
            .map_err(|source| container_error(self.image, source))?;
        self.address.move_to(self.standby_port);
        let promoted = psql(self.image, &self.standby, "SELECT pg_promote(true, 60)").await?;
        if promoted == "t" {
            Ok(())
        } else {
            Err(HarnessError::Promotion { answered: promoted })
        }
    }
}

/// Runs `sql` with `psql` in `container` as the superuser over its socket
/// and returns what it printed, trimmed.
async fn psql(
    image: PinnedImage,
    container: &ContainerAsync<GenericImage>,
    sql: &str,
) -> Result<String, HarnessError> {
    let failed = |source| container_error(image, source);
    let mut exec = container
        .exec(
            ExecCommand::new(["psql", "-U", POSTGRES_ROLE, "-d", POSTGRES_DB, "-tAc", sql])
                .with_cmd_ready_condition(CmdWaitFor::exit()),
        )
        .await
        .map_err(failed)?;
    let out = exec.stdout_to_vec().await.map_err(failed)?;
    Ok(String::from_utf8_lossy(&out).trim().to_owned())
}

/// Starts the store's PostgreSQL as a primary with a streaming standby and
/// returns them once both accept connections, behind one address that
/// leads to the primary.
///
/// The superuser and its password are `task_super` and the database is
/// `ferrotask`, as [`crate::containers::postgres`] starts them.
///
/// # Errors
///
/// Returns [`HarnessError::PostgresRelease`] when the release variable names
/// no pinned release, [`HarnessError::Tls`] when the certificates cannot be
/// made, [`HarnessError::Container`] when a container is refused and
/// [`HarnessError::Forwarder`] when the address cannot listen.
pub async fn standby_pair() -> Result<StandbyPair, HarnessError> {
    let image = store_postgres()?;
    let (network, primary_name, standby_name) = names();
    let material = TlsMaterial::generate(&["localhost", "127.0.0.1", &primary_name])
        .map_err(HarnessError::Tls)?;
    let primary_request = tls_postgres_request(image, &material, POSTGRES_ROLE, POSTGRES_DB)
        .with_env_var("POSTGRES_USER", POSTGRES_ROLE)
        .with_env_var("POSTGRES_PASSWORD", POSTGRES_ROLE)
        .with_env_var("POSTGRES_DB", POSTGRES_DB)
        .with_cmd([
            "-c".to_owned(),
            tls_entrypoint_with(image, &primary_hba(), "", ""),
        ])
        .with_network(network.clone())
        .with_container_name(primary_name.clone());
    let primary = start(image, primary_request, vec![WaitFor::healthcheck()]).await?;
    let standby_request = image
        .image()
        .with_exposed_port(POSTGRES_PORT.tcp())
        .with_entrypoint("/bin/sh")
        .with_health_check(postgres_health_check(POSTGRES_ROLE, POSTGRES_DB))
        .with_copy_to("/tls/server.key", material.server_key().as_bytes().to_vec())
        .with_copy_to(
            "/tls/server.crt",
            material.server_certificate().as_bytes().to_vec(),
        )
        .with_copy_to("/tls/ca.crt", material.ca().as_bytes().to_vec())
        .with_cmd([
            "-c".to_owned(),
            tls_entrypoint_with(image, &primary_hba(), &standby_prepare(&primary_name), ""),
        ])
        .with_network(network)
        .with_container_name(standby_name);
    let standby = start(image, standby_request, vec![WaitFor::healthcheck()]).await?;
    let primary_port = host_port(image, &primary).await?;
    let standby_port = host_port(image, &standby).await?;
    let address = Address::forward(image, primary_port).await?;
    Ok(StandbyPair {
        image,
        primary,
        standby,
        standby_port,
        address,
        material,
    })
}

/// Returns the host port `container`'s PostgreSQL port is published on.
async fn host_port(
    image: PinnedImage,
    container: &ContainerAsync<GenericImage>,
) -> Result<u16, HarnessError> {
    container
        .get_host_port_ipv4(POSTGRES_PORT.tcp())
        .await
        .map_err(|source| container_error(image, source))
}

/// The network and the two container names of one pair, unique to this
/// harness.
fn names() -> (String, String, String) {
    let id = crate::containers::launch::unique_suffix();
    (
        format!("ferrotask-e2e-store-{id}"),
        format!("ferrotask-e2e-store-primary-{id}"),
        format!("ferrotask-e2e-store-standby-{id}"),
    )
}
