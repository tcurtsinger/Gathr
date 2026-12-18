//! Streaming transport for an authenticated agent's local provider.
use super::runtime_pool::{ModelPin, Pool, RequestSlot, strict};
use super::runtime_tools::Tools;
use axum::body::{Body, Bytes, HttpBody};
use axum::http::{Request, Response, StatusCode, header};
use hyper::body::{Frame, Incoming};
use hyper_util::rt::TokioIo;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::task::{Context, Poll};
use tokio::net::TcpStream;

/// The route authenticates the engine token and matches its agent before calling this.
/// Only Responses and model discovery are reachable; discovery never loads weights.
pub async fn forward(
    pool: Arc<Pool>,
    pin: Arc<ModelPin>,
    path: &str,
    mut request: Request<Body>,
) -> Response<Body> {
    if !matches!(
        (request.method().as_str(), path),
        ("POST", "/responses") | ("GET", "/models")
    ) {
        return empty(StatusCode::NOT_FOUND);
    }
    let measured = pin.model_id().map(|id| {
        (
            pool.clone(),
            id.to_string(),
            super::runtime_metrics::RequestMetrics::default(),
        )
    });
    let revoked = pin.revocation();
    if revoked.load(Ordering::Acquire) {
        return empty(StatusCode::SERVICE_UNAVAILABLE);
    }
    let permit = if path == "/responses" {
        let slot = tokio::select! {
            biased;
            _ = cancelled(&pool, &revoked) => return empty(StatusCode::SERVICE_UNAVAILABLE),
            slot = pool.request_slot(&pin.agent) => slot,
        };
        match slot {
            Ok(permit) => Some(permit),
            Err(_) => return empty(StatusCode::SERVICE_UNAVAILABLE),
        }
    } else {
        None
    };
    let mut tools = Tools::default();
    if path == "/responses" {
        let (mut parts, body) = request.into_parts();
        let bytes = tokio::select! {
            biased;
            _ = cancelled(&pool, &revoked) => return empty(StatusCode::SERVICE_UNAVAILABLE),
            bytes = axum::body::to_bytes(body, usize::MAX) => bytes,
        };
        let Ok(bytes) = bytes else {
            return empty(StatusCode::BAD_REQUEST);
        };
        let Ok(mut json) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
            return empty(StatusCode::BAD_REQUEST);
        };
        if tools.flatten(&mut json).is_err() {
            return empty(StatusCode::BAD_REQUEST);
        }
        parts.headers.remove(header::CONTENT_LENGTH);
        parts.headers.remove(header::TRANSFER_ENCODING);
        request = Request::from_parts(
            parts,
            Body::from(serde_json::to_vec(&json).expect("request JSON")),
        );
    }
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
    let answer = tokio::select! {
        biased;
        _ = cancelled(&pool, &revoked) => return empty(StatusCode::SERVICE_UNAVAILABLE),
        answer = sender.send_request(request) => answer,
    };
    let stop_pool = pool.clone();
    let stop_token = revoked.clone();
    let stopped = Box::pin(async move {
        cancelled(&stop_pool, &stop_token).await;
    });
    match answer {
        Ok(mut answer) => {
            let held = Arc::new(Mutex::new(Some(RequestHold {
                _pin: pin,
                _permit: permit,
            })));
            let release = held.clone();
            let upstream = abort.0.clone();
            let stop_pool = pool.clone();
            let watcher = tokio::spawn(async move {
                cancelled(&stop_pool, &revoked).await;
                upstream.abort();
                release.lock().expect("request hold").take();
            });
            let sse = answer
                .headers()
                .get(header::CONTENT_TYPE)
                .is_some_and(|v| v.as_bytes().starts_with(b"text/event-stream"));
            answer.headers_mut().remove(header::CONTENT_LENGTH);
            answer.map(|body| {
                Body::new(Stream {
                    body,
                    _abort: abort,
                    held,
                    _watcher: Abort(watcher.abort_handle()),
                    stopped,
                    tools,
                    measured,
                    buffer: Vec::new(),
                    sse,
                    ended: false,
                })
            })
        }
        Err(_) => empty(StatusCode::BAD_GATEWAY),
    }
}

async fn cancelled(pool: &Pool, revoked: &AtomicBool) {
    let mut changes = pool.changes();
    loop {
        changes.borrow_and_update();
        if revoked.load(Ordering::Acquire) || strict(&pool.pause_changes().borrow()) {
            return;
        }
        if changes.changed().await.is_err() {
            return;
        }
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
    held: Arc<Mutex<Option<RequestHold>>>,
    _watcher: Abort,
    stopped: Pin<Box<dyn std::future::Future<Output = ()> + Send>>,
    tools: Tools,
    measured: Option<(Arc<Pool>, String, super::runtime_metrics::RequestMetrics)>,
    buffer: Vec<u8>,
    sse: bool,
    ended: bool,
}
struct RequestHold {
    _pin: Arc<ModelPin>,
    _permit: Option<RequestSlot>,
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
            self.held.lock().expect("request hold").take();
            return Poll::Ready(None);
        }
        if self.ended {
            return Poll::Ready(None);
        }
        loop {
            match Pin::new(&mut self.body).poll_frame(cx) {
                Poll::Pending => return Poll::Pending,
                Poll::Ready(Some(Err(error))) => return Poll::Ready(Some(Err(error))),
                Poll::Ready(Some(Ok(frame))) => {
                    match frame.into_data() {
                        Ok(bytes) => self.buffer.extend_from_slice(&bytes),
                        Err(trailers) => return Poll::Ready(Some(Ok(trailers))),
                    }
                    if self.sse
                        && let Some(last) = self.buffer.iter().rposition(|b| *b == b'\n')
                    {
                        let rest = self.buffer.split_off(last + 1);
                        let lines = std::mem::replace(&mut self.buffer, rest);
                        let mut output = Vec::new();
                        for line in lines.split_inclusive(|b| *b == b'\n') {
                            if let Some((pool, model, metrics)) = &mut self.measured
                                && let Some(value) = metrics.observe(line)
                            {
                                pool.record_detail(model, "speed", value);
                            }
                            output.extend(self.tools.line(line));
                        }
                        return Poll::Ready(Some(Ok(Frame::data(Bytes::from(output)))));
                    }
                }
                Poll::Ready(None) => {
                    self.ended = true;
                    self.held.lock().expect("request hold").take();
                    if self.buffer.is_empty() {
                        return Poll::Ready(None);
                    }
                    let mut bytes = std::mem::take(&mut self.buffer);
                    if self.sse {
                        bytes = self.tools.line(&bytes);
                    } else if let Ok(mut json) = serde_json::from_slice::<serde_json::Value>(&bytes)
                    {
                        self.tools.restore(&mut json);
                        bytes = serde_json::to_vec(&json).expect("response JSON");
                    }
                    return Poll::Ready(Some(Ok(Frame::data(Bytes::from(bytes)))));
                }
            }
        }
    }
}
