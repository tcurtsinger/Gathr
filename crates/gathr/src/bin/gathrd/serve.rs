//! The HTTP server: what `axum::serve` does, with hyper's half-closed connections on (1209). Off,
//! hyper watches each request's socket for the client hanging up; on Windows, with the service's
//! runtime threads short of CPU, that watch flooded the I/O driver and a request sat for up to
//! 30 s. axum's `serve` can't turn it on. HTTP/1 only: every client talks to 127.0.0.1 in it, or
//! is a paired computer whose streams `remote` hands here.

use std::future::Future;
use std::io::ErrorKind;
use std::time::Duration;

use axum::{Extension, Router};
use hyper_util::rt::TokioIo;
use hyper_util::service::TowerToHyperService;
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::net::TcpListener;
use tokio::sync::watch;

use crate::api::Paired;

/// How long a stop waits for the requests under way: past the grace a sign-in's engine gets to close
/// at shutdown. A connection can hold one for good (a request half sent, a stream nobody ends), and
/// the engines close only after it (G162).
pub const FINISH_WAIT: Duration = crate::turns::CLOSE_GRACE.saturating_add(Duration::from_secs(5));

/// Serves connections with `router`, local ones and paired computers' alike, so a stop waits for them all.
#[derive(Clone)]
pub struct Server {
    router: Router,
    /// Each connection holds a receiver, so `closed` returns once the last one has ended.
    open: watch::Sender<()>,
    closing: watch::Sender<bool>,
}

impl Server {
    pub fn new(router: Router) -> Server {
        Server {
            router,
            open: watch::channel(()).0,
            closing: watch::channel(false).0,
        }
    }

    /// The same server for a paired computer's streams: each request carries its id.
    pub fn paired(&self, id: String) -> Server {
        let router = self.router.clone().layer(Extension(Paired(id)));
        Server {
            router,
            ..self.clone()
        }
    }

    /// One HTTP/1 connection, with upgrades, until it ends or a stop lets its requests finish. None once stopping.
    pub fn connection(&self, io: impl AsyncRead + AsyncWrite + Unpin + Send + 'static) {
        if *self.closing.borrow() {
            return;
        }
        let service = TowerToHyperService::new(self.router.clone());
        let (mut closing, held) = (self.closing.subscribe(), self.open.subscribe());
        tokio::spawn(async move {
            let connection = hyper::server::conn::http1::Builder::new()
                .half_close(true)
                .serve_connection(TokioIo::new(io), service)
                .with_upgrades();
            let mut connection = std::pin::pin!(connection);
            tokio::select! {
                _ = connection.as_mut() => {}
                () = async { _ = closing.wait_for(|c| *c).await } => {
                    connection.as_mut().graceful_shutdown();
                    let _ = connection.await;
                }
            }
            drop(held);
        });
    }
}

/// Serves `listener` until `stop` ends, then lets the requests under way finish, for `FINISH_WAIT`:
/// how many connections were still open then, if any.
pub async fn serve(listener: TcpListener, server: Server, stop: impl Future<Output = ()>) -> usize {
    let mut stop = std::pin::pin!(stop);
    loop {
        let stream = tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok((stream, _)) => stream,
                Err(e) => {
                    // As axum: a connection that failed before it was taken is skipped, and
                    // anything else (no handles left, say) waits a moment rather than spinning.
                    let lost = matches!(
                        e.kind(),
                        ErrorKind::ConnectionAborted | ErrorKind::ConnectionReset | ErrorKind::ConnectionRefused
                    );
                    if !lost {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                    continue;
                }
            },
            () = &mut stop => break,
        };
        server.connection(stream);
    }
    drop(listener);
    server.closing.send_replace(true);
    match tokio::time::timeout(FINISH_WAIT, server.open.closed()).await {
        Ok(()) => 0,
        Err(_) => server.open.receiver_count(),
    }
}
