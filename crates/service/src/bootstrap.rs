use std::net::SocketAddr;
use std::path::Path;
#[cfg(debug_assertions)]
use std::sync::atomic::{AtomicUsize, Ordering};
#[cfg(debug_assertions)]
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use anyhow::{Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use hyper::server::conn::http1::Builder as Http1Builder;
use hyper_util::rt::TokioIo;
use hyper_util::service::TowerToHyperService;
use socket2::{Domain, Socket, Type};
use tokio::net::TcpListener;
use tokio::sync::{oneshot, watch};
use tokio::task::JoinSet;
use uuid::Uuid;

const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const DRAIN_GRACE_PERIOD: Duration = Duration::from_secs(2);

#[cfg(debug_assertions)]
static TEST_TCP_ACCEPT_COUNTER: OnceLock<Mutex<Option<Arc<AtomicUsize>>>> = OnceLock::new();

/// Counts loopback TCP accepts on the next `start_service` listener (debug integration tests).
#[cfg(debug_assertions)]
#[allow(dead_code)]
pub fn set_test_tcp_accept_counter(counter: Option<Arc<AtomicUsize>>) {
    let slot = TEST_TCP_ACCEPT_COUNTER.get_or_init(|| Mutex::new(None));
    *slot.lock().expect("test accept counter lock") = counter;
}

use crate::api::{router, ApiContext};
use crate::discovery;
use crate::profile::{acquire_session, prepare_data_root, ProfileSession};
use crate::runtime::RuntimeState;
use crate::tls;

pub struct RunningService {
    shutdown_tx: Option<oneshot::Sender<()>>,
    join: tokio::task::JoinHandle<Result<()>>,
    // Dropped after the serve task finishes so SQLite closes and the profile lock releases last.
    _session: ProfileSession,
    pub data_root: std::path::PathBuf,
    pub profile_id: Uuid,
    pub instance_id: Uuid,
    pub port: u16,
    pub bearer_token: String,
}

impl RunningService {
    pub fn is_serve_alive(&self) -> bool {
        !self.join.is_finished()
    }

    pub async fn shutdown(mut self) -> Result<()> {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }
        let result = self.join.await.context("join serve task")?;
        drop(self._session);
        result
    }
}

pub async fn start_service(data_root: &Path) -> Result<RunningService> {
    let data_root = prepare_data_root(data_root)?;
    let session = acquire_session(data_root.clone())?;
    let instance_id = Uuid::new_v4();
    let mut bearer_bytes = [0u8; 32];
    getrandom::fill(&mut bearer_bytes).map_err(|e| anyhow::anyhow!(e.to_string()))?;
    let bearer_token = URL_SAFE_NO_PAD.encode(bearer_bytes);
    let (tls_bundle, _leaf) = tls::generate_instance_tls()?;

    let runtime = RuntimeState::new(
        session.profile_id,
        instance_id,
        bearer_token.clone(),
        apollo_core::DB_SCHEMA_VERSION,
    );
    let app = router(ApiContext {
        runtime: runtime.clone(),
    });

    let listener = bind_loopback()?;
    let port = listener.local_addr()?.port();
    runtime.set_port(port);

    let acceptor = tls_bundle.acceptor.clone();
    let (shutdown_tx, mut shutdown_rx) = oneshot::channel();
    let (drain_tx, drain_rx) = watch::channel(false);
    let data_root_for_task = session.data_root.clone();
    #[cfg(debug_assertions)]
    let tcp_accept_counter = TEST_TCP_ACCEPT_COUNTER
        .get()
        .and_then(|slot| slot.lock().ok().and_then(|guard| guard.clone()));
    let join = tokio::spawn(async move {
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => {
                    runtime.begin_draining();
                    break;
                }
                Some(_) = connections.join_next(), if !connections.is_empty() => {}
                accepted = listener.accept() => {
                    let (stream, _) = accepted?;
                    #[cfg(debug_assertions)]
                    if let Some(counter) = tcp_accept_counter.as_ref() {
                        counter.fetch_add(1, Ordering::Relaxed);
                    }
                    let acceptor = acceptor.clone();
                    let app = app.clone();
                    let mut conn_shutdown_rx = drain_rx.clone();
                    connections.spawn(async move {
                        let result: anyhow::Result<()> = async {
                            let tls = tokio::select! {
                                biased;
                                _ = wait_for_shutdown(&mut conn_shutdown_rx) => return Ok(()),
                                accepted = tokio::time::timeout(
                                    TLS_HANDSHAKE_TIMEOUT,
                                    acceptor.accept(stream),
                                ) => {
                                    accepted.context("tls handshake timed out")??
                                }
                            };
                            if *conn_shutdown_rx.borrow() {
                                return Ok(());
                            }
                            let io = TokioIo::new(tls);
                            let svc = TowerToHyperService::new(app);
                            let conn = Http1Builder::new().serve_connection(io, svc);
                            tokio::pin!(conn);
                            tokio::select! {
                                res = &mut conn => {
                                    if let Err(err) = res {
                                        tracing::debug!("connection error: {err}");
                                    }
                                }
                                _ = wait_for_shutdown(&mut conn_shutdown_rx) => {
                                    conn.as_mut().graceful_shutdown();
                                    if let Err(err) = conn.await {
                                        tracing::debug!("connection error during drain: {err}");
                                    }
                                }
                            }
                            Ok(())
                        }
                        .await;
                        if let Err(err) = result {
                            tracing::debug!(error = %err, "connection closed");
                        }
                    });
                }
            }
        }
        // Stop accepting, drain in-flight connections with a bounded grace period,
        // then remove discovery and close the listener before ProfileSession drops.
        let _ = drain_tx.send(true);
        let drain_deadline = tokio::time::Instant::now() + DRAIN_GRACE_PERIOD;
        while !connections.is_empty() {
            match tokio::time::timeout_at(drain_deadline, connections.join_next()).await {
                Ok(Some(_)) => {}
                Ok(None) => break,
                Err(_) => {
                    tracing::warn!(
                        remaining = connections.len(),
                        "drain grace period elapsed; aborting remaining connections"
                    );
                    connections.abort_all();
                    while connections.join_next().await.is_some() {}
                    break;
                }
            }
        }
        let _ = discovery::remove(&data_root_for_task);
        drop(listener);
        Ok(())
    });

    wait_for_listener(port).await?;
    discovery::publish(
        &session.data_root,
        session.profile_id,
        instance_id,
        port,
        &tls_bundle.ca_cert_pem,
        &bearer_token,
    )?;

    let profile_id = session.profile_id;
    let stored_root = session.data_root.clone();
    Ok(RunningService {
        shutdown_tx: Some(shutdown_tx),
        join,
        _session: session,
        data_root: stored_root,
        profile_id,
        instance_id,
        port,
        bearer_token,
    })
}

async fn wait_for_shutdown(rx: &mut watch::Receiver<bool>) {
    if *rx.borrow_and_update() {
        return;
    }
    while rx.changed().await.is_ok() {
        if *rx.borrow() {
            return;
        }
    }
}

async fn wait_for_listener(port: u16) -> Result<()> {
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            if tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
                .await
                .is_ok()
            {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    })
    .await
    .context("listener accept probe timed out")?;
    Ok(())
}

pub async fn serve_foreground(data_root: &Path) -> Result<()> {
    tracing_subscriber::fmt::init();
    let service = start_service(data_root).await?;
    tracing::info!(
        profile = %service.profile_id,
        instance = %service.instance_id,
        port = service.port,
        "apollo serve ready"
    );
    tokio::signal::ctrl_c().await?;
    service.shutdown().await?;
    Ok(())
}

fn bind_loopback() -> Result<TcpListener> {
    let socket = Socket::new(Domain::IPV4, Type::STREAM, None)?;
    socket.set_reuse_address(false)?;
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Networking::WinSock::{
            setsockopt, SOL_SOCKET, SO_EXCLUSIVEADDRUSE,
        };
        let flag: u32 = 1;
        let ret = unsafe {
            setsockopt(
                socket.as_raw_socket() as usize,
                SOL_SOCKET,
                SO_EXCLUSIVEADDRUSE,
                &flag as *const _ as *const _,
                std::mem::size_of_val(&flag) as i32,
            )
        };
        if ret != 0 {
            anyhow::bail!("SO_EXCLUSIVEADDRUSE failed");
        }
    }
    socket.bind(&SocketAddr::from(([127, 0, 0, 1], 0)).into())?;
    socket.listen(128)?;
    socket.set_nonblocking(true)?;
    let listener = TcpListener::from_std(socket.into())?;
    Ok(listener)
}
