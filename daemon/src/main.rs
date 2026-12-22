mod agent_config;
mod api;
mod auth;
mod cache;
mod config;
mod events;
mod ghostty;
mod herdr;
mod herdrcore;
mod model;
mod rex;
mod scroll_policy;
mod self_update;
mod sync;
mod terminal;
mod update;

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Instant;

use anyhow::{bail, Context, Result};
use tokio::signal::unix::{signal, SignalKind};
use tracing::{info, warn};

use crate::cache::SessionCache;
use crate::config::Config;
use crate::events::EventBus;
use crate::update::UpdateWatcher;

#[derive(Clone)]
pub struct AppState {
    pub config: Arc<Config>,
    pub cache: Arc<SessionCache>,
    pub core: herdrcore::CoreClient,
    pub core_focus: Arc<std::sync::Mutex<Option<herdrcore::CoreFocus>>>,
    pub core_read: Arc<
        std::sync::Mutex<
            std::collections::HashMap<String, crate::herdrcore::CoreReadMark>,
        >,
    >,
    /// Tells every Core event subscriber that another client's read-ack
    /// changed the snapshot (Core has no global focus/seen RPC).
    pub core_read_changed: tokio::sync::broadcast::Sender<()>,
    pub bus: Arc<EventBus>,
    /// Rex backend: hub connection, status cache, read marks.
    pub rex: rex::RexBackend,
    pub terminals: Arc<terminal::TerminalRegistry>,
    pub updater: UpdateWatcher,
    pub self_updater: Arc<self_update::SelfUpdater>,
    pub started_at: Instant,
}

#[tokio::main]
async fn main() -> Result<()> {
    let config = Config::parse(std::env::args().skip(1))?;

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "herdr_mobile_daemon=info".into()),
        )
        .init();

    if config.print_token {
        println!("{}", auth::generate_token());
        return Ok(());
    }

    let bind: SocketAddr = config
        .bind
        .parse()
        .with_context(|| format!("invalid --bind address {:?}", config.bind))?;
    if !is_loopback(&bind) && !config.allow_remote_bind {
        bail!(
            "refusing to bind non-loopback address {bind} without --allow-remote-bind; \
             the daemon speaks plain HTTP and must stay behind an SSH tunnel or tailnet"
        );
    }
    if !is_loopback(&bind) && config.token.is_none() {
        bail!(
            "refusing to bind non-loopback address {bind} without a bearer token; \
             set --token or HERDR_MOBILE_TOKEN, or the snapshot/pane/terminal APIs \
             are open to anyone on the network"
        );
    }
    if !is_loopback(&bind) {
        warn!("binding non-loopback address {bind}; ensure the network path is trusted (tailnet/VPN)");
    }

    let herdr = herdr::HerdrClient::new(config.herdr_socket.clone(), config.herdr_bin.clone());
    let core = herdrcore::CoreClient::new(config.core_socket.clone());
    let rex = rex::RexBackend::new(config.rex_socket.clone());
    // The hub runs when Rex is the default backend, or when a Rex server is
    // there to talk to (a client may pick Rex per request with a header).
    if config.backend == config::Backend::Rex || std::path::Path::new(&config.rex_socket).exists() {
        rex.ensure_started();
    }
    let config = Arc::new(config);
    let cache = Arc::new(SessionCache::new(herdr.clone()));
    let bus = Arc::new(EventBus::new());
    let terminals = Arc::new(terminal::TerminalRegistry::new(herdr.clone(), cache.clone()));
    let updater = UpdateWatcher::new(cache.clone(), bus.clone());
    updater.spawn();

    // Prime from Herdr before accepting traffic, but stay up if Herdr is down: /v1/health
    // reports ok:false and the resync loop keeps retrying in the background.
    // A Rex daemon never reads Herdr: the user's Herdr session (if any) is
    // not its business, and Herdr requests can still pick it per request.
    let herdr_backend = config.backend != config::Backend::Rex;
    if herdr_backend { match cache.refresh_from_herdr().await {
        Ok(summary) => info!(
            revision = summary.revision,
            workspaces = summary.workspaces,
            "primed session cache from herdr"
        ),
        Err(e) => warn!("herdr unreachable at startup ({e:#}); serving degraded health until it returns"),
    } }

    // Herdr event subscription loop; owns cache updates and the Android event broadcast.
    if herdr_backend {
        let cache = cache.clone();
        let bus = bus.clone();
        tokio::spawn(async move { cache::run_resync_loop(cache, bus).await });
    }

    let state = AppState {
        config,
        cache,
        core,
        core_focus: Arc::new(std::sync::Mutex::new(None)),
        core_read: Arc::new(std::sync::Mutex::new(std::collections::HashMap::new())),
        core_read_changed: {
            let (tx, _) = tokio::sync::broadcast::channel(16);
            tx
        },
        bus,
        rex,
        terminals,
        updater,
        self_updater: Arc::new(self_update::SelfUpdater::default()),
        started_at: Instant::now(),
    };

    let app = api::router(state.clone());

    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .with_context(|| format!("cannot bind {bind}"))?;
    info!("herdr-mobile-daemon listening on {bind}");

    axum::serve(listener, app)
        .with_graceful_shutdown(shutdown_signal(state))
        .await
        .context("http server failed")?;
    Ok(())
}

async fn shutdown_signal(state: AppState) {
    let mut term = signal(SignalKind::terminate()).expect("SIGTERM handler");
    let mut int = signal(SignalKind::interrupt()).expect("SIGINT handler");
    tokio::select! {
        _ = term.recv() => info!("received SIGTERM, shutting down"),
        _ = int.recv() => info!("received SIGINT, shutting down"),
    }
    // Graceful shutdown waits for in-flight REST handlers, and a wedged Core
    // RPC has its own 15s timeout. The release contract is ~5s: force the
    // process out after the terminal deadline if a handler refuses to end.
    tokio::spawn(async {
        tokio::time::sleep(std::time::Duration::from_secs(6)).await;
        std::process::exit(0);
    });
    state.terminals.shutdown().await;
}

fn is_loopback(addr: &SocketAddr) -> bool {
    match addr {
        SocketAddr::V4(v4) => v4.ip().is_loopback(),
        SocketAddr::V6(v6) => v6.ip().is_loopback(),
    }
}
