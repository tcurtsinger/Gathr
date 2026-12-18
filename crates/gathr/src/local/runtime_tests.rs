use super::{
    runtime_pool::{Launch, Pool},
    runtime_relay,
};
use crate::pauses::Pause;
use axum::{
    body::{Body, HttpBody},
    http::{Request, StatusCode},
};
use std::{path::PathBuf, pin::Pin, time::Duration};

fn pause(stopped: bool) -> Vec<Pause> {
    vec![Pause {
        scope: "local".into(),
        target: "manual".into(),
        since_us: 1,
        quiet_us: None,
        stopped,
    }]
}

#[tokio::test]
async fn draining_keeps_slots_available_and_strict_pause_blocks_them() {
    let pool = Pool::new(Vec::new(), None);
    pool.set_pauses(pause(false));
    drop(pool.request_slot("agent").await.unwrap());
    pool.set_pauses(pause(true));
    assert!(pool.request_slot("agent").await.is_err());
    pool.set_pauses(Vec::new());
    drop(pool.request_slot("agent").await.unwrap());
}

#[tokio::test]
async fn an_agents_second_turn_waits_outside_the_queue() {
    let pool = Pool::new(Vec::new(), None);
    let launch = Launch {
        executable: PathBuf::from("no-such-llama-server"),
        runtime_version: None,
        estimated_vram_bytes: None,
        model: PathBuf::from("no-such-model.gguf"),
        context: 4096,
        identity: Some("one".into()),
        memory: Default::default(),
        extra_args: Vec::new(),
        model_id: None,
    };
    let first = pool.try_pin("kit".into(), "first".into(), launch.clone());
    assert!(matches!(first, Ok(None)));
    // Waiting, never refused, and never in the queue behind its own turn.
    let second = pool.try_pin("kit".into(), "second".into(), launch.clone());
    assert!(matches!(second, Ok(None)));
    let queued: Vec<_> = pool.queued(false).into_iter().map(|(a, ..)| a).collect();
    assert_eq!(queued, ["kit"]);
    // Stopping the waiting turn leaves the first in its place.
    pool.cancel("kit", "second");
    assert_eq!(pool.queued(false).len(), 1);
    pool.cancel("kit", "first");
    assert!(pool.queued(false).is_empty());
    // Once the first is gone, the second takes its place.
    assert!(matches!(
        pool.try_pin("kit".into(), "second".into(), launch),
        Ok(None)
    ));
    assert_eq!(pool.queued(false).len(), 1);
}

#[tokio::test]
#[ignore = "needs an explicitly selected runtime and model; runs synthetic inference"]
async fn shared_pins_relay_and_pause() {
    let launch = Launch {
        runtime_version: None,
        estimated_vram_bytes: None,
        executable: PathBuf::from(std::env::var_os("GATHR_TEST_LOCAL_RUNTIME").expect("runtime")),
        model: PathBuf::from(std::env::var_os("GATHR_TEST_LOCAL_MODEL").expect("model")),
        context: 512,
        identity: None,
        extra_args: Vec::new(),
        model_id: None,
        memory: Default::default(),
    };
    let pool = Pool::new(Vec::new(), None);
    let first = pool
        .pin("one".into(), "turn-one".into(), launch.clone())
        .await
        .unwrap();
    let second = pool
        .pin("two".into(), "turn-two".into(), launch.clone())
        .await
        .unwrap();
    assert_eq!(first.server().pid(), second.server().pid());
    assert_eq!(pool.snapshot()["state"], "ready");
    let port = first
        .server()
        .base_url()
        .parse::<axum::http::Uri>()
        .unwrap()
        .port_u16()
        .unwrap();
    pool.set_pauses(pause(false));
    assert!(
        pool.pin("three".into(), "turn-three".into(), launch)
            .await
            .is_err()
    );
    let body = serde_json::json!({"model":"local", "input":"Count from one to twenty.", "max_output_tokens":64, "stream":true});
    let request = Request::builder()
        .method("POST")
        .header("content-type", "application/json")
        .body(Body::from(body.to_string()))
        .unwrap();
    let response = tokio::time::timeout(
        Duration::from_secs(90),
        runtime_relay::forward(pool.clone(), first.clone(), "/responses", request),
    )
    .await
    .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(pool.snapshot()["state"], "generating");
    let mut stream = response.into_body();
    let first_frame = tokio::time::timeout(
        Duration::from_secs(90),
        std::future::poll_fn(|cx| Pin::new(&mut stream).poll_frame(cx)),
    )
    .await
    .unwrap();
    assert!(first_frame.unwrap().is_ok());
    let mut probe = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
        .await
        .unwrap();
    pool.set_pauses(pause(true));
    // Keep the response alive without polling it: strict pause must independently release
    // its upstream connection and pin, allowing immediate unload after turns finish.
    drop(first);
    drop(second);
    // The server must close this socket without any explicit unload call.
    let mut end = Vec::new();
    let _closed = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::io::AsyncReadExt::read_to_end(&mut probe, &mut end),
    )
    .await
    .unwrap();
    assert!(std::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).is_err());
    let mut events = pool.events();
    tokio::time::timeout(
        Duration::from_secs(10),
        events.wait_for(|event| event["state"] == "stopped"),
    )
    .await
    .unwrap()
    .unwrap();
    let ended = std::future::poll_fn(|cx| Pin::new(&mut stream).poll_frame(cx)).await;
    assert!(ended.is_none());
    drop(stream);
    assert!(pool.request_slot("agent").await.is_err());
}

struct StalledUpload(Option<tokio::sync::oneshot::Sender<()>>);

#[tokio::test]
#[ignore = "needs explicitly selected CPU runtime and model"]
async fn replacement_reservation_survives_old_cleanup_and_last_cancel_stops_load() {
    use super::runtime_pool::ModelRequest;
    let request = ModelRequest {
        data: crate::data::DataDir::new(std::env::temp_dir().join("local-runtime-unused")),
        files: vec![PathBuf::from(
            std::env::var_os("GATHR_TEST_LOCAL_MODEL").expect("model"),
        )],
        bytes: 0,
        metadata: serde_json::Value::Null,
        profile: serde_json::json!({"context":512}),
        model_id: "fixture".into(),
    };
    let pool = Pool::new(Vec::new(), None);
    let mut events = pool.events();
    let mut changes = pool.changes();
    assert!(
        pool.try_pin_model("one".into(), "turn".into(), request.clone())
            .unwrap()
            .is_none()
    );
    tokio::time::timeout(
        Duration::from_secs(10),
        events.wait_for(|event| event["state"] == "loading"),
    )
    .await
    .unwrap()
    .unwrap();
    pool.set_pauses(pause(false));
    pool.set_pauses(Vec::new());
    assert!(
        pool.try_pin_model("one".into(), "turn".into(), request.clone())
            .unwrap()
            .is_none()
    );
    let pin = tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            changes.borrow_and_update();
            if let Some(pin) = pool
                .try_pin_model("one".into(), "turn".into(), request.clone())
                .unwrap()
            {
                break pin;
            }
            changes.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert_eq!(pool.snapshot()["model_id"], "fixture");
    drop(pin);
    pool.cancel("one", "turn");
    pool.unload().await.unwrap();

    assert!(
        pool.try_pin_model("two".into(), "two".into(), request.clone())
            .unwrap()
            .is_none()
    );
    assert!(
        pool.try_pin_model("three".into(), "three".into(), request)
            .unwrap()
            .is_none()
    );
    tokio::time::timeout(
        Duration::from_secs(10),
        events.wait_for(|event| event["state"] == "loading"),
    )
    .await
    .unwrap()
    .unwrap();
    pool.cancel("two", "two");
    pool.cancel("three", "three");
    tokio::time::timeout(
        Duration::from_secs(10),
        events.wait_for(|event| event["state"] == "stopped"),
    )
    .await
    .unwrap()
    .unwrap();
    tokio::time::timeout(Duration::from_secs(10), pool.unload())
        .await
        .unwrap()
        .unwrap();
    assert!(pool.active("two").is_none());
    assert!(pool.active("three").is_none());
}

#[tokio::test]
#[ignore = "needs an explicitly selected CPU runtime and model"]
async fn cancelling_head_reservation_wakes_a_compatible_waiter() {
    let launch = Launch {
        runtime_version: None,
        estimated_vram_bytes: None,
        executable: PathBuf::from(std::env::var_os("GATHR_TEST_LOCAL_RUNTIME").expect("runtime")),
        model: PathBuf::from(std::env::var_os("GATHR_TEST_LOCAL_MODEL").expect("model")),
        context: 512,
        identity: None,
        extra_args: Vec::new(),
        model_id: None,
        memory: Default::default(),
    };
    let pool = Pool::new(Vec::new(), None);
    let first = pool
        .pin("one".into(), "one".into(), launch.clone())
        .await
        .unwrap();
    let mut switch = launch.clone();
    switch.context = 1024;
    assert!(
        pool.try_pin("two".into(), "two".into(), switch)
            .unwrap()
            .is_none()
    );
    assert!(
        pool.try_pin("three".into(), "three".into(), launch.clone())
            .unwrap()
            .is_none()
    );
    let mut changes = pool.changes();
    pool.cancel("two", "two");
    let third = tokio::time::timeout(Duration::from_secs(10), async {
        loop {
            changes.borrow_and_update();
            if let Some(pin) = pool
                .try_pin("three".into(), "three".into(), launch.clone())
                .unwrap()
            {
                break pin;
            }
            changes.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert_eq!(first.server().pid(), third.server().pid());
    drop(first);
    drop(third);
    pool.cancel("three", "three");
    pool.unload().await.unwrap();
}
impl HttpBody for StalledUpload {
    type Data = axum::body::Bytes;
    type Error = std::convert::Infallible;
    fn poll_frame(
        mut self: Pin<&mut Self>,
        _: &mut std::task::Context<'_>,
    ) -> std::task::Poll<Option<Result<hyper::body::Frame<Self::Data>, Self::Error>>> {
        if let Some(started) = self.0.take() {
            let _ = started.send(());
        }
        std::task::Poll::Pending
    }
}

#[tokio::test]
#[ignore = "needs an explicitly selected runtime and model"]
async fn strict_pause_cancels_stalled_upload_and_both_pins() {
    let launch = Launch {
        runtime_version: None,
        estimated_vram_bytes: None,
        executable: PathBuf::from(std::env::var_os("GATHR_TEST_LOCAL_RUNTIME").expect("runtime")),
        model: PathBuf::from(std::env::var_os("GATHR_TEST_LOCAL_MODEL").expect("model")),
        context: 512,
        identity: None,
        extra_args: Vec::new(),
        model_id: None,
        memory: Default::default(),
    };
    let pool = Pool::new(Vec::new(), None);
    let pin = pool
        .pin("one".into(), "turn-one".into(), launch)
        .await
        .unwrap();
    let port = pin
        .server()
        .base_url()
        .parse::<axum::http::Uri>()
        .unwrap()
        .port_u16()
        .unwrap();
    let route_pin = pool.active("one").unwrap();
    let (started, reading) = tokio::sync::oneshot::channel();
    let request = Request::builder()
        .method("POST")
        .body(Body::new(StalledUpload(Some(started))))
        .unwrap();
    let local = pool.clone();
    let upload = tokio::spawn(async move {
        let result = runtime_relay::forward(local, route_pin.clone(), "/responses", request).await;
        drop(route_pin);
        result
    });
    tokio::time::timeout(Duration::from_secs(10), reading)
        .await
        .unwrap()
        .unwrap();
    let mut probe = tokio::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port))
        .await
        .unwrap();
    pool.set_pauses(pause(true));
    drop(pin);
    let response = tokio::time::timeout(Duration::from_secs(10), upload)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(response.status(), StatusCode::SERVICE_UNAVAILABLE);
    let mut end = Vec::new();
    let _closed = tokio::time::timeout(
        Duration::from_secs(10),
        tokio::io::AsyncReadExt::read_to_end(&mut probe, &mut end),
    )
    .await
    .unwrap();
    assert!(std::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, port)).is_err());
}
