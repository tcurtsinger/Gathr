//! Agents in the person's browser (`browser_pages`, `browser_open`, `browser_read`), and who has control
//! of each page: the agent whose call last named it, until its turn in that chat ends, the person's Stop,
//! the page closing or the browser stopping. There is no lock: the person's mouse and keys go to the page
//! as ever, and another agent that names the page takes it. The actor only finds the page and marks
//! who has control; the DevTools calls run in a task of their own that answers the call.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::oneshot;

use super::{Actor, BLANK, address, stay};
use crate::browser::cdp::Cdp;
use crate::browser::read::{self, Asked};
use crate::browser::{Cmd, INSTALL};

/// How long `browser_open` waits for the page to load before it answers with what it has.
const LOAD: Duration = Duration::from_secs(15);
/// What the agent whose control the person took back hears first, once.
const TOOK: &str = "The person took back control of the browser and stopped your last turn.";
const STARTING: &str = "The browser didn't start. Try again in a moment.";

/// Who calls: the agent, its chat, and the turn the call is in.
#[derive(Clone)]
pub struct By {
    pub agent: String,
    pub chat: String,
    pub turn: String,
}

pub enum Go {
    Back,
    Forward,
    Reload,
}

/// An agent's call. A call that names no page is about the page that agent used last in that chat.
pub enum Ask {
    /// The open pages, `close` closing that one first; `names` are the agents' names by their ids.
    Pages {
        close: Option<String>,
        names: HashMap<String, String>,
    },
    /// Goes to `address` in `page`, or in a new page; or back, forward or reload in `page`.
    Open {
        address: Option<String>,
        page: Option<String>,
        new: bool,
        go: Option<Go>,
    },
    Read {
        page: Option<String>,
        find: Option<String>,
        text: bool,
    },
}

pub(crate) type Answer = oneshot::Sender<Result<String, String>>;

/// Where an agent's call is answered, the person's taking back of control said first when it is due.
pub(crate) struct Reply {
    to: Answer,
    took: bool,
}

impl Reply {
    fn send(self, said: Result<String, String>) {
        let first = |s: String| match self.took {
            true => format!("{TOOK}\n{s}"),
            false => s,
        };
        let _ = self.to.send(said.map(first).map_err(first));
    }
}

/// A new page an agent asked for, by the id the browser gave it, waiting until the page is set up.
pub(crate) struct Placed {
    id: String,
    by: By,
    url: String,
    reply: Reply,
}

/// A move an agent made in a page, waiting for its load to start and then end.
struct Load {
    page: String,
    started: bool,
    done: oneshot::Sender<()>,
}

enum How {
    To(String),
    Reload,
    Step(i64),
}

/// Kept in memory only.
#[derive(Default)]
pub(crate) struct Agents {
    /// Who has control of each page, by the page's id.
    control: HashMap<String, By>,
    /// The page each agent used last in each chat.
    last: HashMap<(String, String), String>,
    /// Agents in chats whose control the person took back, not told yet.
    took: HashSet<(String, String)>,
    /// Each page's refs from its last read: each one's node (`backendDOMNodeId`), the first ref's at 0.
    refs: Arc<Mutex<HashMap<String, Vec<i64>>>>,
    loads: Vec<Load>,
    placed: Vec<Placed>,
}

impl Agents {
    /// Who has control of the page, as the windows are told: null, or the agent and its chat.
    pub(super) fn of(&self, page: &str) -> Value {
        let control = self.control.get(page);
        control.map_or(Value::Null, |c| json!({ "agent": c.agent, "chat": c.chat }))
    }

    /// The page closed.
    pub(super) fn gone(&mut self, page: &str) {
        self.control.remove(page);
        self.loads.retain(|l| l.page != page);
        if let Ok(mut refs) = self.refs.lock() {
            refs.remove(page);
        }
    }

    /// The browser is gone: so is every page's control, and the calls waiting on one end.
    pub(super) fn forget(&mut self) {
        self.control.clear();
        self.loads.clear();
        self.placed.clear();
        if let Ok(mut refs) = self.refs.lock() {
            refs.clear();
        }
    }

    /// A page began loading, or ended: a move waiting on it is answered once the load it started ends.
    pub(super) fn loading(&mut self, page: &str, started: bool) {
        let (ended, waiting) = std::mem::take(&mut self.loads)
            .into_iter()
            .map(|mut l| {
                l.started |= started && l.page == page;
                l
            })
            .partition(|l| !started && l.started && l.page == page);
        self.loads = waiting;
        for load in ended {
            let _ = load.done.send(());
        }
    }

    /// The page moved within its document (an anchor, an app's own history): no load follows, so a move
    /// waiting on it is answered now.
    pub(super) fn moved(&mut self, page: &str) {
        let (ended, waiting) = std::mem::take(&mut self.loads)
            .into_iter()
            .partition(|l| l.page == page);
        self.loads = waiting;
        for load in ended {
            let _ = load.done.send(());
        }
    }
}

/// A page as one line: `Page <id> at <address>: <title>`. The window's steps read it.
fn line(id: &str, url: &str, title: &str) -> String {
    format!("Page {id} at {url}: {title}")
}

fn missing(id: &str) -> String {
    format!("No page {id} is open. browser_pages lists them.")
}

impl Actor {
    pub(in crate::browser) async fn agent(&mut self, by: By, ask: Ask, to: Answer) {
        let took = self
            .agents
            .took
            .remove(&(by.agent.clone(), by.chat.clone()));
        let reply = Reply { to, took };
        if crate::browser::find().is_none() {
            return reply.send(Err(INSTALL.into()));
        }
        match ask {
            Ask::Pages { close, names } => {
                let listed = self.listed(&by, close, &names);
                reply.send(listed);
            }
            Ask::Open {
                address,
                page,
                new,
                go,
            } => self.open_for(by, (address, page, new, go), reply).await,
            Ask::Read { page, find, text } => self.read_for(by, page, Asked { find, text }, reply),
        }
    }

    /// The agent's turn ended: so does its control of any page.
    pub(in crate::browser) fn turn_ended(&mut self, turn: &str) {
        let had = self.agents.control.len();
        self.agents.control.retain(|_, c| c.turn != turn);
        if self.agents.control.len() != had {
            self.publish();
        }
    }

    /// The person's Stop on a page the agent had: its control in that chat ends, and it hears so once.
    pub(in crate::browser) fn took_back(&mut self, agent: String, chat: String) {
        let ours = |c: &By| c.agent == agent && c.chat == chat;
        self.agents.control.retain(|_, c| !ours(c));
        self.agents.took.insert((agent, chat));
        self.publish();
    }

    /// The new page an agent asked for has its id: it goes on once the page is set up.
    pub(in crate::browser) fn placed(&mut self, placed: Placed) {
        match self.page(&placed.id) {
            Some(_) => self.go_to(placed.by, placed.id, How::To(placed.url), placed.reply),
            None => self.agents.placed.push(placed),
        }
    }

    /// A page was set up: an agent's new page goes to its address.
    pub(super) fn set_up_for_agent(&mut self, id: &str) {
        if let Some(at) = self.agents.placed.iter().position(|p| p.id == id) {
            let placed = self.agents.placed.remove(at);
            self.go_to(placed.by, placed.id, How::To(placed.url), placed.reply);
        }
    }

    fn listed(
        &self,
        by: &By,
        close: Option<String>,
        names: &HashMap<String, String>,
    ) -> Result<String, String> {
        if let Some(id) = &close {
            if self.page(id).is_none() {
                return Err(missing(id));
            }
            if let Some(cdp) = self.cdp() {
                cdp.send("Target.closeTarget", json!({ "targetId": id }), None);
            }
        }
        let open = self.pages.iter().filter(|p| Some(&p.id) != close.as_ref());
        let lines: Vec<String> = open
            .map(|p| {
                let who = match self.agents.control.get(&p.id) {
                    Some(c) if c.agent == by.agent => ", you have control".to_string(),
                    Some(c) => {
                        let name = names.get(&c.agent).map_or("an agent", String::as_str);
                        format!(", {name} has control")
                    }
                    None => String::new(),
                };
                format!("{}{who}", line(&p.id, &p.url, &p.title))
            })
            .collect();
        Ok(match lines.is_empty() {
            true => "No pages are open.".into(),
            false => lines.join("\n"),
        })
    }

    /// The page the call names, else the one the agent used last in its chat, while it is open.
    fn named(&self, by: &By, page: Option<String>) -> Option<String> {
        let last = || {
            let key = (by.agent.clone(), by.chat.clone());
            self.agents
                .last
                .get(&key)
                .filter(|id| self.page(id).is_some())
                .cloned()
        };
        page.map(|p| p.trim().to_string()).or_else(last)
    }

    /// The address of the page the call names, else of the one the agent used last in its chat.
    pub(in crate::browser) fn address_of(&self, by: &By, page: Option<String>) -> Option<String> {
        let id = self.named(by, page)?;
        self.page(&id).map(|p| p.url.clone())
    }

    /// The agent has control of the page, and it is the one it used last.
    fn take(&mut self, by: &By, page: &str) {
        self.agents.control.insert(page.to_string(), by.clone());
        let key = (by.agent.clone(), by.chat.clone());
        self.agents.last.insert(key, page.to_string());
        self.publish();
    }

    async fn open_for(
        &mut self,
        by: By,
        (typed, page, new, go): (Option<String>, Option<String>, bool, Option<Go>),
        reply: Reply,
    ) {
        let url = typed.as_deref().map(address).unwrap_or_default();
        if url.is_empty() && go.is_none() {
            return reply.send(Err("Give an address, or go.".into()));
        }
        self.start().await;
        let Some(cdp) = self.cdp() else {
            return reply.send(Err(STARTING.into()));
        };
        let named = self.named(&by, page);
        let how = match go {
            Some(Go::Back) => How::Step(-1),
            Some(Go::Forward) => How::Step(1),
            Some(Go::Reload) => How::Reload,
            None => How::To(url.clone()),
        };
        let to = matches!(how, How::To(_));
        match named {
            Some(id) if !(new && to) => self.go_to(by, id, how, reply),
            None if !to => reply.send(Err("Name a page: browser_pages lists them.".into())),
            // Blank first, so it is laid out at its size before it loads. Never shown unless no
            // page is: the page the person sees stays theirs.
            _ => {
                let created = cdp.call("Target.createTarget", json!({ "url": BLANK }), None);
                let said = self.said.clone();
                tokio::spawn(async move {
                    let id = created
                        .await
                        .map(|c| c["targetId"].as_str().map(String::from));
                    match id {
                        Ok(Some(id)) => {
                            let _ = said.send(Cmd::Placed(Placed { id, by, url, reply }));
                        }
                        Ok(None) => reply.send(Err("The browser didn't open a page".into())),
                        Err(why) => reply.send(Err(why)),
                    }
                });
            }
        }
    }

    fn go_to(&mut self, by: By, id: String, how: How, reply: Reply) {
        let (Some(cdp), Some(page)) = (self.cdp(), self.page(&id)) else {
            return reply.send(Err(missing(&id)));
        };
        let none = match how {
            How::Step(-1) if !page.back => Some("There's no page to go back to."),
            How::Step(1) if !page.forward => Some("There's no page to go forward to."),
            _ => None,
        };
        if let Some(none) = none {
            return reply.send(Err(none.into()));
        }
        let (session, leaving) = (page.session.clone(), page.leaving());
        self.take(&by, &id);
        let (done, loaded) = oneshot::channel();
        self.agents.loads.push(Load {
            page: id.clone(),
            started: false,
            done,
        });
        tokio::spawn(async move {
            reply.send(went(&cdp, (&id, &session, leaving), how, loaded).await);
        });
    }

    fn read_for(&mut self, by: By, page: Option<String>, asked: Asked, reply: Reply) {
        let Some(id) = self.named(&by, page) else {
            return reply.send(Err("Name a page: browser_pages lists them.".into()));
        };
        let (Some(cdp), Some(page)) = (self.cdp(), self.page(&id)) else {
            return reply.send(Err(missing(&id)));
        };
        let head = line(&page.id, &page.url, &page.title);
        let session = page.session.clone();
        self.take(&by, &id);
        let refs = self.agents.refs.clone();
        tokio::spawn(async move {
            let read = read::read(&cdp, &session, head, &asked).await;
            reply.send(read.map(|(text, found)| {
                if let Ok(mut refs) = refs.lock() {
                    refs.insert(id, found);
                }
                text
            }));
        });
    }
}

/// Makes the move, waits for the page to load, at most `LOAD`, and says where the page is then. A page
/// asking whether to leave stays, as for the person's own move.
async fn went(
    cdp: &Cdp,
    (id, session, leaving): (&str, &str, bool),
    how: How,
    loaded: oneshot::Receiver<()>,
) -> Result<String, String> {
    let on = Some(session);
    let mut failed = None;
    let moved = async {
        stay(cdp, session, leaving).await;
        match how {
            How::To(url) => {
                let went = cdp.call("Page.navigate", json!({ "url": url }), on).await?;
                failed = went["errorText"]
                    .as_str()
                    .filter(|e| !e.is_empty())
                    .map(String::from);
                // A move that failed starts no load to wait for.
                if failed.is_some() {
                    return Ok(());
                }
            }
            How::Reload => _ = cdp.call("Page.reload", json!({}), on).await?,
            How::Step(step) => {
                let history = cdp.call("Page.getNavigationHistory", json!({}), on).await?;
                let at = history["currentIndex"].as_i64().unwrap_or_default() + step;
                let entry = &history["entries"][at.max(0) as usize]["id"];
                let to = json!({ "entryId": entry });
                cdp.call("Page.navigateToHistoryEntry", to, on).await?;
            }
        }
        let _ = loaded.await;
        Ok::<_, String>(())
    };
    if let Ok(Err(why)) = tokio::time::timeout(LOAD, moved).await {
        return Err(why);
    }
    let info = cdp
        .call("Target.getTargetInfo", json!({ "targetId": id }), None)
        .await?;
    let text = |key: &str| {
        info["targetInfo"][key]
            .as_str()
            .unwrap_or_default()
            .to_string()
    };
    let at = line(id, &text("url"), &text("title"));
    Ok(match failed {
        Some(why) => format!("{at}\nIt didn't load: {why}"),
        None => at,
    })
}
