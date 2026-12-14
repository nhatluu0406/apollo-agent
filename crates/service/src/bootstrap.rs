use std::net::SocketAddr;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use anyhow::{Context, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use hyper_util::rt::{TokioExecutor, TokioIo};
use hyper_util::server::conn::auto::Builder as ServerBuilder;
use hyper_util::service::TowerToHyperService;
use socket2::{Domain, Socket, Type};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use uuid::Uuid;

use crate::api::{router, ApiContext};
use crate::discovery;
use crate::profile::{acquire_session, prepare_data_root, ProfileSession};
use crate::runtime::RuntimeState;
use crate::tls;

pub struct RunningService {
    _session: ProfileSession,
    shutdown_tx: Option<oneshot::Sender<()>>,
    join: tokio::task::JoinHandle<Result<()>>,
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
        self.join.await.context("join serve task")?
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
    let data_root_for_task = session.data_root.clone();
    let inflight = Arc::new(AtomicUsize::new(0));
    let inflight_for_loop = inflight.clone();
    let join = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = &mut shutdown_rx => {
                    runtime.begin_draining();
                    break;
                }
                accepted = listener.accept() => {
                    let (stream, _) = accepted?;
                    let acceptor = acceptor.clone();
                    let app = app.clone();
                    let inflight = inflight_for_loop.clone();
                    inflight.fetch_add(1, Ordering::SeqCst);
                    tokio::spawn(async move {
                        let result: anyhow::Result<()> = async {
                            let tls = acceptor.accept(stream).await?;
                            let io = TokioIo::new(tls);
                            let svc = TowerToHyperService::new(app);
                            if let Err(err) = ServerBuilder::new(TokioExecutor::new())
                                .http1_only()
                                .serve_connection(io, svc)
                                .await
                            {
                                tracing::debug!("connection error: {err}");
                            }
                            Ok(())
                        }
                        .await;
                        inflight.fetch_sub(1, Ordering::SeqCst);
                        if let Err(err) = result {
                            tracing::debug!(error = %err, "connection closed");
                        }
                    });
                }
            }
        }
        while inflight.load(Ordering::SeqCst) > 0 {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        let _ = discovery::remove(&data_root_for_task);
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
        _session: session,
        shutdown_tx: Some(shutdown_tx),
        join,
        data_root: stored_root,
        profile_id,
        instance_id,
        port,
        bearer_token,
    })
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
