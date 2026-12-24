use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use hyper::server::conn::http1::Builder as Http1Builder;
use hyper_util::rt::TokioIo;
use hyper_util::service::TowerToHyperService;
use socket2::{Domain, Socket, Type};
use tokio::net::TcpListener;
use tokio::sync::{oneshot, watch, Notify};
use tokio::task::JoinSet;
use uuid::Uuid;

const TLS_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const DRAIN_GRACE_PERIOD: Duration = Duration::from_secs(2);

use crate::api::{router, ApiContext, FixtureHooks};
use crate::discovery;
use crate::executor::{spawn_executor, ExecutorConfig};
use crate::profile::{acquire_session_with_probe, prepare_data_root, ProfileSession};
use crate::runtime::{Clock, RuntimeState, ShutdownController, SystemClock};
use crate::store::StateStore;
use crate::tls;

pub struct RunningService {
    shutdown: Arc<ShutdownController>,
    /// Keeps a watch receiver alive before discovery so shutdown can latch without a waiter.
    _shutdown_foreground_hold: watch::Receiver<bool>,
    runtime: RuntimeState,
    join: tokio::task::JoinHandle<Result<()>>,
    executor_shutdown_tx: Option<watch::Sender<bool>>,
    executor_join: Option<tokio::task::JoinHandle<()>>,
    pub work_notify: Arc<Notify>,
    pub store: StateStore,
    pub workspaces: Arc<crate::workspace::Workspaces>,
    // Dropped after the serve task finishes and store drops so SQLite closes and the profile lock releases last.
    _runner_diagnostics: crate::diagnostics::RunnerDiagnostics,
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

    pub fn shutdown_foreground(&self) -> watch::Receiver<bool> {
        self.shutdown.subscribe_foreground()
    }

    pub fn shutdown_accepted(&self) -> bool {
        self.shutdown.is_accepted()
    }

    pub async fn shutdown(mut self) -> Result<()> {
        self.shutdown.force_signal(&self.runtime);
        if let Some(tx) = self.executor_shutdown_tx.take() {
            let _ = tx.send(true);
            self.work_notify.notify_waiters();
        }
        let result = self.join.await.context("join serve task")?;
        if let Some(exec_join) = self.executor_join.take() {
            let _ = exec_join.await;
        }
        // Close SQLite and wait for any in-flight blocking DB work to finish
        // BEFORE releasing the exclusive profile owner lock.
        let store_to_close = self.store.clone();
        tokio::task::spawn_blocking(move || store_to_close.close())
            .await
            .context("join sqlite close task")?;
        drop(self.store);
        drop(self._runner_diagnostics);
        drop(self._session);
        result
    }
}

#[derive(Default, Clone)]
pub struct ListenerMetrics {
    /// Fixture-owned accept counter for this listener instance (integration tests).
    pub tcp_accept_counter: Option<Arc<AtomicUsize>>,
    /// Fixture-owned request counters and transport fault hooks (integration tests).
    pub fixture_hooks: FixtureHooks,
    /// Optional controlled clock for deterministic decision expiry tests.
    pub clock: Option<Arc<dyn Clock>>,
    /// Executor configuration (decision TTL and internal test hooks).
    pub executor_config: ExecutorConfig,
    /// When false, `features.shutdown` is absent and POST shutdown returns capability_unavailable.
    pub shutdown_enabled: Option<bool>,
    /// Optional delay inserted after accept-loop shutdown signal before drain (tests).
    pub shutdown_drain_delay: Option<Duration>,
    /// Optional workspace operation synchronization hook (integration tests).
    pub workspace_hook: Option<Arc<dyn crate::workspace::OperationHook>>,
    /// Optional profile backup hook (integration tests).
    pub backup_hook: Option<Arc<dyn crate::backup::BackupHook>>,
}

pub async fn start_service(data_root: &Path) -> Result<RunningService> {
    start_service_with_metrics(data_root, ListenerMetrics::default()).await
}

pub async fn start_service_with_metrics(
    data_root: &Path,
    metrics: ListenerMetrics,
) -> Result<RunningService> {
    let data_root = prepare_data_root(data_root)?;
    let clock: Arc<dyn Clock> = metrics.clock.unwrap_or_else(|| Arc::new(SystemClock));
    let mut executor_config = metrics.executor_config;
    crate::execution::register_production(
        &mut executor_config.execution.adapters,
        &mut executor_config.report_steps,
    );
    let execution = executor_config.execution.clone();
    let probe: Arc<dyn crate::execution::EffectProbe> = Arc::new(execution.adapters.clone());
    let session = acquire_session_with_probe(data_root.clone(), clock, Some(probe))?;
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
    let store = session.store.clone();
    let workspaces = Arc::new(crate::workspace::Workspaces::new(
        store.clone(),
        &session.data_root,
        metrics.workspace_hook.clone(),
    ));
    // Workspace recovery runs under the owner lock before the listener accepts mutations.
    if let Err(err) = workspaces.recover_on_startup() {
        tracing::warn!(code = err.code(), "workspace recovery did not complete");
    }
    let work_notify = Arc::new(Notify::new());
    let runner_diagnostics =
        crate::diagnostics::RunnerDiagnostics::initialize(&session.data_root, &store);
    if let Some(producer) = runner_diagnostics.producer() {
        executor_config.diagnostics = Some(producer);
    }
    executor_config.workspaces = Some(Arc::clone(&workspaces));
    let reviewed_report = !executor_config.report_steps.is_empty();
    let (executor_shutdown_tx, executor_shutdown_rx) = watch::channel(false);
    let executor_join = spawn_executor(
        store.clone(),
        session.data_root.clone(),
        Arc::clone(&work_notify),
        executor_shutdown_rx,
        executor_config,
    );
    let mutation_abort_notify = metrics
        .fixture_hooks
        .mutation_fault
        .as_ref()
        .map(|fault| Arc::clone(&fault.abort_conn));
    if let Some(enabled) = metrics.shutdown_enabled {
        runtime.set_shutdown_enabled(enabled);
    }
    let listener = bind_loopback()?;
    let port = listener.local_addr()?.port();
    runtime.set_port(port);

    let acceptor = tls_bundle.acceptor.clone();
    let (shutdown_tx, mut shutdown_rx) = oneshot::channel();
    let shutdown = Arc::new(ShutdownController::new(shutdown_tx));
    let app = router(ApiContext {
        runtime: runtime.clone(),
        store: store.clone(),
        data_root: session.data_root.clone(),
        work_notify: Arc::clone(&work_notify),
        fixture_hooks: metrics.fixture_hooks,
        execution,
        shutdown: Arc::clone(&shutdown),
        workspaces: Arc::clone(&workspaces),
        backups: Arc::new(crate::backup::ProfileBackups::new(
            store.clone(),
            Arc::clone(&workspaces),
            &session.data_root,
            metrics.backup_hook.clone(),
        )),
        reviewed_report,
    });
    let (drain_tx, drain_rx) = watch::channel(false);
    let data_root_for_task = session.data_root.clone();
    let tcp_accept_counter = metrics.tcp_accept_counter;
    let shutdown_drain_delay = metrics.shutdown_drain_delay;
    let runtime_for_accept = runtime.clone();
    let join = tokio::spawn(async move {
        let mut connections = JoinSet::new();
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => {
                    runtime_for_accept.begin_draining();
                    if let Some(delay) = shutdown_drain_delay {
                        tokio::time::sleep(delay).await;
                    }
                    break;
                }
                Some(_) = connections.join_next(), if !connections.is_empty() => {}
                accepted = listener.accept() => {
                    let (stream, _) = accepted?;
                    if let Some(counter) = tcp_accept_counter.as_ref() {
                        counter.fetch_add(1, Ordering::Relaxed);
                    }
                    let acceptor = acceptor.clone();
                    let app = app.clone();
                    let mut conn_shutdown_rx = drain_rx.clone();
                    let conn_abort_notify = mutation_abort_notify.clone();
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
                                biased;
                                _ = wait_for_optional_notify(conn_abort_notify.as_deref()) => {
                                    return Ok(());
                                }
                                res = &mut conn => {
                                    if res.is_err() {
                                        tracing::debug!(code = "connection_error", "connection ended with an error");
                                    }
                                }
                                _ = wait_for_shutdown(&mut conn_shutdown_rx) => {
                                    conn.as_mut().graceful_shutdown();
                                    if conn.await.is_err() {
                                        tracing::debug!(code = "connection_error", "connection ended with an error during drain");
                                    }
                                }
                            }
                            Ok(())
                        }
                        .await;
                        if result.is_err() {
                            tracing::debug!(code = "connection_closed", "connection closed");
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
    let shutdown_foreground_hold = shutdown.subscribe_foreground();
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
        shutdown,
        _shutdown_foreground_hold: shutdown_foreground_hold,
        runtime,
        join,
        executor_shutdown_tx: Some(executor_shutdown_tx),
        executor_join: Some(executor_join),
        work_notify,
        store,
        workspaces,
        _runner_diagnostics: runner_diagnostics,
        _session: session,
        data_root: stored_root,
        profile_id,
        instance_id,
        port,
        bearer_token,
    })
}

async fn wait_for_optional_notify(notify: Option<&tokio::sync::Notify>) {
    match notify {
        Some(n) => n.notified().await,
        None => std::future::pending().await,
    }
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
    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .init();
    let service = start_service_with_metrics(data_root, ListenerMetrics::default()).await?;
    let mut shutdown_req = service.shutdown_foreground();
    tracing::info!(
        profile = %service.profile_id,
        instance = %service.instance_id,
        port = service.port,
        "apollo serve ready"
    );
    let ctrl_c = async {
        match tokio::signal::ctrl_c().await {
            Ok(()) => {}
            Err(_) => {
                tracing::debug!(
                    code = "ctrl_c_unavailable",
                    "ctrl_c handler unavailable; waiting for authenticated shutdown"
                );
                std::future::pending::<()>().await
            }
        }
    };
    if !service.shutdown_accepted() && !*shutdown_req.borrow_and_update() {
        tokio::select! {
            _ = ctrl_c => {}
            _ = shutdown_req.changed() => {}
        }
    }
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
