//! Remote control (`gathr::remote`): the endpoint that pairs this computer with the person's other ones and keeps in
//! touch with each, and Settings > Remote control's routes. The endpoint exists only while it is wanted: from the start
//! when a computer is paired, else from the first code asked for or pairing; it closes when the last computer is
//! removed and when the service stops. Every change to the list, or to whether one can be reached, is sent live as
//! `remote`.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

use axum::extract::{Extension, Path, State as Extract};
use axum::http::StatusCode;
use axum::routing::{delete, get, post};
use axum::{Json, Router};
use gathr::event::Event;
use gathr::ids::{now_us, trace_id, utc};
use gathr::remote::{self, Codes, Computer};
use gathr::store;
use iroh::endpoint::{Connection, IdleTimeout, QuicTransportConfig, presets};
use iroh::{Endpoint, EndpointAddr, EndpointId, SecretKey};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio::task::AbortHandle;

use crate::api::{State, Trace};
use crate::chats::Chats;
use crate::routes::{Answer, db, fail, known};
use crate::serve::Server;

/// Pairing: one stream, the caller's secret, name and system, and the answer's name and system.
const PAIR: &[u8] = b"gathr/pair/1";
/// A paired computer's connection, held while both run.
const REMOTE: &[u8] = b"gathr/remote/1";
/// How long pairing may take, either side.
const DIAL: Duration = Duration::from_secs(20);
/// The most read from a pairing stream.
const MOST_READ: usize = 4096;
/// Between tries to reach a paired computer: from the first, doubling up to the last.
const FIRST_RETRY: Duration = Duration::from_secs(5);
const LAST_RETRY: Duration = Duration::from_secs(60);
/// How long a stop waits for the endpoint to tell the other computers it closed.
const CLOSE_WAIT: Duration = Duration::from_secs(3);
/// A computer that sleeps or loses its network is seen as gone within 15 s, not iroh's 30 s or more.
const KEEP_ALIVE: Duration = Duration::from_secs(5);
const MOST_IDLE: Duration = Duration::from_secs(15);

const WRONG: &str = "That code didn't work.";
const UNREACHED: &str = "Couldn't reach the other computer.";

type Fallible<T> = Result<T, Box<dyn std::error::Error + Send + Sync>>;

pub fn routes() -> Router<Arc<State>> {
    Router::new()
        .route("/api/remote", get(list))
        .route("/api/remote/code", post(code))
        .route("/api/remote/pair", post(pair))
        .route("/api/remote/{id}", delete(remove))
        .route("/api/remote/shared", get(shared))
        .route("/api/chats/{chat}/remote", post(share))
        .merge(crate::remote_view::routes())
}

pub struct Remote {
    pub chats: Arc<Chats>,
    pub view: crate::remote_view::View,
    /// Serves a paired computer's streams with this service's own API: set at the start.
    server: OnceLock<Server>,
    name: String,
    endpoint: tokio::sync::Mutex<Option<Endpoint>>,
    shared: Mutex<Shared>,
}

#[derive(Default)]
struct Shared {
    codes: Codes,
    /// Each paired computer while the endpoint is open.
    peers: HashMap<EndpointId, Peer>,
}

#[derive(Default)]
struct Peer {
    keeping: Option<AbortHandle>,
    /// This computer's connection to it, while it can be reached.
    out: Option<Connection>,
    /// Its connections to this one.
    came: Vec<Connection>,
    /// Ends the wait before the next try: it came back, so this one dials now.
    back: Arc<Notify>,
}

impl Peer {
    fn close(self) {
        if let Some(keeping) = self.keeping {
            keeping.abort();
        }
        for conn in self.out.iter().chain(&self.came) {
            conn.close(0u32.into(), b"removed");
        }
    }
}

/// What each side of a pairing says: the caller adds the secret.
#[derive(Serialize, Deserialize)]
struct Hello {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    secret: Option<String>,
    name: String,
    system: String,
}

impl Remote {
    pub fn new(chats: Arc<Chats>, view: crate::remote_view::View) -> Arc<Remote> {
        Arc::new(Remote {
            chats,
            view,
            server: OnceLock::new(),
            name: remote::this_name(),
            endpoint: Default::default(),
            shared: Default::default(),
        })
    }

    /// At the service's start, with what serves its API: the endpoint, only when a computer is paired.
    pub fn start(self: &Arc<Self>, server: Server) {
        let _ = self.server.set(server);
        let me = self.clone();
        tokio::spawn(async move {
            if me.stored().await.is_ok_and(|c| !c.is_empty()) {
                let _ = me.endpoint().await;
            }
        });
    }

    /// At the service's stop.
    pub async fn stop(&self) {
        let peers: Vec<Peer> = self.lock().peers.drain().map(|(_, p)| p).collect();
        peers.into_iter().for_each(Peer::close);
        if let Some(ep) = self.endpoint.lock().await.take() {
            let _ = tokio::time::timeout(CLOSE_WAIT, ep.close()).await;
        }
    }

    fn lock(&self) -> MutexGuard<'_, Shared> {
        self.shared.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn changed(&self) {
        self.chats.publish(json!({ "type": "remote" }));
    }

    async fn stored(&self) -> Result<Vec<Computer>, String> {
        match self.chats.writer.call(|c| remote::list(c)).await {
            Some(Ok(list)) => Ok(list),
            Some(Err(e)) => Err(e.to_string()),
            None => Err("the database didn't answer".into()),
        }
    }

    /// The endpoint, bound now if it isn't yet: then it takes connections, and keeps in touch with each paired
    /// computer. A failure is recorded, and the service goes on without it.
    async fn endpoint(self: &Arc<Self>) -> Result<Endpoint, String> {
        let mut held = self.endpoint.lock().await;
        if let Some(ep) = held.as_ref() {
            return Ok(ep.clone());
        }
        let bound = async {
            let ep = Endpoint::builder(presets::N0)
                .secret_key(self.key()?)
                .alpns(vec![PAIR.to_vec(), REMOTE.to_vec()])
                .transport_config(
                    QuicTransportConfig::builder()
                        .keep_alive_interval(KEEP_ALIVE)
                        .max_idle_timeout(Some(IdleTimeout::try_from(MOST_IDLE)?))
                        .build(),
                )
                .bind()
                .await?;
            Fallible::Ok(ep)
        };
        let ep = match bound.await {
            Ok(ep) => ep,
            Err(e) => {
                let why = format!("Remote control didn't start: {e}");
                let event = Event::point("gathr.remote.bind")
                    .trace(&trace_id())
                    .error("iroh")
                    .attr("why", why.clone());
                self.chats.writer.record(event);
                return Err(why);
            }
        };
        tokio::spawn(self.clone().accept(ep.clone()));
        for c in self.stored().await.unwrap_or_default() {
            if let Ok(id) = c.id.parse() {
                self.keep(&ep, id);
            }
        }
        *held = Some(ep.clone());
        Ok(ep)
    }

    /// This computer's key, made the first time: its endpoint id stays the same across restarts and updates.
    fn key(&self) -> std::io::Result<SecretKey> {
        let path = self.chats.data.path().join("remote.key");
        match std::fs::read(&path) {
            Ok(bytes) => <[u8; 32]>::try_from(bytes.as_slice())
                .map(|b| SecretKey::from_bytes(&b))
                .map_err(|_| std::io::Error::other("remote.key isn't a key")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let key = SecretKey::generate();
                gathr::platform::write_private(&path, &key.to_bytes())?;
                Ok(key)
            }
            Err(e) => Err(e),
        }
    }

    async fn accept(self: Arc<Self>, ep: Endpoint) {
        while let Some(incoming) = ep.accept().await {
            let (me, ep) = (self.clone(), ep.clone());
            tokio::spawn(async move {
                if let Ok(conn) = incoming.await {
                    me.came(&ep, conn).await;
                }
            });
        }
    }

    /// A paired computer's connection is held; a pairing is taken only while a code is live; anything else is closed.
    async fn came(self: &Arc<Self>, ep: &Endpoint, conn: Connection) {
        if conn.alpn() == REMOTE {
            let mut shared = self.lock();
            match shared.peers.get_mut(&conn.remote_id()) {
                Some(peer) => {
                    // One permit at most: a dial for each connection that comes, never a loop.
                    if peer.out.is_none() {
                        peer.back.notify_one();
                    }
                    peer.came.retain(|c| c.close_reason().is_none());
                    peer.came.push(conn.clone());
                    if let Some(server) = self.server.get() {
                        tokio::spawn(served(server.paired(conn.remote_id().to_string()), conn));
                    }
                }
                None => conn.close(1u32.into(), b"not paired"),
            }
            return;
        }
        if conn.alpn() != PAIR || !self.lock().codes.live(now_us()) {
            return conn.close(1u32.into(), b"no code");
        }
        let _ = tokio::time::timeout(DIAL, self.paired_by(ep, &conn)).await;
        conn.close(0u32.into(), b"done");
    }

    async fn paired_by(self: &Arc<Self>, ep: &Endpoint, conn: &Connection) -> Fallible<()> {
        let (mut send, mut recv) = conn.accept_bi().await?;
        let said: Hello = serde_json::from_slice(&recv.read_to_end(MOST_READ).await?)?;
        let secret = said.secret.as_deref().unwrap_or_default();
        if !self.lock().codes.take(secret, now_us()) {
            return Err("the code was refused".into());
        }
        let id = conn.remote_id();
        self.add(ep, id, &said).await?;
        let me = Hello {
            secret: None,
            name: self.name.clone(),
            system: remote::SYSTEM.into(),
        };
        send.write_all(format!("{}\n", serde_json::to_string(&me)?).as_bytes())
            .await?;
        send.finish()?;
        // The caller closes once it has read the answer.
        conn.closed().await;
        Ok(())
    }

    /// Keeps a computer that paired, and keeps in touch with it.
    async fn add(self: &Arc<Self>, ep: &Endpoint, id: EndpointId, said: &Hello) -> Fallible<Value> {
        let computer = Computer {
            id: id.to_string(),
            name: remote::named(&said.name),
            system: remote::named(&said.system),
        };
        let shown = json!({ "id": computer.id, "name": computer.name, "system": computer.system });
        match self
            .chats
            .writer
            .call(move |c| remote::add(c, &computer, now_us()))
            .await
        {
            Some(Ok(())) => {}
            Some(Err(e)) => return Err(e.into()),
            None => return Err("the database didn't answer".into()),
        }
        self.keep(ep, id);
        // Closes Add a computer on this one, whichever side the code was pasted on.
        self.chats
            .publish(json!({ "type": "remote", "paired": shown["id"] }));
        Ok(shown)
    }

    /// One connection to a paired computer, made again whenever it ends.
    fn keep(self: &Arc<Self>, ep: &Endpoint, id: EndpointId) {
        let mut shared = self.lock();
        let peer = shared.peers.entry(id).or_default();
        if peer.keeping.is_none() {
            let touch = self.clone().touch(ep.clone(), id, peer.back.clone());
            let door = crate::remote_view::door(self.clone(), id);
            let touch = tokio::spawn(async move { tokio::join!(touch, door) });
            peer.keeping = Some(touch.abort_handle());
        }
    }

    async fn touch(self: Arc<Self>, ep: Endpoint, id: EndpointId, back: Arc<Notify>) {
        let mut wait = FIRST_RETRY;
        loop {
            if let Ok(conn) = ep.connect(EndpointAddr::new(id), REMOTE).await {
                let began = Instant::now();
                self.reached(id, Some(conn.clone()));
                crate::remote_view::ask(&self, id, &conn).await;
                self.reached(id, None);
                // One closed at once, as a computer that no longer has this one paired does, waits longer each time.
                if began.elapsed() > LAST_RETRY {
                    wait = FIRST_RETRY;
                }
            }
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = back.notified() => {}
            }
            wait = (wait * 2).min(LAST_RETRY);
        }
    }

    /// The connection to a paired computer, while it can be reached.
    pub fn out(&self, id: &EndpointId) -> Option<Connection> {
        self.lock().peers.get(id)?.out.clone()
    }

    fn reached(&self, id: EndpointId, out: Option<Connection>) {
        if let Some(peer) = self.lock().peers.get_mut(&id) {
            peer.out = out;
        }
        self.changed();
    }

    /// Pairs with the computer whose code was pasted here: it is kept on both.
    async fn pair(self: &Arc<Self>, code: &str) -> Result<Value, (StatusCode, String)> {
        let refused = |why: &str| (StatusCode::CONFLICT, why.to_string());
        let (id, secret) = remote::parse(code).ok_or_else(|| refused(WRONG))?;
        let id: EndpointId = id.parse().map_err(|_| refused(WRONG))?;
        let ep = self
            .endpoint()
            .await
            .map_err(|why| (StatusCode::INTERNAL_SERVER_ERROR, why))?;
        if id == ep.id() {
            return Err(refused("That's this computer's code."));
        }
        let me = Hello {
            secret: Some(secret),
            name: self.name.clone(),
            system: remote::SYSTEM.into(),
        };
        let unreached = (StatusCode::BAD_GATEWAY, UNREACHED.to_string());
        let dialled = tokio::time::timeout(DIAL, ep.connect(EndpointAddr::new(id), PAIR)).await;
        let conn = dialled
            .ok()
            .and_then(Result::ok)
            .ok_or_else(|| unreached.clone())?;
        let asked = async {
            let (mut send, mut recv) = conn.open_bi().await?;
            send.write_all(format!("{}\n", serde_json::to_string(&me)?).as_bytes())
                .await?;
            send.finish()?;
            Fallible::Ok(serde_json::from_slice::<Hello>(
                &recv.read_to_end(MOST_READ).await?,
            )?)
        };
        let answer = tokio::time::timeout(DIAL, asked).await;
        conn.close(0u32.into(), b"paired");
        let other = match answer {
            Ok(Ok(other)) => other,
            Ok(Err(_)) => return Err(refused(WRONG)),
            Err(_) => return Err(unreached),
        };
        self.add(&ep, id, &other)
            .await
            .map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))
    }

    /// Forgets a paired computer and closes its connections both ways; with none left, the endpoint closes.
    async fn remove(&self, id: String) -> Result<(), gathr::Error> {
        let gone = id.clone();
        match self
            .chats
            .writer
            .call(move |c| remote::remove(c, &gone))
            .await
        {
            Some(result) => result?,
            None => return Err(gathr::Error::Other("the database didn't answer".into())),
        }
        let peer = id
            .parse::<EndpointId>()
            .ok()
            .and_then(|id| self.lock().peers.remove(&id));
        if let Some(peer) = peer {
            peer.close();
        }
        if self.stored().await.is_ok_and(|c| c.is_empty()) {
            self.lock().codes.cancel();
            self.stop().await;
        }
        self.changed();
        Ok(())
    }
}

/// Each stream a paired computer opens is one HTTP connection to this service's own API, until the connection closes:
/// as a stop or a removal closes it, or the computer goes.
async fn served(server: Server, conn: Connection) {
    while let Ok((send, recv)) = conn.accept_bi().await {
        server.connection(tokio::io::join(recv, send));
    }
}

/// Turns a chat's switch on or off: `{"on": true}`. Sent live as `chat_remote`.
async fn share(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Path(chat): Path<String>,
    Json(body): Json<Share>,
) -> Answer {
    known(&s, &t, &chat).await?;
    let (id, on) = (chat.clone(), body.on);
    let answer = db(&s, &t, "Remote control failed", move |c| {
        remote::share(c, &id, on).map(|()| json!({ "remote": on }))
    })
    .await?;
    s.chats
        .publish(json!({ "type": "chat_remote", "chat": chat, "remote": on }));
    Ok(answer)
}

#[derive(Deserialize)]
struct Share {
    on: bool,
}

/// What a paired computer lists: each chat with its switch on (`gathr::remote::shared`).
async fn shared(Extract(s): Extract<Arc<State>>, Extension(t): Extension<Trace>) -> Answer {
    let Json(mut listed) = db(&s, &t, "Chats failed", |c| store::chats(c, false)).await?;
    s.chats.states.on_list(&mut listed);
    db(&s, &t, "Chats failed", move |c| remote::shared(c, &listed)).await
}

/// This computer, and each paired one with whether it can be reached. It never starts the endpoint.
async fn list(Extract(s): Extract<Arc<State>>, Extension(t): Extension<Trace>) -> Answer {
    let stored = s.remote.stored().await;
    let stored = stored.map_err(|why| {
        fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Remote control failed",
            &why,
            &t.0,
        )
    })?;
    let shared = s.remote.lock();
    let computers: Vec<Value> = stored
        .iter()
        .map(|c| {
            let peer =
                c.id.parse::<EndpointId>()
                    .ok()
                    .and_then(|id| shared.peers.get(&id));
            let reachable = peer.is_some_and(|p| p.out.is_some());
            json!({ "id": c.id, "name": c.name, "system": c.system, "reachable": reachable })
        })
        .collect();
    Ok(Json(
        json!({ "name": s.remote.name, "system": remote::SYSTEM, "computers": computers }),
    ))
}

async fn code(Extract(s): Extract<Arc<State>>, Extension(t): Extension<Trace>) -> Answer {
    let ep = s.remote.endpoint().await;
    let ep =
        ep.map_err(|why| fail(StatusCode::INTERNAL_SERVER_ERROR, "Code failed", &why, &t.0))?;
    let (code, until) = s.remote.lock().codes.make(&ep.id().to_string(), now_us());
    Ok(Json(json!({ "code": code, "until": utc(until) })))
}

#[derive(Deserialize)]
struct Pair {
    code: String,
}

async fn pair(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Json(body): Json<Pair>,
) -> Answer {
    match s.remote.pair(&body.code).await {
        Ok(computer) => Ok(Json(computer)),
        Err((status, why)) => Err(fail(status, "Add failed", &why, &t.0)),
    }
}

async fn remove(
    Extract(s): Extract<Arc<State>>,
    Extension(t): Extension<Trace>,
    Path(id): Path<String>,
) -> Answer {
    match s.remote.remove(id).await {
        Ok(()) => Ok(Json(json!({ "removed": true }))),
        Err(gathr::Error::Refused(why)) => {
            Err(fail(StatusCode::NOT_FOUND, "Remove failed", &why, &t.0))
        }
        Err(e) => Err(fail(
            StatusCode::INTERNAL_SERVER_ERROR,
            "Remove failed",
            &e.to_string(),
            &t.0,
        )),
    }
}
