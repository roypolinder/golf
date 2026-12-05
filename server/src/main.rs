//! Polinder Golf server: Laravel for Rust serves the site, the API and `/up`; a raw WebSocket
//! route next to it runs the game. `golf migrate --force` and the other Laravel console commands
//! work as usual; with no arguments (or `serve`) it runs the server.
//!
//! Zero-downtime deploys: `kill -USR1` makes this instance stop taking new rooms and exit once its
//! running matches are over (at most DRAIN_MAX_MINUTES). SIGTERM saves every room and tells the
//! players to reconnect, so their room continues on the next instance from the start of the hole.

mod game;
mod http;
mod store;
mod ws;

use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

laravel::db::migrations!(fn migrations = "database/migrations");

fn app() -> laravel::Application {
    laravel::Application::configure()
        .with_migrations(migrations())
        .with_routing(|routing, _| {
            routing.routes(http::routes).health("/up");
        })
        .create()
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().collect();
    if args.len() > 1 && args[1] != "serve" {
        return app().run();
    }
    let rt = tokio::runtime::Builder::new_multi_thread().enable_all().build().expect("tokio runtime");
    rt.block_on(serve())
}

async fn serve() -> ExitCode {
    let app = app();
    if let Err(e) = app.boot().await {
        eprintln!("boot failed: {e}");
        return ExitCode::FAILURE;
    }
    let _ = store::APP.set(app.clone());
    let host = std::env::var("SERVER_HOST").unwrap_or_else(|_| "127.0.0.1".into());
    let port: u16 = std::env::var("SERVER_PORT").ok().and_then(|p| p.parse().ok()).unwrap_or(3200);
    let instance = format!("{port}-{}", std::process::id());
    let hub = game::Hub::new(instance.clone());
    let _ = http::HUB.set(hub.clone());

    // keep our rooms' leases alive, and clean up leases of dead instances
    {
        let hub = hub.clone();
        tokio::spawn(async move {
            let mut n = 0u32;
            loop {
                tokio::time::sleep(Duration::from_secs(5)).await;
                let codes = hub.codes();
                let inst = hub.instance.clone();
                if !codes.is_empty()
                    && let Err(e) = store::scope(async || store::heartbeat(&codes, &inst).await).await
                {
                    eprintln!("heartbeat: {e}");
                }
                n += 1;
                if n % 720 == 1 {
                    let _ = store::scope(async || store::cleanup_rooms().await).await;
                }
            }
        });
    }

    let ws_hub = hub.clone();
    let router = app.into_router().route(
        "/ws",
        axum::routing::get(move |headers: axum::http::HeaderMap, upgrade: axum::extract::ws::WebSocketUpgrade| {
            ws::handler(ws_hub.clone(), headers, upgrade)
        }),
    );
    let listener = match tokio::net::TcpListener::bind((host.as_str(), port)).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cannot listen on {host}:{port}: {e}");
            return ExitCode::FAILURE;
        }
    };
    println!("golf {instance} listening on http://{host}:{port}");
    let stop = shutdown_signal(hub.clone());
    if let Err(e) = axum::serve(listener, router).with_graceful_shutdown(stop).await {
        eprintln!("server error: {e}");
        return ExitCode::FAILURE;
    }
    ExitCode::SUCCESS
}

/// Resolves when the server should stop: SIGTERM/SIGINT (rooms are handed over), or a finished
/// drain after SIGUSR1.
async fn shutdown_signal(hub: Arc<game::Hub>) {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate()).expect("SIGTERM handler");
    let mut int = signal(SignalKind::interrupt()).expect("SIGINT handler");
    let mut usr1 = signal(SignalKind::user_defined1()).expect("SIGUSR1 handler");
    let drain_max = Duration::from_secs(60 * std::env::var("DRAIN_MAX_MINUTES").ok().and_then(|v| v.parse().ok()).unwrap_or(45));
    let mut drain_started: Option<std::time::Instant> = None;
    loop {
        tokio::select! {
            _ = term.recv() => break,
            _ = int.recv() => break,
            _ = usr1.recv() => {
                if drain_started.is_none() {
                    println!("draining: no new rooms; exiting when the running matches are over");
                    hub.drain();
                    drain_started = Some(std::time::Instant::now());
                }
            }
            _ = tokio::time::sleep(Duration::from_secs(2)) => {
                if let Some(s) = drain_started {
                    if hub.room_count() == 0 {
                        println!("drained, exiting");
                        return;
                    }
                    if s.elapsed() > drain_max {
                        println!("drain time is up, handing over the remaining rooms");
                        break;
                    }
                }
            }
        }
    }
    println!("shutting down: handing rooms over");
    hub.shutdown().await;
}
