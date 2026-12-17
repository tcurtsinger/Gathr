//! Streaming transport for an authenticated agent's local provider.
use super::runtime_pool::{ModelPin, Pool, strict};
use axum::body::{Body, Bytes, HttpBody};
use axum::http::{Request, Response, StatusCode, header};
use hyper::body::{Frame, Incoming};
use hyper_util::rt::TokioIo;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use tokio::net::TcpStream;
use tokio::sync::OwnedSemaphorePermit;

/// The route authenticates the engine token and matches its agent before calling this.
/// Only Responses and model discovery are reachable; discovery never loads weights.
pub async fn forward(
    pool: Arc<Pool>,
    agent: &str,
    path: &str,
    mut request: Request<Body>,
) -> Response<Body> {
    if !matches!(
        (request.method().as_str(), path),
        ("POST", "/responses") | ("GET", "/models")
    ) {
        return empty(StatusCode::NOT_FOUND);
    }
    let Some(pin) = pool.active(agent) else {
        return empty(StatusCode::SERVICE_UNAVAILABLE);
    };
    let permit = if path == "/responses" {
        match pool.request_slot().await {
            Ok(permit) => Some(permit),
            Err(_) => return empty(StatusCode::SERVICE_UNAVAILABLE),
        }
    } else {
        None
    };
    let upstream = format!(
        "{}/{}",
        pin.server().base_url(),
        path.trim_start_matches('/')
    );
    let Ok(uri) = upstream.parse::<axum::http::Uri>() else {
        return empty(StatusCode::BAD_GATEWAY);
    };
    let port = uri.port_u16().expect("managed port");
    let Ok(stream) = TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).await else {
        return empty(StatusCode::BAD_GATEWAY);
    };
    let Ok((mut sender, connection)) =
        hyper::client::conn::http1::handshake(TokioIo::new(stream)).await
    else {
        return empty(StatusCode::BAD_GATEWAY);
    };
    let driver = tokio::spawn(connection);
    let abort = Abort(driver.abort_handle());
    *request.uri_mut() = format!("/v1{path}").parse().expect("fixed route");
    request.headers_mut().remove(header::AUTHORIZATION);
    request.headers_mut().remove(header::COOKIE);
    request.headers_mut().remove(header::HOST);
    request.headers_mut().insert(
        header::HOST,
        format!("127.0.0.1:{port}").parse().expect("host"),
    );
    request.headers_mut().insert(
        header::AUTHORIZATION,
        format!("Bearer {}", pin.server().token())
            .parse()
            .expect("token"),
    );
    let mut changes = pool.pause_changes();
    let answer = tokio::select! {
        biased;
        _ = changes.wait_for(|p| strict(p)) => return empty(StatusCode::SERVICE_UNAVAILABLE),
        answer = sender.send_request(request) => answer,
    };
    let stopped = Box::pin(async move {
        let _ = changes.wait_for(|p| strict(p)).await;
    });
    match answer {
        Ok(answer) => answer.map(|body| {
            Body::new(Stream {
                body,
                _abort: abort,
                _permit: permit,
                _pin: pin,
                stopped,
            })
        }),
        Err(_) => empty(StatusCode::BAD_GATEWAY),
    }
}

fn empty(status: StatusCode) -> Response<Body> {
    Response::builder()
        .status(status)
        .body(Body::empty())
        .expect("response")
}
struct Abort(tokio::task::AbortHandle);
impl Drop for Abort {
    fn drop(&mut self) {
        self.0.abort();
    }
}
struct Stream {
    body: Incoming,
    _abort: Abort,
    _permit: Option<OwnedSemaphorePermit>,
    _pin: Arc<ModelPin>,
    stopped: Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
}
impl HttpBody for Stream {
    type Data = Bytes;
    type Error = hyper::Error;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, Self::Error>>> {
        if self.stopped.as_mut().poll(cx).is_ready() {
            self._abort.0.abort();
            self._permit.take();
            return Poll::Ready(None);
        }
        Pin::new(&mut self.body).poll_frame(cx)
    }
}
