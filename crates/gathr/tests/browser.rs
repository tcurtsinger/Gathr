//! The browser beside the chat (`gathr::browser`): the mistake to guard is losing the person's
//! sign-ins, so the browser must keep its profile under the data folder, come back when it dies, and
//! end with the service. It starts headless and private here (`GATHR_BROWSER_PRIVATE`), as on a PC
//! with an account no test browser may sign in.

mod common;

use std::io::{Read, Write};
use std::path::Path;
use std::process::Command;

use common::update::events;
use common::{TempDir, TestService, call_tool, held_recording, kill, sign_in_account, text, until};
use serde_json::json;

#[test]
fn the_browser_keeps_its_profile_comes_back_when_it_dies_and_ends_with_the_service() {
    if gathr::browser::find().is_none() {
        eprintln!("SKIPPED: no Edge or Chrome on this computer");
        return;
    }
    let dir = TempDir::new();
    let service = TestService::start_with(&dir.0, &[("GATHR_BROWSER_PRIVATE", Path::new("1"))]);
    let mut socket = browser_socket(&service);
    send(
        &mut socket,
        r#"{"type":"view","width":800,"height":600,"ratio":1,"visible":true}"#,
    );

    // Each start is waited for as the service saw it: a browser just started may still change its own process.
    let started = |n: usize| {
        until(60, "the browser to start", || {
            let starts = events(&dir.0, "gathr.browser.start");
            (starts.iter().filter(|e| e["status"] == "ok").count() >= n).then_some(())
        })
    };
    started(1);
    let first = until(20, "the browser's process", || main_browser(&dir.0));
    assert!(
        dir.0.join("browser").is_dir(),
        "the profile is a folder under the data folder"
    );

    kill(&first);
    let crashes = until(60, "the crash to be noted", || {
        Some(events(&dir.0, "gathr.browser.crash")).filter(|c| !c.is_empty())
    });
    assert_eq!(crashes.len(), 1, "{crashes:?}");
    assert_eq!(crashes[0]["error_type"], "exited", "{crashes:?}");
    started(2);
    let second = until(20, "the browser's new process", || {
        main_browser(&dir.0).filter(|pid| *pid != first)
    });

    drop(socket);
    assert!(service.stop().success());
    until(20, "every browser process to end with the service", || {
        running(&dir.0).is_empty().then_some(())
    });
    let stops = events(&dir.0, "gathr.browser.stop");
    assert_eq!(stops.len(), 1, "{stops:?} (second start: {second})");
}

/// A page's own alert waits for the person: shown in the page's state, and once answered over the socket
/// the page goes on. Never answered, the page would stay stopped for good.
#[test]
fn a_pages_alert_waits_for_the_persons_answer_and_then_the_page_goes_on() {
    if gathr::browser::find().is_none() {
        eprintln!("SKIPPED: no Edge or Chrome on this computer");
        return;
    }
    let address = serve(&[(
        "/",
        "<!doctype html><title>Before</title>\
         <script>alert('A made-up alert'); document.title = 'Went on';</script>",
    )]);
    let dir = TempDir::new();
    let service = TestService::start_with(&dir.0, &[("GATHR_BROWSER_PRIVATE", Path::new("1"))]);
    let mut socket = browser_socket(&service);
    send(
        &mut socket,
        r#"{"type":"view","width":800,"height":600,"ratio":1,"visible":true}"#,
    );
    send(
        &mut socket,
        &format!(r#"{{"type":"open","address":"{address}"}}"#),
    );

    let page = state_where(&mut socket, |page| !page["dialog"].is_null());
    assert_eq!(page["dialog"]["kind"], "alert", "{page}");
    assert_eq!(page["dialog"]["message"], "A made-up alert", "{page}");
    let id = page["id"].as_str().unwrap().to_string();
    send(
        &mut socket,
        &format!(r#"{{"type":"answer","page":"{id}","accept":true}}"#),
    );
    let page = state_where(&mut socket, |page| page["title"] == "Went on");
    assert!(page["dialog"].is_null(), "{page}");

    drop(socket);
    assert!(service.stop().success());
}

/// An agent's read gives each control a ref, in a same-origin frame and an open shadow root too: a control
/// left out is one the agent can never act on.
#[test]
fn an_agents_read_gives_each_control_a_ref_in_a_frame_and_a_shadow_root_too() {
    if gathr::browser::find().is_none() {
        eprintln!("SKIPPED: no Edge or Chrome on this computer");
        return;
    }
    let address = serve(&[
        (
            "/",
            "<!doctype html><title>Orders desk</title><h1>Orders desk</h1>\
             <label for=d>Short description</label><input id=d value='Export fails'>\
             <button>Save</button><iframe src='/frame'></iframe><div id=host></div>\
             <ul role=listbox aria-label=Colours><li role=option>Red</li></ul>\
             <ul role=tree><li role=treeitem>Fruit<ul role=group><li role=treeitem>Apple</li></ul></li></ul>\
             <script>document.getElementById('host').attachShadow({mode: 'open'})\
             .innerHTML = '<a href=\"#help\">Shadow link</a>';</script>",
        ),
        ("/frame", "<!doctype html><button>Frame button</button>"),
    ]);
    let dir = TempDir::new();
    let (service, token, go) = held_agent(&dir.0);

    let port = service.info.port;
    let opened = text(&call_tool(
        port,
        &token,
        "browser_open",
        json!({ "address": address }),
    ));
    assert!(opened.contains(": Orders desk"), "{opened}");
    let read = text(&call_tool(port, &token, "browser_read", json!({})));
    for control in [
        "textbox \"Short description\" = \"Export fails\" [e",
        "button \"Save\" [e",
        "button \"Frame button\" [e",
        "link \"Shadow link\" [e",
        "option \"Red\" [e",
        "treeitem \"Apple\" [e",
    ] {
        assert!(read.contains(control), "no {control} in:\n{read}");
    }
    std::fs::write(&go, "").unwrap();
    assert!(service.stop().success());
}

/// An agent's click by ref lands on its control, in a same-origin frame and an open shadow root too; a control
/// with something on top is not clicked and the agent is told; typing by ref replaces a field's words as the
/// person's typing would. Each mistake here acts on the wrong thing, or reports an act that didn't happen.
#[test]
fn an_agents_click_lands_on_its_control_or_says_what_covers_it_and_typing_replaces_a_field() {
    if gathr::browser::find().is_none() {
        eprintln!("SKIPPED: no Edge or Chrome on this computer");
        return;
    }
    let address = serve(&[
        (
            "/",
            "<!doctype html><title>Desk</title>\
             <script>var hits = {}, inputs = 0; function hit(n) { hits[n] = (hits[n] || 0) + 1; }</script>\
             <input id=d aria-label='Short description' value='Export fails' oninput='inputs++'>\
             <iframe src='/frame'></iframe><div id=host></div>\
             <button style='position:fixed;bottom:40px;left:20px' onclick=\"hit('under')\">Covered</button>\
             <div style='position:fixed;bottom:0;left:0;right:0;height:120px;z-index:1;background:#eee'>\
             Cookie notice</div>\
             <script>const root = document.getElementById('host').attachShadow({mode: 'open'});\
             root.innerHTML = '<a href=\"#help\">Shadow link</a>';\
             root.querySelector('a').addEventListener('click', () => hit('shadow'));</script>",
        ),
        (
            "/frame",
            "<!doctype html><button onclick=\"parent.hit('frame')\">Frame button</button>",
        ),
    ]);
    let dir = TempDir::new();
    let (service, token, go) = held_agent(&dir.0);
    let port = service.info.port;
    let call = |tool: &str, arguments| call_tool(port, &token, tool, arguments);

    call("browser_open", json!({ "address": address }));
    let read = text(&call("browser_read", json!({})));
    let ref_of = |control: &str| {
        let line = read.lines().find(|l| l.starts_with(control));
        let line = line.unwrap_or_else(|| panic!("no {control} in:\n{read}"));
        line.rsplit('[')
            .next()
            .unwrap()
            .trim_end_matches(']')
            .to_string()
    };
    for (control, said) in [
        (
            "button \"Frame button\"",
            "Clicked button \"Frame button\".",
        ),
        ("link \"Shadow link\"", "Clicked link \"Shadow link\"."),
    ] {
        let clicked = text(&call("browser_click", json!({ "ref": ref_of(control) })));
        assert!(clicked.starts_with(said), "{clicked}");
    }
    let covered = call(
        "browser_click",
        json!({ "ref": ref_of("button \"Covered\"") }),
    );
    assert_eq!(covered["isError"], true, "{covered}");
    assert!(
        text(&covered).contains("Covered by div \"Cookie notice\". Nothing was clicked."),
        "{covered}"
    );
    let field = ref_of("textbox \"Short description\"");
    let typed = text(&call(
        "browser_type",
        json!({ "ref": field, "text": "Export works" }),
    ));
    assert!(
        typed.starts_with("Typed in textbox \"Short description\"."),
        "{typed}"
    );

    let script =
        json!({ "script": "({ hits, value: document.getElementById('d').value, inputs })" });
    let seen = text(&call("browser_script", script));
    let seen: serde_json::Value = serde_json::from_str(seen.lines().nth(1).unwrap()).unwrap();
    let want = json!({ "hits": { "frame": 1, "shadow": 1 }, "value": "Export works", "inputs": 1 });
    assert_eq!(seen, want);
    std::fs::write(&go, "").unwrap();
    assert!(service.stop().success());
}

/// A frame from another site, which the browser runs on its own, is read and acted in as the page's own: its controls
/// in the read with refs, and typing and a click by ref land in it. Left out, a payment form or a sign-in box can't
/// be reached; placed wrong, the click lands on something else.
#[test]
fn an_agent_reads_and_acts_in_a_frame_from_another_site() {
    if gathr::browser::find().is_none() {
        eprintln!("SKIPPED: no Edge or Chrome on this computer");
        return;
    }
    // Two ports of one address are one site to the browser: the page is opened at localhost, its frame at 127.0.0.1.
    let address = serve(&[
        (
            "/",
            "<!doctype html><title>Desk</title><h1>Desk</h1><div style='height:150px'></div>\
             <script>const f = document.createElement('iframe');\
             f.src = 'http://127.0.0.1:' + location.port + '/frame'; document.body.append(f);</script>",
        ),
        (
            "/frame",
            "<!doctype html><p id=said>Nothing yet</p><input aria-label='Card name'>\
             <button onclick=\"said.textContent = 'Paid by ' + document.querySelector('input').value\">Pay</button>",
        ),
    ]);
    let address = address.replace("127.0.0.1", "localhost");
    let dir = TempDir::new();
    let (service, token, go) = held_agent(&dir.0);
    let port = service.info.port;
    let call = |tool: &str, arguments| text(&call_tool(port, &token, tool, arguments));

    call("browser_open", json!({ "address": address }));
    let read = until(20, "the frame's controls", || {
        let read = call("browser_read", json!({}));
        read.contains("button \"Pay\" [e").then_some(read)
    });
    let ref_of = |control: &str| {
        let line = read.lines().find(|l| l.starts_with(control));
        let line = line.unwrap_or_else(|| panic!("no {control} in:\n{read}"));
        line.rsplit('[')
            .next()
            .unwrap()
            .trim_end_matches(']')
            .to_string()
    };
    // The browser takes the mouse into such a frame only once the page has drawn it: a press within the page's first
    // frames after it loads, at this test's pace (an agent acts a turn after its read), goes to the frame's element in
    // the page.
    let drawn = "new Promise((done) => requestAnimationFrame(() => requestAnimationFrame(done)))";
    call("browser_script", json!({ "script": drawn }));
    let typed = call(
        "browser_type",
        json!({ "ref": ref_of("textbox \"Card name\""), "text": "Made-up Name" }),
    );
    assert!(
        typed.starts_with("Typed in textbox \"Card name\"."),
        "{typed}"
    );
    let clicked = call("browser_click", json!({ "ref": ref_of("button \"Pay\"") }));
    assert!(clicked.starts_with("Clicked button \"Pay\"."), "{clicked}");
    let read = call("browser_read", json!({ "find": "Paid" }));
    assert!(read.contains("Paid by Made-up Name"), "{read}");
    std::fs::write(&go, "").unwrap();
    assert!(service.stop().success());
}

/// An agent's picture is the page's view at one pixel a CSS pixel, whatever device scale the page is laid out at:
/// at another scale every click by a place read off it lands in the wrong spot. It comes after the page's line,
/// with no structured content, which would make Codex give the model that alone.
#[test]
fn an_agents_look_is_the_pages_view_at_one_pixel_a_css_pixel_after_its_line() {
    if gathr::browser::find().is_none() {
        eprintln!("SKIPPED: no Edge or Chrome on this computer");
        return;
    }
    // On the Mac CI runner the browser never answered a picture (2026-11-30, pull request 524; the read and
    // the click passed there). Whether a real Mac does is not known: not run there until it is.
    if cfg!(target_os = "macos") {
        eprintln!("SKIPPED: a picture was never answered on the Mac runner");
        return;
    }
    let address = serve(&[("/", "<!doctype html><title>Desk</title><h1>Desk</h1>")]);
    let dir = TempDir::new();
    let (service, token, go) = held_agent(&dir.0);
    let mut socket = browser_socket(&service);
    send(
        &mut socket,
        r#"{"type":"view","width":700,"height":500,"ratio":2,"visible":false}"#,
    );
    // The state on connecting, then the one after the size was taken: the page opens at that size.
    let mut states = 0;
    while states < 2 {
        let (text, payload) = receive(&mut socket);
        let state = text
            .then(|| serde_json::from_slice::<serde_json::Value>(&payload).ok())
            .flatten();
        states += usize::from(state.is_some_and(|s| s["type"] == "state"));
    }
    let port = service.info.port;
    call_tool(port, &token, "browser_open", json!({ "address": address }));

    let looked = call_tool(port, &token, "browser_look", json!({}));
    assert!(looked.get("structuredContent").is_none(), "{looked}");
    let content = looked["content"].as_array().unwrap();
    assert_eq!(content.len(), 2, "{looked}");
    let line = content[0]["text"].as_str().unwrap();
    assert!(
        line.starts_with("Page ") && line.ends_with(": Desk"),
        "{line}"
    );
    assert_eq!(content[1]["type"], "image");
    assert_eq!(content[1]["mimeType"], "image/png");
    let png = gathr::browser::decode(content[1]["data"].as_str().unwrap()).unwrap();
    assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
    let side = |at: usize| u32::from_be_bytes(png[at..at + 4].try_into().unwrap());
    assert_eq!((side(16), side(20)), (700, 500), "its width and height");
    drop(socket);
    std::fs::write(&go, "").unwrap();
    assert!(service.stop().success());
}

/// What a page an agent opened said and fetched is there by its kind and status, a response's body on ask; and
/// the cookie the site set and the `Authorization` its fetch sent are in no answer: handed to an agent, they are
/// the person's sign-in.
#[test]
fn an_agent_reads_a_pages_console_and_network_but_never_its_cookies_or_sign_in() {
    if gathr::browser::find().is_none() {
        eprintln!("SKIPPED: no Edge or Chrome on this computer");
        return;
    }
    let address = serve(&[
        (
            "/",
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nSet-Cookie: session=made-up-cookie-value; Path=/\r\n\r\n\
             <!doctype html><title>Debug desk</title><script>\
             console.log('A made-up line'); console.warn('A made-up warning'); console.error('A made-up error');\
             fetch('/data.json', { headers: { Authorization: 'Bearer made-up-sign-in-value' } })\
             .then((r) => r.text()).then(() => fetch('/missing.json'));\
             setTimeout(() => { throw new Error('A made-up throw'); });</script>",
        ),
        (
            "/data.json",
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n\r\n{\"orders\": 3}",
        ),
        (
            "/missing.json",
            "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\n\r\n{\"error\": \"none\"}",
        ),
    ]);
    let dir = TempDir::new();
    let (service, token, go) = held_agent(&dir.0);
    let port = service.info.port;
    let call = |tool: &str, arguments| text(&call_tool(port, &token, tool, arguments));
    let mut answers = vec![call("browser_open", json!({ "address": address }))];

    let console = until(30, "the page's console", || {
        let said = call("browser_console", json!({}));
        said.contains("A made-up throw").then_some(said)
    });
    for line in [
        "log: A made-up line",
        "warning: A made-up warning",
        "error: A made-up error",
        "error: Uncaught Error: A made-up throw",
    ] {
        assert!(console.contains(line), "no {line} in:\n{console}");
    }
    let network = until(30, "the page's fetches", || {
        let said = call("browser_network", json!({}));
        let done = |path: &str, status: &str| {
            said.lines()
                .any(|l| l.ends_with(path) && l.contains(&format!(" {status} fetch ")))
        };
        (done("/data.json", "200") && done("/missing.json", "404")).then_some(said)
    });
    let data = network.lines().find(|l| l.ends_with("/data.json")).unwrap();
    let id = data.split(' ').next().unwrap();
    let one = call("browser_network", json!({ "request": id }));
    assert!(one.contains("content-type: application/json"), "{one}");
    assert!(one.ends_with("{\"orders\": 3}"), "{one}");
    answers.extend([console, network, one]);
    for answer in &answers {
        for secret in ["made-up-cookie-value", "made-up-sign-in-value"] {
            assert!(
                !answer.contains(secret),
                "{secret} handed over in:\n{answer}"
            );
        }
    }
    std::fs::write(&go, "").unwrap();
    assert!(service.stop().success());
}

/// An agent's attach gives a page's file field a file from the chat's folders, and the page hears it; a file from
/// elsewhere on the computer is refused and the field keeps nothing: handing a site any file on the PC is the mistake.
#[test]
fn an_agent_attaches_a_file_from_the_chats_folders_and_never_one_from_elsewhere() {
    if gathr::browser::find().is_none() {
        eprintln!("SKIPPED: no Edge or Chrome on this computer");
        return;
    }
    let address = serve(&[(
        "/",
        "<!doctype html><title>Apply</title><input type=file id=f aria-label='Price list'>\
         <script>var changes = 0; f.onchange = () => changes++;</script>",
    )]);
    let dir = TempDir::new();
    let (service, token, go) = held_agent(&dir.0);
    let port = service.info.port;
    let call = |tool: &str, arguments| call_tool(port, &token, tool, arguments);
    let chat = service.call("GET", "/api/chats").json()[0]["id"]
        .as_str()
        .unwrap()
        .to_string();
    let auth = format!("Bearer {}", service.info.token);
    let path = format!("/api/chats/{chat}/files?name=price-list.txt");
    let saved =
        gathr::http::post(port, &path, &[("Authorization", &auth)], "made-up prices").unwrap();
    assert_eq!(saved.status, 200, "{}", saved.body);
    let saved: serde_json::Value = serde_json::from_str(&saved.body).unwrap();
    let inside = saved["path"].as_str().unwrap().to_string();
    let elsewhere = TempDir::new();
    let outside = elsewhere.0.join("secret-notes.txt");
    std::fs::write(&outside, "made-up secret").unwrap();

    call("browser_open", json!({ "address": address }));
    let read = text(&call("browser_read", json!({})));
    let line = read.lines().find(|l| l.contains("\"Price list\""));
    let line = line.unwrap_or_else(|| panic!("no file field in:\n{read}"));
    let field = line.rsplit('[').next().unwrap().trim_end_matches(']');
    let seen = || {
        let script = json!({ "script": "({ names: [...f.files].map((x) => x.name), changes })" });
        let seen = text(&call("browser_script", script));
        serde_json::from_str::<serde_json::Value>(seen.lines().nth(1).unwrap()).unwrap()
    };

    let refused = call("browser_attach", json!({ "ref": field, "file": outside }));
    assert_eq!(refused["isError"], true, "{refused}");
    assert!(
        text(&refused).contains("isn't a file in this chat's folders"),
        "{refused}"
    );
    assert_eq!(seen(), json!({ "names": [], "changes": 0 }));

    let attached = text(&call(
        "browser_attach",
        json!({ "ref": field, "file": inside }),
    ));
    assert!(
        attached.starts_with("Attached price-list.txt to button \"Price list\"."),
        "{attached}"
    );
    assert_eq!(seen(), json!({ "names": ["price-list.txt"], "changes": 1 }));
    std::fs::write(&go, "").unwrap();
    assert!(service.stop().success());
}

/// A service whose agent Kit has a turn held open in a chat: the service, the engine's token for Gathr's tools,
/// and the file that lets the turn end.
fn held_agent(dir: &Path) -> (TestService, String, std::path::PathBuf) {
    let (go, env) = (dir.join("go"), dir.join("env.jsonl"));
    let service = TestService::with_engine(
        dir,
        &[
            ("GATHR_BROWSER_PRIVATE", Path::new("1")),
            ("GATHR_REPLAY", &held_recording(dir, "signed_in")),
            ("GATHR_REPLAY_HOLD", &go),
            ("GATHR_REPLAY_ENV", &env),
        ],
    );
    let account = service.add_account("Kit's");
    sign_in_account(dir, &account);
    let kit = service.send(
        "POST",
        "/api/agents",
        json!({ "name": "Kit", "account": account }),
    );
    let kit = kit.json()["id"].as_str().unwrap().to_string();
    let chat = service.new_chat();
    let path = format!("/api/chats/{chat}/messages");
    service.send("POST", &path, json!({ "text": "Read it", "agent": kit }));
    let token: String = until(20, "the engine's token", || {
        let text = std::fs::read_to_string(&env).ok()?;
        let env: serde_json::Value = serde_json::from_str(text.lines().next()?).ok()?;
        env["GATHR_AGENT_TOKEN"].as_str().map(String::from)
    });
    (service, token, go)
}

/// A made-up site on this computer serving each path's page: its address.
fn serve(pages: &[(&'static str, &'static str)]) -> String {
    let site = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = format!("http://{}/", site.local_addr().unwrap());
    let pages = pages.to_vec();
    std::thread::spawn(move || {
        for stream in site.incoming() {
            let Ok(mut stream) = stream else { continue };
            let pages = pages.clone();
            // Each connection by itself: a browser opens one ahead that asks nothing, and reading it
            // in turn would hold every page behind it.
            std::thread::spawn(move || {
                let mut asked = [0u8; 2048];
                let n = stream.read(&mut asked).unwrap_or_default();
                let asked = String::from_utf8_lossy(&asked[..n]);
                let path = asked.split(' ').nth(1).unwrap_or("/");
                let page = pages
                    .iter()
                    .find(|(p, _)| *p == path)
                    .map_or("", |(_, page)| page);
                // A page may give its own status line and headers, a blank line before its body.
                let (head, body) = match page.starts_with("HTTP/1.1 ") {
                    true => page.split_once("\r\n\r\n").unwrap(),
                    false => ("HTTP/1.1 200 OK\r\nContent-Type: text/html", page),
                };
                let answer = format!(
                    "{head}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(answer.as_bytes());
            });
        }
    });
    address
}

/// The first page in a state message from the service that `found` holds for, waiting at most 60 s.
fn state_where(
    socket: &mut std::net::TcpStream,
    found: impl Fn(&serde_json::Value) -> bool,
) -> serde_json::Value {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    loop {
        let left = deadline.saturating_duration_since(std::time::Instant::now());
        assert!(!left.is_zero(), "waited 60 s for the page");
        socket.set_read_timeout(Some(left)).unwrap();
        let (text, payload) = receive(socket);
        let Some(state) = text
            .then(|| serde_json::from_slice::<serde_json::Value>(&payload).ok())
            .flatten()
            .filter(|s| s["type"] == "state")
        else {
            continue;
        };
        if let Some(page) = state["pages"]
            .as_array()
            .and_then(|p| p.iter().find(|p| found(p)))
        {
            return page.clone();
        }
    }
}

/// One frame from the service, unmasked: whether it is text, and its payload.
fn receive(socket: &mut std::net::TcpStream) -> (bool, Vec<u8>) {
    let mut head = [0u8; 2];
    socket.read_exact(&mut head).unwrap();
    let len = match head[1] & 0x7f {
        126 => {
            let mut n = [0u8; 2];
            socket.read_exact(&mut n).unwrap();
            u16::from_be_bytes(n) as usize
        }
        127 => {
            let mut n = [0u8; 8];
            socket.read_exact(&mut n).unwrap();
            u64::from_be_bytes(n) as usize
        }
        n => n as usize,
    };
    let mut payload = vec![0u8; len];
    socket.read_exact(&mut payload).unwrap();
    (head[0] & 0x0f == 1, payload)
}

/// The browser's own process: started with this data folder's profile, not one of its helpers and not
/// the relay.
fn main_browser(data: &Path) -> Option<String> {
    running(data)
        .into_iter()
        .find(|(_, line)| {
            line.contains("--user-data-dir")
                && !line.contains("--type=")
                && !line.contains("--browser-relay")
        })
        .map(|(pid, _)| pid)
}

/// Every process whose command line names this data folder, with its id.
fn running(data: &Path) -> Vec<(String, String)> {
    let name = data.file_name().unwrap().to_string_lossy().to_string();
    let listed = if cfg!(windows) {
        let list = "Get-CimInstance Win32_Process | ForEach-Object { \"$($_.ProcessId) $($_.CommandLine)\" }";
        Command::new("powershell")
            .args(["-NoProfile", "-Command", list])
            .output()
    } else {
        Command::new("ps")
            .args(["-axww", "-o", "pid=,command="])
            .output()
    };
    let listed = String::from_utf8_lossy(&listed.unwrap().stdout).to_string();
    listed
        .lines()
        .filter(|line| line.contains(&name) && !line.contains("Get-CimInstance"))
        .filter_map(|line| {
            let (pid, rest) = line.trim().split_once(' ')?;
            Some((pid.to_string(), rest.to_string()))
        })
        .collect()
}

/// The Browser tab's socket, past its handshake.
fn browser_socket(service: &TestService) -> std::net::TcpStream {
    let mut socket = std::net::TcpStream::connect(("127.0.0.1", service.info.port)).unwrap();
    let handshake = format!(
        "GET /api/browser?token={} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nUpgrade: websocket\r\n\
         Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
         Sec-WebSocket-Version: 13\r\n\r\n",
        service.info.token, service.info.port
    );
    socket.write_all(handshake.as_bytes()).unwrap();
    let mut head = Vec::new();
    let mut byte = [0u8];
    while !head.ends_with(b"\r\n\r\n") {
        socket.read_exact(&mut byte).unwrap();
        head.push(byte[0]);
    }
    let head = String::from_utf8_lossy(&head);
    assert!(head.starts_with("HTTP/1.1 101"), "{head}");
    socket
}

/// One text frame, masked as a client's must be.
fn send(socket: &mut std::net::TcpStream, text: &str) {
    let mask = [1u8, 2, 3, 4];
    let mut frame = vec![0x81, 0x80 | text.len() as u8];
    frame.extend_from_slice(&mask);
    frame.extend(text.bytes().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    socket.write_all(&frame).unwrap();
}
