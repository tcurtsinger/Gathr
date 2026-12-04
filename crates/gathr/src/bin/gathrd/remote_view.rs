//! Remote control, the viewing side: the chats each paired computer shares, asked for over its kept connection, and a
//! door to each one's API on this computer. A door is a listener on 127.0.0.1 that takes this service's own cookie or
//! token, as the main port does, and passes each request on over a new stream, where the other computer serves it.

use std::collections::HashMap;
use std::convert::Infallible;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use axum::body::Body;
use axum::extract::{Extension, State as Extract};
use axum::http::{HeaderMap, Request, Response, StatusCode, Uri, header};
use axum::routing::get;
use axum::{Json, Router};
use gathr::ids;
use gathr::remote::{self, Listed};
use hyper::body::Incoming;
use hyper::client::conn::http1::handshake;
use hyper_util::rt::TokioIo;
use iroh::EndpointId;
use iroh::endpoint::Connection;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::task::JoinSet;

use crate::api::{State, Trace, failure, refusal, signed_in};
use crate::remote::Remote;
use crate::routes::{Answer, fail};

/// Between asks for a computer's shared chats, and how long one may take.
const EVERY: Duration = Duration::from_secs(3);
const ASK_WAIT: Duration = Duration::from_secs(10);
/// The most read of an answer to an ask.
const MOST_READ: usize = 1 << 20;

type Fallible<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub fn routes() -> Router<Arc<State>> {
    Router::new().route("/api/remote/chats", get(chats))
}

/// This service's token and cookie, a door's permission, and what is known of each paired computer.
pub struct View {
    key: (String, String),
    seen: Mutex<HashMap<EndpointId, Seen>>,
}

#[derive(Default)]
struct Seen {
    door: Option<u16>,
    /// Its shared chats as last asked since this service started.
    chats: Option<Vec<Shared>>,
}

/// A chat the other computer shares, as its `/api/remote/shared` gives it.
#[derive(Deserialize, Clone, PartialEq)]
struct Shared {
    id: String,
    title: String,
    project: Option<String>,
    #[serde(default)]
    working: bool,
    #[serde(default)]
    needs: bool,
    #[serde(default)]
    mark: Value,
}

#[derive(Deserialize)]
struct List {
    chats: Vec<Shared>,
}

impl View {
    pub fn new(token: &str, session: &str) -> View {
        View {
            key: (token.into(), session.into()),
            seen: Default::default(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, HashMap<EndpointId, Seen>> {
        self.seen.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The main port's rules, but for the door's own Host and Origin: under `/api/`, the main port's cookie or the
    /// token. The page's files hold nothing secret, and a sealed page under `/view/` has its key and sends no cookie.
    fn admitted(
        &self,
        door: u16,
        main: u16,
        headers: &HeaderMap,
        uri: &Uri,
    ) -> Result<(), (StatusCode, &'static str)> {
        if let Some(refused) = refusal(door, headers, uri.path()) {
            return Err(refused);
        }
        if !uri.path().starts_with("/api/") {
            return Ok(());
        }
        signed_in(main, (&self.key.0, &self.key.1), headers, uri)
    }
}

/// Asks a reachable computer for its shared chats at once and every 3 s, until its connection closes. A failed ask
/// keeps what was known.
pub async fn ask(me: &Remote, id: EndpointId, conn: &Connection) {
    let asking = async {
        loop {
            if let Ok(Ok(list)) = tokio::time::timeout(ASK_WAIT, shared(conn)).await {
                seen(me, id, list.chats).await;
            }
            tokio::time::sleep(EVERY).await;
        }
    };
    tokio::select! {
        _ = conn.closed() => {}
        _ = asking => {}
    }
}

async fn shared(conn: &Connection) -> Fallible<List> {
    let (send, recv) = conn.open_bi().await?;
    let (mut sender, link) = handshake(TokioIo::new(tokio::io::join(recv, send))).await?;
    let asked = Request::get("/api/remote/shared")
        .header(header::HOST, "gathr")
        .body(Body::empty())?;
    // The sender goes with the answer, so the link then ends.
    let answer = async move {
        let answer = sender.send_request(asked).await?;
        if !answer.status().is_success() {
            return Err(format!("answered {}", answer.status()).into());
        }
        let bytes = axum::body::to_bytes(Body::new(answer.into_body()), MOST_READ).await?;
        Fallible::Ok(serde_json::from_slice::<List>(&bytes)?)
    };
    tokio::join!(answer, link).0
}

/// Keeps a computer's shared chats when they changed: what is listed in the database too, and says so live.
async fn seen(me: &Remote, id: EndpointId, chats: Vec<Shared>) {
    let listed = |chats: &[Shared]| -> Vec<Listed> {
        let listed = chats.iter().map(|c| Listed {
            id: c.id.clone(),
            title: c.title.clone(),
            project: c.project.clone(),
        });
        listed.collect()
    };
    let now = listed(&chats);
    let before = me
        .view
        .lock()
        .entry(id)
        .or_default()
        .chats
        .replace(chats.clone());
    if before.as_ref() == Some(&chats) {
        return;
    }
    if before.map(|b| listed(&b)) != Some(now.clone()) {
        let computer = id.to_string();
        let _ = me
            .chats
            .writer
            .call(move |c| remote::keep_listed(c, &computer, &now))
            .await;
    }
    me.chats.publish(json!({ "type": "remote" }));
}

/// Forgets what is known of a computer when its door closes: it was removed, or the endpoint closed.
struct Gone<'a>(&'a Remote, EndpointId);

impl Drop for Gone<'_> {
    fn drop(&mut self) {
        self.0.view.lock().remove(&self.1);
    }
}

/// A paired computer's door, for as long as this task runs: it is aborted with the connection's.
pub async fn door(me: Arc<Remote>, id: EndpointId) {
    let Ok(listener) = TcpListener::bind("127.0.0.1:0").await else {
        return;
    };
    let Ok(port) = listener.local_addr().map(|a| a.port()) else {
        return;
    };
    me.view.lock().entry(id).or_default().door = Some(port);
    let _gone = Gone(&me, id);
    // Each connection's task ends with the door. An upgrade's pipe and a request's link to the other computer run on
    // their own, but each ends with its stream, which ends when the connection closes.
    let mut open = JoinSet::new();
    loop {
        let Ok((tcp, _)) = listener.accept().await else {
            tokio::time::sleep(Duration::from_secs(1)).await;
            continue;
        };
        while open.try_join_next().is_some() {}
        let me = me.clone();
        let service = hyper::service::service_fn(move |req| {
            let me = me.clone();
            async move { Ok::<_, Infallible>(pass(&me, id, port, req).await) }
        });
        open.spawn(async move {
            let served = hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(tcp), service)
                .with_upgrades();
            let _ = served.await;
        });
    }
}

/// One request through the door: guarded, then sent on without this computer's cookie or token, its answer streamed
/// back; an upgrade is piped both ways until either side ends it.
async fn pass(
    me: &Remote,
    id: EndpointId,
    port: u16,
    mut req: Request<Incoming>,
) -> Response<Body> {
    let trace = ids::trace_id();
    if let Err((status, why)) = me
        .view
        .admitted(port, me.chats.port, req.headers(), req.uri())
    {
        return failure(status, "Request failed", Some(why), &trace);
    }
    let headers = req.headers_mut();
    headers.remove(header::COOKIE);
    headers.remove(header::AUTHORIZATION);
    if let Some(query) = req.uri().query() {
        let kept: Vec<&str> = query
            .split('&')
            .filter(|p| !p.starts_with("token="))
            .collect();
        let path = req.uri().path();
        let uri = match kept.is_empty() {
            true => path.parse(),
            false => format!("{path}?{}", kept.join("&")).parse(),
        };
        if let Ok(uri) = uri {
            *req.uri_mut() = uri;
        }
    }
    let down = hyper::upgrade::on(&mut req);
    let mut answer = match forward(me.out(&id), req).await {
        Ok(answer) => answer,
        Err(_) => {
            let why = Some("couldn't reach the other computer");
            return failure(StatusCode::BAD_GATEWAY, "Request failed", why, &trace);
        }
    };
    if answer.status() == StatusCode::SWITCHING_PROTOCOLS {
        let up = hyper::upgrade::on(&mut answer);
        tokio::spawn(async move {
            if let (Ok(down), Ok(up)) = tokio::join!(down, up) {
                let (mut down, mut up) = (TokioIo::new(down), TokioIo::new(up));
                let _ = tokio::io::copy_bidirectional(&mut down, &mut up).await;
            }
        });
    }
    answer.map(Body::new)
}

async fn forward(conn: Option<Connection>, req: Request<Incoming>) -> Fallible<Response<Incoming>> {
    let (send, recv) = conn.ok_or("not reachable")?.open_bi().await?;
    let (mut sender, link) = handshake(TokioIo::new(tokio::io::join(recv, send))).await?;
    // Runs until the answer is read, or its upgrade is handed over.
    tokio::spawn(link.with_upgrades());
    Ok(sender.send_request(req).await?)
}

/// Every paired computer's shared chats, live while it can be reached, else as last listed. It never starts the
/// endpoint.
async fn chats(Extract(s): Extract<Arc<State>>, Extension(t): Extension<Trace>) -> Answer {
    let stored = s
        .chats
        .writer
        .call(|c| Ok::<_, gathr::Error>((remote::list(c)?, remote::listed(c)?)))
        .await;
    let failed = |why: &str| {
        fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Remote control failed",
            why,
            &t.0,
        )
    };
    let (computers, kept) = match stored {
        Some(Ok(stored)) => stored,
        Some(Err(e)) => return Err(failed(&e.to_string())),
        None => return Err(failed("the database didn't answer")),
    };
    let seen = s.remote.view.lock();
    let mut rows = Vec::new();
    for c in &computers {
        let id = c.id.parse::<EndpointId>().ok();
        let reachable = id.is_some_and(|id| s.remote.out(&id).is_some());
        let seen = id.and_then(|id| seen.get(&id));
        let computer = json!({ "id": c.id, "name": c.name, "system": c.system, "port": seen.and_then(|s| s.door) });
        let row = |id: &str, title: &str, project: &Option<String>, live: Option<&Shared>| {
            json!({
                "id": id,
                "title": title,
                "project_name": project,
                "working": live.is_some_and(|l| l.working),
                "needs": live.is_some_and(|l| l.needs),
                "mark": live.map_or(Value::Null, |l| l.mark.clone()),
                "reachable": reachable,
                "computer": computer,
            })
        };
        match seen.and_then(|s| s.chats.as_ref()).filter(|_| reachable) {
            Some(live) => rows.extend(
                live.iter()
                    .map(|l| row(&l.id, &l.title, &l.project, Some(l))),
            ),
            None => rows.extend(
                kept.iter()
                    .filter(|(computer, _)| *computer == c.id)
                    .map(|(_, l)| row(&l.id, &l.title, &l.project, None)),
            ),
        }
    }
    Ok(Json(json!({ "chats": rows })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asked(
        view: &View,
        uri: &str,
        pairs: &[(&'static str, &str)],
    ) -> Result<(), (StatusCode, &'static str)> {
        let mut headers = HeaderMap::new();
        for (name, value) in pairs {
            headers.append(*name, value.parse().unwrap());
        }
        view.admitted(47201, 47105, &headers, &uri.parse().unwrap())
    }

    #[test]
    fn a_door_takes_only_this_services_cookie_or_token_on_its_own_host() {
        let view = View::new("made-up-token", "made-up-session");
        let door = ("host", "127.0.0.1:47201");
        let cookie = ("cookie", "other=1; gathr-47105=made-up-session");
        let missing = Err((StatusCode::UNAUTHORIZED, "token missing"));
        assert_eq!(asked(&view, "/api/chats", &[door]), missing);
        assert_eq!(asked(&view, "/api/chats", &[door, cookie]), Ok(()));
        assert_eq!(asked(&view, "/", &[door]), Ok(()), "the page's files");
        assert_eq!(
            asked(&view, "/view/k/page.html", &[door, ("origin", "null")]),
            Ok(()),
            "a sealed page"
        );
        assert_eq!(
            asked(&view, "/", &[("host", "127.0.0.1:47105"), cookie]),
            Err((StatusCode::FORBIDDEN, "host not allowed"))
        );
        assert_eq!(
            asked(
                &view,
                "/api/chats",
                &[door, cookie, ("origin", "http://127.0.0.1:47105")]
            ),
            Err((StatusCode::FORBIDDEN, "origin not allowed"))
        );
        let wrong = ("cookie", "gathr-47105=other");
        assert_eq!(asked(&view, "/api/chats", &[door, wrong]), missing);
        assert_eq!(
            asked(
                &view,
                "/api/chats",
                &[door, ("authorization", "Bearer made-up-token")]
            ),
            Ok(())
        );
        assert_eq!(
            asked(&view, "/api/chats?token=made-up-token", &[door]),
            missing
        );
        assert_eq!(
            asked(&view, "/api/live?token=made-up-token", &[door]),
            Ok(())
        );
    }
}
