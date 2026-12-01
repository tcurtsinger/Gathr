//! What a page said in its console and what it fetched (`browser_console`, `browser_network`), collected
//! from an agent's first call in the page until the page closes or the browser stops: the person's own
//! pages are left as they are. Kept in memory only and capped. No header, cookie or request body is kept,
//! so none can be handed to an agent; of a response, only its `content-type`, and its body asked of the
//! browser when an agent asks for it.

use std::collections::VecDeque;

use serde_json::{Value, json};

use super::Actor;
use super::agents::{By, NAME_ONE, Reply, line, missing};

/// The newest kept of each: console lines and requests.
const LINES: usize = 500;
const REQUESTS: usize = 300;
/// A console line's words, and a request's address, at most.
const WORDS: usize = 2_000;
const ADDRESS: usize = 500;
/// What one answer gives at most, the newest kept; and a response's body.
const MOST: usize = 40_000;
const BODY: usize = 20_000;
/// How many of the newest an answer gives unless asked, and at most.
const SHOWN: usize = 100;
const MOST_SHOWN: usize = 300;
const BEGAN: &str = "Collecting from now: reload the page to see its load.";

/// The wait for a page to have turned its console and network on.
pub(super) type Ready = std::pin::Pin<Box<dyn Future<Output = ()> + Send>>;

/// What an agent asked of a page's console or network: only the lines holding every word of `find`, case
/// ignored; with `only`, its errors and warnings, or its failed requests; the newest `lines`; and only
/// those after the mark `since`.
pub struct Filter {
    pub find: Option<String>,
    pub only: bool,
    pub lines: Option<usize>,
    pub since: Option<u64>,
}

/// One page's console lines and requests, oldest first, each numbered from 1 in the order it came.
#[derive(Default)]
pub(crate) struct Kept {
    said: VecDeque<Said>,
    saids: u64,
    requests: VecDeque<Request>,
    asked: u64,
}

struct Said {
    n: u64,
    kind: &'static str,
    words: String,
    at: Option<String>,
}

struct Request {
    n: u64,
    /// The browser's id for it.
    id: String,
    method: String,
    url: String,
    kind: String,
    status: Option<i64>,
    failed: Option<String>,
    /// Bytes as they came over the network.
    size: Option<f64>,
    /// The browser's clock, in seconds.
    began: f64,
    ended: Option<f64>,
    content: Option<String>,
}

impl Kept {
    /// An event of the page's: what its console, the browser or its network said.
    pub(super) fn heard(&mut self, method: &str, p: &Value) {
        match method {
            "Runtime.consoleAPICalled" => {
                let kind = match p["type"].as_str().unwrap_or_default() {
                    "error" | "assert" => "error",
                    "warning" => "warning",
                    "info" => "info",
                    "debug" => "debug",
                    _ => "log",
                };
                let args = p["args"].as_array().into_iter().flatten();
                let words = args.map(arg).collect::<Vec<_>>().join(" ");
                let frame = &p["stackTrace"]["callFrames"][0];
                self.say(kind, &words, place(&frame["url"], &frame["lineNumber"]));
            }
            "Runtime.exceptionThrown" => {
                let thrown = &p["exceptionDetails"];
                let error = &thrown["exception"];
                let said = error["description"].as_str().or(error["value"].as_str());
                let first = said.and_then(crate::text::first_line).unwrap_or_default();
                let text = thrown["text"].as_str().unwrap_or_default();
                let words = match text.contains(first) {
                    true => text.to_string(),
                    false => format!("{text} {first}"),
                };
                let frame = &thrown["stackTrace"]["callFrames"][0];
                let at = place(&thrown["url"], &thrown["lineNumber"])
                    .or_else(|| place(&frame["url"], &frame["lineNumber"]));
                self.say("error", &words, at);
            }
            "Log.entryAdded" => {
                let entry = &p["entry"];
                let kind = match entry["level"].as_str().unwrap_or_default() {
                    "error" => "error",
                    "warning" => "warning",
                    "verbose" => "debug",
                    "info" => "info",
                    _ => "log",
                };
                let words = entry["text"].as_str().unwrap_or_default();
                self.say(kind, words, place(&entry["url"], &entry["lineNumber"]));
            }
            "Network.requestWillBeSent" => {
                let id = p["requestId"].as_str().unwrap_or_default();
                // A redirect ends the request before it, under the same id.
                let moved = &p["redirectResponse"];
                if let (false, Some(before)) = (moved.is_null(), self.request(id)) {
                    before.answered(moved);
                    before.ended = p["timestamp"].as_f64();
                }
                self.asked += 1;
                let url = p["request"]["url"].as_str().unwrap_or_default();
                self.requests.push_back(Request {
                    n: self.asked,
                    id: id.to_string(),
                    method: p["request"]["method"].as_str().unwrap_or("GET").into(),
                    url: crate::text::cut(url, ADDRESS, false),
                    kind: p["type"].as_str().unwrap_or("other").to_lowercase(),
                    status: None,
                    failed: None,
                    size: None,
                    began: p["timestamp"].as_f64().unwrap_or_default(),
                    ended: None,
                    content: None,
                });
                if self.requests.len() > REQUESTS {
                    self.requests.pop_front();
                }
            }
            "Network.responseReceived" => {
                let kind = p["type"].as_str().map(str::to_lowercase);
                if let Some(request) = self.request(p["requestId"].as_str().unwrap_or_default()) {
                    request.answered(&p["response"]);
                    request.kind = kind.unwrap_or(request.kind.clone());
                }
            }
            "Network.loadingFinished" | "Network.loadingFailed" => {
                if let Some(request) = self.request(p["requestId"].as_str().unwrap_or_default()) {
                    request.ended = p["timestamp"].as_f64();
                    request.size = p["encodedDataLength"].as_f64();
                    if let Some(why) = p["errorText"].as_str() {
                        request.failed = Some(match p["blockedReason"].as_str() {
                            Some(blocked) => format!("{why} (blocked: {blocked})"),
                            None => why.to_string(),
                        });
                    }
                }
            }
            _ => {}
        }
    }

    fn say(&mut self, kind: &'static str, words: &str, at: Option<String>) {
        self.saids += 1;
        let words = words.split_whitespace().collect::<Vec<_>>().join(" ");
        self.said.push_back(Said {
            n: self.saids,
            kind,
            words: crate::text::cut(&words, WORDS, false),
            at,
        });
        if self.said.len() > LINES {
            self.said.pop_front();
        }
    }

    /// The newest request by the browser's id for it.
    fn request(&mut self, id: &str) -> Option<&mut Request> {
        self.requests.iter_mut().rev().find(|r| r.id == id)
    }
}

impl Request {
    /// Its response came: its status and `content-type`, the one header kept.
    fn answered(&mut self, response: &Value) {
        self.status = response["status"].as_i64();
        let headers = response["headers"].as_object().into_iter().flatten();
        let mut content = headers.filter(|(name, _)| name.eq_ignore_ascii_case("content-type"));
        let content = content.next().and_then(|(_, v)| v.as_str());
        self.content = content.or(response["mimeType"].as_str()).map(String::from);
    }

    fn failed(&self) -> bool {
        self.failed.is_some() || self.status.is_some_and(|s| s >= 400)
    }

    /// `r3 GET 200 fetch 1.2 KB 35 ms http://…`
    fn line(&self) -> String {
        let state = match (&self.failed, self.status) {
            (Some(why), _) => format!("failed: {why}"),
            (None, Some(status)) => status.to_string(),
            (None, None) => "pending".into(),
        };
        let mut parts = vec![
            format!("r{}", self.n),
            self.method.clone(),
            state,
            self.kind.clone(),
        ];
        parts.extend(self.size.map(bytes));
        parts.extend(self.ended.map(|ended| took(ended - self.began)));
        parts.push(self.url.clone());
        parts.join(" ")
    }
}

impl Actor {
    /// Collects the page's console and network from now, unless it already does: when it began now, the wait
    /// for the page to have turned them on. A move waits for it: sent at once, a new page's load can run before
    /// its document has them on, and its console and requests are lost (seen with a busy page beside it).
    pub(super) fn collect(&mut self, id: &str) -> Option<Ready> {
        let (cdp, page) = (self.cdp()?, self.page(id)?);
        if self.agents.kept.contains_key(id) {
            return None;
        }
        let on = Some(page.session.as_str());
        let calls =
            ["Runtime.enable", "Log.enable", "Network.enable"].map(|d| cdp.call(d, json!({}), on));
        self.agents.kept.insert(id.to_string(), Kept::default());
        Some(Box::pin(async move {
            for call in calls {
                let _ = call.await;
            }
        }))
    }

    pub(super) fn console_for(
        &mut self,
        by: By,
        page: Option<String>,
        filter: Filter,
        reply: Reply,
    ) {
        let (id, head, began) = match self.debugged(&by, page) {
            Ok(found) => found,
            Err(why) => return reply.send(Err(why)),
        };
        let kept = self.agents.kept.get(&id);
        let said = kept.into_iter().flat_map(|k| &k.said);
        let lines = said
            .filter(|s| !filter.only || s.kind == "error" || s.kind == "warning")
            .map(|s| {
                let at =
                    s.at.as_ref()
                        .map(|at| format!(" ({at})"))
                        .unwrap_or_default();
                (s.n, format!("{}: {}{at}", s.kind, s.words))
            });
        let mark = kept.map_or(0, |k| k.saids);
        let none = "Nothing in the console.";
        reply.send(Ok(shown(head, began, mark, &filter, lines.collect(), none)));
    }

    pub(super) fn network_for(
        &mut self,
        by: By,
        page: Option<String>,
        filter: Filter,
        request: Option<String>,
        reply: Reply,
    ) {
        let (id, head, began) = match self.debugged(&by, page) {
            Ok(found) => found,
            Err(why) => return reply.send(Err(why)),
        };
        let kept = self.agents.kept.get(&id);
        let mut requests = kept.into_iter().flat_map(|k| &k.requests);
        let Some(asked) = request.filter(|r| !r.trim().is_empty()) else {
            let lines = requests
                .filter(|r| !filter.only || r.failed())
                .filter(|r| words_in(&filter.find, &r.url))
                .map(|r| (r.n, r.line()));
            let mark = kept.map_or(0, |k| k.asked);
            let none = "No requests.";
            let all = Filter {
                find: None,
                ..filter
            };
            return reply.send(Ok(shown(head, began, mark, &all, lines.collect(), none)));
        };
        let asked = asked.trim().trim_start_matches('r');
        let Some(found) = requests.find(|r| r.n.to_string() == asked) else {
            let why = format!("No r{asked} on this page. browser_network lists them.");
            return reply.send(Err(why));
        };
        let content = found.content.clone().unwrap_or_default();
        let mut top = format!("{head}\n{}", found.line());
        if !content.is_empty() {
            top.push_str(&format!("\ncontent-type: {content}"));
        }
        let none = match (found.failed.is_some(), found.ended, found.status) {
            (true, ..) => Some("It failed, so it has no body."),
            (_, None, _) => Some("It hasn't finished."),
            (.., Some(301..=303 | 307 | 308)) => Some("A redirect has no body."),
            _ => None,
        };
        if let Some(none) = none {
            return reply.send(Ok(format!("{top}\n{none}")));
        }
        let (Some(cdp), Some(page)) = (self.cdp(), self.page(&id)) else {
            return reply.send(Err(missing(&id)));
        };
        let body = cdp.call(
            "Network.getResponseBody",
            json!({ "requestId": found.id }),
            Some(&page.session),
        );
        let size = found.size;
        tokio::spawn(async move {
            let body = match body.await {
                Ok(body) => text_of(&body, &content, size),
                Err(_) => "The browser no longer has its body.".to_string(),
            };
            reply.send(Ok(format!("{top}\n{body}")));
        });
    }

    /// The page a console or network call names, taken as a read takes it: its id, its line, and whether
    /// collecting began now.
    fn debugged(
        &mut self,
        by: &By,
        page: Option<String>,
    ) -> Result<(String, String, bool), String> {
        let id = self.named(by, page).ok_or(NAME_ONE)?;
        let page = self.page(&id).ok_or_else(|| missing(&id))?;
        let head = line(&page.id, &page.url, &page.title);
        let began = self.take(by, &id).is_some();
        Ok((id, head, began))
    }
}

/// A console argument as words: a string as it is, an object or array by its preview, else as the browser
/// describes it.
fn arg(a: &Value) -> String {
    if let Value::String(s) = &a["value"] {
        return s.clone();
    }
    let preview = &a["preview"];
    let props = preview["properties"].as_array();
    match (preview["subtype"].as_str(), props) {
        (None | Some("array"), Some(props)) if preview["type"] == "object" => {
            let array = preview["subtype"] == "array";
            let mut items: Vec<String> = props
                .iter()
                .map(|p| {
                    let value = p["value"]
                        .as_str()
                        .or(p["type"].as_str())
                        .unwrap_or_default();
                    match array {
                        true => value.to_string(),
                        false => format!("{}: {value}", p["name"].as_str().unwrap_or_default()),
                    }
                })
                .collect();
            if preview["overflow"] == true {
                items.push("…".into());
            }
            match array {
                true => format!("[{}]", items.join(", ")),
                false => format!("{{{}}}", items.join(", ")),
            }
        }
        _ if a["subtype"] == "null" => "null".into(),
        _ if !a["value"].is_null() => a["value"].to_string(),
        _ => a["unserializableValue"]
            .as_str()
            .or(a["description"].as_str())
            .or(a["type"].as_str())
            .unwrap_or_default()
            .to_string(),
    }
}

/// Where a line came from, as `app.js:42`: the address's last part (or the address, for a site's root) and
/// the line, counted from 1.
fn place(url: &Value, line: &Value) -> Option<String> {
    let url = url.as_str().filter(|u| !u.is_empty())?;
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let last = path.rsplit('/').next().filter(|l| !l.is_empty());
    let name = last.unwrap_or_else(|| path.split_once("://").map_or(path, |(_, rest)| rest));
    let name = crate::text::cut(name, 200, false);
    Some(match line.as_i64() {
        Some(n) => format!("{name}:{}", n + 1),
        None => name,
    })
}

fn words_in(find: &Option<String>, text: &str) -> bool {
    let lower = text.to_lowercase();
    let mut words = find.iter().flat_map(|f| f.split_whitespace());
    words.all(|w| lower.contains(&w.to_lowercase()))
}

/// The answer: the page's line, the line saying collecting began now when it did, the mark, then the newest
/// of `lines` that `filter` keeps, oldest first, within `MOST`.
fn shown(
    head: String,
    began: bool,
    mark: u64,
    filter: &Filter,
    lines: Vec<(u64, String)>,
    none: &str,
) -> String {
    let since = filter.since.unwrap_or(0);
    let kept: Vec<String> = lines
        .into_iter()
        .filter(|(n, line)| *n > since && words_in(&filter.find, line))
        .map(|(_, line)| line)
        .collect();
    let most = filter.lines.unwrap_or(SHOWN).clamp(1, MOST_SHOWN);
    let kept = &kept[kept.len().saturating_sub(most)..];
    let mut out = head;
    if began {
        out.push('\n');
        out.push_str(BEGAN);
    }
    out.push_str(&format!("\nMark {mark}."));
    if kept.is_empty() {
        out.push('\n');
        out.push_str(none);
        return out;
    }
    let mut size = out.chars().count();
    let fit = kept.iter().rev().take_while(|line| {
        size += line.chars().count() + 1;
        size <= MOST
    });
    let fit = fit.count();
    if fit < kept.len() {
        out.push_str(&format!("\n{} older lines left out.", kept.len() - fit));
    }
    for line in &kept[kept.len() - fit..] {
        out.push('\n');
        out.push_str(line);
    }
    out
}

/// A response's body as text, keys and secrets hidden, cut at `BODY`; a body that isn't text, by its kind
/// and size alone.
fn text_of(body: &Value, content: &str, size: Option<f64>) -> String {
    let said = body["body"].as_str().unwrap_or_default();
    let lower = content.to_lowercase();
    let texty = lower.starts_with("text/")
        || [
            "json",
            "javascript",
            "xml",
            "x-www-form-urlencoded",
            "svg",
            "csv",
        ]
        .iter()
        .any(|t| lower.contains(t));
    let text = match (body["base64Encoded"].as_bool().unwrap_or(false), texty) {
        (false, _) => said.to_string(),
        (true, true) => {
            let bytes = super::decode(said).unwrap_or_default();
            String::from_utf8_lossy(&bytes).into_owned()
        }
        (true, false) => {
            let size = size.map(|s| format!(", {}", bytes(s))).unwrap_or_default();
            let kind = if content.is_empty() {
                "of no kind"
            } else {
                content
            };
            return format!("Its body isn't text: {kind}{size}.");
        }
    };
    if text.is_empty() {
        return "Its body is empty.".into();
    }
    let text = crate::redact::redact(&text);
    if text.chars().count() <= BODY {
        return text;
    }
    let kept: String = text.chars().take(BODY).collect();
    format!("{kept}\nThe body was cut at 20,000 characters.")
}

fn bytes(n: f64) -> String {
    match n {
        n if n < 1024.0 => format!("{n} B"),
        n if n < 1024.0 * 1024.0 => format!("{:.1} KB", n / 1024.0),
        n => format!("{:.1} MB", n / 1024.0 / 1024.0),
    }
}

fn took(seconds: f64) -> String {
    match seconds {
        s if s < 1.0 => format!("{} ms", (s * 1000.0).round().max(0.0)),
        s => format!("{s:.1} s"),
    }
}
