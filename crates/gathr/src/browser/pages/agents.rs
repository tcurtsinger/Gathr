//! Agents in the person's browser (`browser_pages`, `browser_open`, `browser_read`, `browser_look`, `browser_scroll`,
//! `browser_size`, and `browser_click`, `browser_type`, `browser_script` and `browser_attach`, which act), and who has
//! control of each page: the agent whose call last named it, until its turn in that chat ends, the person's Stop, the page closing or the browser
//! stopping. There is no lock: the person's mouse and keys go to the page as ever, and another agent that
//! names the page takes it. The actor only finds the page and marks who has control; the DevTools calls
//! run in a task of their own that answers the call.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{Value, json};
use tokio::sync::{mpsc, oneshot};

use super::debug::{Filter, Kept, Ready};
use super::size::{Set, Sizing};
use super::{Actor, BLANK, Out, stay};
use crate::browser::act::{self, Seen, Spot, Watch};
use crate::browser::address::address;
use crate::browser::cdp::Cdp;
use crate::browser::look::{self, Picture};
use crate::browser::read::{self, Asked, Frames, Ref};
use crate::browser::{Cmd, INSTALL};

mod attach;

/// How long `browser_open` waits for the page to load before it answers with what it has.
const LOAD: Duration = Duration::from_secs(15);
/// What the agent whose control the person took back hears first, once.
const TOOK: &str = "The person took back control of the browser and stopped your last turn.";
const STARTING: &str = "The browser didn't start. Try again in a moment.";
pub(super) const NAME_ONE: &str = "Name a page: browser_pages lists them.";
const NOT_WEB: &str = "The browser opens web addresses only: a file on this computer doesn't open in it. \
    A design for the person to look at goes in your designs folder and opens in their Designs tab.";
const ASKING: &str = "The page is asking the person something.";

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
    Click {
        page: Option<String>,
        on: Place,
        hand: Hand,
    },
    /// The wheel turned by `down` and `right`, over `on` (a ref) when given; `on` alone brought into view; with
    /// nothing, one view down. Never asked about.
    Scroll {
        page: Option<String>,
        on: Option<String>,
        down: Option<f64>,
        right: Option<f64>,
    },
    /// Types `text` in `field` (a ref), or chooses it there, then presses `keys`.
    Type {
        page: Option<String>,
        field: Option<String>,
        text: Option<String>,
        add: bool,
        keys: Option<String>,
    },
    Script {
        page: Option<String>,
        script: String,
    },
    /// `files`, full paths in the chat's folders, given to `control` (a ref): a file field, or what opens a file chooser.
    Attach {
        page: Option<String>,
        control: String,
        files: Vec<String>,
    },
    /// A picture of the page's view, `control` (a ref) scrolled into it first.
    Look {
        page: Option<String>,
        control: Option<String>,
    },
    /// What the page said in its console, as `only` (errors and warnings) and the rest of `Filter` ask.
    Console {
        page: Option<String>,
        filter: Filter,
    },
    /// What the page fetched, `only` the failed; with `request` (an id from a list), that one's body.
    Network {
        page: Option<String>,
        filter: Filter,
        request: Option<String>,
    },
    /// The page laid out at a size, light or dark, while the agent has control of it; or back as it was.
    Size {
        page: Option<String>,
        sizing: Sizing,
    },
}

/// What a click is on: a control by its ref from the page's last read, or a place in the page in CSS pixels.
pub enum Place {
    Ref(String),
    At(f64, f64),
}

/// What the click tool does at its place: a click, a double click, a click of the right button, the pointer moved
/// onto it and nothing pressed, or a drag from it to another place.
pub enum Hand<P = Place> {
    Click,
    Double,
    Right,
    Hover,
    Drag(P),
}

/// An answer to an agent: its words, and a picture after them.
pub struct Said {
    pub text: String,
    pub picture: Option<Picture>,
}

pub(crate) type Answer = oneshot::Sender<Result<Said, String>>;

/// Where an agent's call is answered, the person's taking back of control said first when it is due.
pub(crate) struct Reply {
    to: Answer,
    took: bool,
}

impl Reply {
    pub(super) fn send(self, said: Result<String, String>) {
        self.answer(said.map(|text| Said {
            text,
            picture: None,
        }));
    }

    fn answer(self, said: Result<Said, String>) {
        let took = self.took;
        let first = |s: String| match took {
            true => format!("{TOOK}\n{s}"),
            false => s,
        };
        let said = said.map(|s| Said {
            text: first(s.text),
            picture: s.picture,
        });
        let _ = self.to.send(said.map_err(first));
    }
}

/// A new page an agent asked for, by the id the browser gave it, waiting until the page is set up.
pub(crate) struct Placed {
    id: String,
    by: By,
    url: String,
    reply: Reply,
}

/// A move or an act of an agent in a page, told what the page does next (`act::Watch`). An act's follows a
/// page it opens.
struct Load {
    page: String,
    to: mpsc::UnboundedSender<Seen>,
    follows: bool,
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
    /// Each page's refs from its last read, the first ref's at 0.
    refs: Arc<Mutex<HashMap<String, Vec<Ref>>>>,
    /// The frames from other sites in every page, for a read.
    pub(super) frames: Frames,
    loads: Vec<Load>,
    placed: Vec<Placed>,
    /// What each page an agent has had control of said and fetched since, by the page's id.
    pub(super) kept: HashMap<String, Kept>,
    /// The size and light or dark an agent set on a page, by the page's id, while an agent has control of it.
    pub(super) sizes: HashMap<String, Set>,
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
        self.kept.remove(page);
        self.sizes.remove(page);
        self.loads.retain(|l| l.page != page);
        if let Ok(mut refs) = self.refs.lock() {
            refs.remove(page);
        }
    }

    /// The browser is gone: so is every page's control, and the calls waiting on one end.
    pub(super) fn forget(&mut self) {
        self.control.clear();
        self.kept.clear();
        self.sizes.clear();
        self.loads.clear();
        self.placed.clear();
        self.frames.clear();
        if let Ok(mut refs) = self.refs.lock() {
            refs.clear();
        }
    }

    /// Tells what the page did to the moves and acts watching it.
    fn tell(&mut self, page: &str, seen: impl Fn() -> Seen) {
        self.loads.retain(|l| !l.to.is_closed());
        for load in self.loads.iter().filter(|l| l.page == page) {
            let _ = load.to.send(seen());
        }
    }

    /// A page began loading, or ended.
    pub(super) fn loading(&mut self, page: &str, started: bool) {
        self.tell(page, || if started { Seen::Started } else { Seen::Ended });
    }

    /// The page moved within its document (an anchor, an app's own history): no load follows.
    pub(super) fn moved(&mut self, page: &str) {
        self.tell(page, || Seen::Moved);
    }

    /// The page's own dialog opened.
    pub(super) fn asking(&mut self, page: &str) {
        self.tell(page, || Seen::Asking);
    }

    /// The page's main frame fired its load event, for the load of `loader`.
    pub(super) fn loaded(&mut self, page: &str, loader: &str) {
        self.tell(page, || Seen::Loaded(loader.to_string()));
    }

    /// A download began from the page, to `path`.
    pub(super) fn downloading(&mut self, page: &str, id: &str, path: &Path) {
        self.tell(page, || {
            Seen::Downloading(id.to_string(), path.to_path_buf())
        });
    }

    /// A download from the page is done, at `path`.
    pub(super) fn downloaded(&mut self, page: &str, id: &str, path: &Path) {
        self.tell(page, || {
            Seen::Downloaded(id.to_string(), path.to_path_buf())
        });
    }

    /// `opener` opened `page`: an act watching it watches the new page from now on.
    pub(super) fn opened(&mut self, opener: &str, page: &str) {
        self.loads.retain(|l| !l.to.is_closed());
        for load in self
            .loads
            .iter_mut()
            .filter(|l| l.follows && l.page == opener)
        {
            let _ = load.to.send(Seen::Opened(page.to_string()));
            load.page = page.to_string();
        }
    }

    /// A watch on the page, from now.
    fn watch(&mut self, page: &str, follows: bool) -> Watch {
        let (to, seen) = mpsc::unbounded_channel();
        let page = page.to_string();
        self.loads.push(Load { page, to, follows });
        Watch::new(seen)
    }

    /// The control the agent named by its ref (`e12`) in the page's last read.
    fn found(&self, page: &str, named: &str) -> Result<(String, Ref), String> {
        let named = named.trim().trim_matches(['[', ']']);
        let n = named
            .strip_prefix('e')
            .and_then(|n| n.parse::<usize>().ok());
        let refs = self.refs.lock().ok();
        let found = refs.and_then(|refs| refs.get(page)?.get(n?.checked_sub(1)?).cloned());
        found
            .map(|control| (named.to_string(), control))
            .ok_or_else(|| format!("No {named} on this page now. Read it again."))
    }
}

/// A page as one line: `Page <id> at <address>: <title>`. The window's steps read it.
pub(super) fn line(id: &str, url: &str, title: &str) -> String {
    format!("Page {id} at {url}: {title}")
}

pub(super) fn missing(id: &str) -> String {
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
            Ask::Click { page, on, hand } => self.act_for(by, page, Want::Click(on, hand), reply),
            Ask::Scroll {
                page,
                on,
                down,
                right,
            } => self.scroll_for(by, page, on, (down, right), reply),
            Ask::Type {
                page,
                field,
                text,
                add,
                keys,
            } => self.act_for(by, page, Want::Type(field, text, add, keys), reply),
            Ask::Script { page, script } => self.act_for(by, page, Want::Script(script), reply),
            Ask::Attach {
                page,
                control,
                files,
            } => self.act_for(by, page, Want::Attach(control, files), reply),
            Ask::Look { page, control } => self.look_for(by, page, control, reply),
            Ask::Console { page, filter } => self.console_for(by, page, filter, reply),
            Ask::Network {
                page,
                filter,
                request,
            } => self.network_for(by, page, filter, request, reply),
            Ask::Size { page, sizing } => self.size_for(by, page, sizing, reply),
        }
    }

    /// The agent's turn ended: so does its control of any page, and any size it set there.
    pub(in crate::browser) fn turn_ended(&mut self, turn: &str) {
        let had = self.agents.control.len();
        self.agents.control.retain(|_, c| c.turn != turn);
        if self.agents.control.len() != had {
            self.unset();
            self.publish();
        }
    }

    /// The person's Stop on a page the agent had: its control in that chat ends, with any size set there, and it hears
    /// so once.
    pub(in crate::browser) fn took_back(&mut self, agent: String, chat: String) {
        let ours = |c: &By| c.agent == agent && c.chat == chat;
        self.agents.control.retain(|_, c| !ours(c));
        self.agents.took.insert((agent, chat));
        self.unset();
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
    pub(super) fn named(&self, by: &By, page: Option<String>) -> Option<String> {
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

    /// The agent has control of the page, and it is the one it used last. Its console and network are
    /// collected from an agent's first call there on: when that is now, the wait for them to be on.
    pub(super) fn take(&mut self, by: &By, page: &str) -> Option<Ready> {
        self.agents.control.insert(page.to_string(), by.clone());
        let key = (by.agent.clone(), by.chat.clone());
        self.agents.last.insert(key, page.to_string());
        self.publish();
        self.collect(page)
    }

    async fn open_for(
        &mut self,
        by: By,
        (typed, page, new, go): (Option<String>, Option<String>, bool, Option<Go>),
        reply: Reply,
    ) {
        let url = match typed.as_deref().map(address) {
            Some(None) if go.is_none() => return reply.send(Err(NOT_WEB.into())),
            url => url.flatten().unwrap_or_default(),
        };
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
            None if !to => reply.send(Err(NAME_ONE.into())),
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
        let ready = self.take(&by, &id);
        let watch = self.agents.watch(&id, false);
        tokio::spawn(async move {
            if let Some(ready) = ready {
                ready.await;
            }
            reply.send(went(&cdp, (&id, &session, leaving), how, watch).await);
        });
    }

    fn read_for(&mut self, by: By, page: Option<String>, asked: Asked, reply: Reply) {
        let Some(id) = self.named(&by, page) else {
            return reply.send(Err(NAME_ONE.into()));
        };
        let (Some(cdp), Some(page)) = (self.cdp(), self.page(&id)) else {
            return reply.send(Err(missing(&id)));
        };
        let head = line(&page.id, &page.url, &page.title);
        let (session, frames) = (page.session.clone(), self.agents.frames.clone());
        self.take(&by, &id);
        let refs = self.agents.refs.clone();
        tokio::spawn(async move {
            let read = read::read(&cdp, &session, head, &asked, &frames).await;
            reply.send(read.map(|(text, found)| {
                if let Ok(mut refs) = refs.lock() {
                    refs.insert(id, found);
                }
                text
            }));
        });
    }

    /// A picture of the page the call names, as it shows now: the page's line, then the picture.
    fn look_for(&mut self, by: By, page: Option<String>, control: Option<String>, reply: Reply) {
        let Some(id) = self.named(&by, page) else {
            return reply.send(Err(NAME_ONE.into()));
        };
        let (Some(cdp), Some(page)) = (self.cdp(), self.page(&id)) else {
            return reply.send(Err(missing(&id)));
        };
        // A page with its own dialog open is stopped, and draws nothing until the person answers.
        if page.dialog.is_some() {
            return reply.send(Err(ASKING.into()));
        }
        let (session, size) = (page.session.clone(), page.size);
        let control = control.filter(|c| !c.trim().is_empty());
        let control = match control.map(|c| self.agents.found(&id, &c)).transpose() {
            Ok(control) => control,
            Err(why) => return reply.send(Err(why)),
        };
        self.take(&by, &id);
        tokio::spawn(async move {
            let on = Some(session.as_str());
            let looked = async {
                if let Some((n, control)) = &control {
                    act::place(&cdp, on, n, control).await?;
                }
                let picture =
                    look::picture(&cdp, on, (size.width, size.height, size.ratio)).await?;
                let text = info(&cdp, &id).await?;
                let picture = Some(picture);
                Ok(Said { text, picture })
            };
            // A browser that never draws the page (seen on a Mac CI runner) must not hold the agent's
            // call open for as long as its engine waits.
            let looked = tokio::time::timeout(LOAD, looked).await;
            let none = || Err("The browser gave no picture in 15 seconds.".to_string());
            reply.answer(looked.unwrap_or_else(|_| none()));
        });
    }

    /// A click, typing or a script, in the page the call names. A click, and keys pressed, are followed until
    /// what they start has loaded, or the page asks the person something; each answer ends with the page's line.
    fn act_for(&mut self, by: By, page: Option<String>, want: Want, reply: Reply) {
        let Some(id) = self.named(&by, page) else {
            return reply.send(Err(NAME_ONE.into()));
        };
        let (Some(cdp), Some(page)) = (self.cdp(), self.page(&id)) else {
            return reply.send(Err(missing(&id)));
        };
        // A page with its own dialog open answers nothing until the person does.
        if page.dialog.is_some() {
            return reply.send(Err(ASKING.into()));
        }
        let session = page.session.clone();
        let spot = |place: Place| match place {
            Place::Ref(named) => self.agents.found(&id, &named).map(|(n, c)| Spot::Ref(n, c)),
            Place::At(x, y) => Ok(Spot::At(x, y)),
        };
        let act = match want {
            Want::Click(on, hand) => {
                let hand = match hand {
                    Hand::Click => Ok(Hand::Click),
                    Hand::Double => Ok(Hand::Double),
                    Hand::Right => Ok(Hand::Right),
                    Hand::Hover => Ok(Hand::Hover),
                    Hand::Drag(to) => spot(to).map(Hand::Drag),
                };
                hand.and_then(|hand| Ok(Act::Click(spot(on)?, hand)))
            }
            Want::Type(field, text, add, keys) => {
                let keys = act::keys(keys.as_deref().unwrap_or_default());
                let field = field.map(|f| self.agents.found(&id, &f)).transpose();
                keys.and_then(|keys| Ok(Act::Type(field?, text, add, keys)))
            }
            Want::Script(script) => Ok(Act::Script(script)),
            Want::Attach(control, files) => self
                .agents
                .found(&id, &control)
                .map(|control| Act::Attach(control, files)),
        };
        let act = match act {
            Ok(act) => act,
            Err(why) => return reply.send(Err(why)),
        };
        self.take(&by, &id);
        let watch = self.agents.watch(&id, true);
        let out = self.out.clone();
        let ring_on = id.clone();
        let ring = move |edges: Value| {
            let ring = json!({ "type": "ring", "page": ring_on, "box": edges }).to_string();
            let _ = out.send(Out::Text(ring.into()));
        };
        tokio::spawn(async move {
            reply.send(acted(&cdp, (id, &session), act, (&ring, watch)).await);
        });
    }

    /// The wheel turned in the page the call names, or a control brought into view: the page's line, then where
    /// the view is. It takes control as a read does.
    fn scroll_for(
        &mut self,
        by: By,
        page: Option<String>,
        control: Option<String>,
        (down, right): (Option<f64>, Option<f64>),
        reply: Reply,
    ) {
        let Some(id) = self.named(&by, page) else {
            return reply.send(Err(NAME_ONE.into()));
        };
        let (Some(cdp), Some(page)) = (self.cdp(), self.page(&id)) else {
            return reply.send(Err(missing(&id)));
        };
        if page.dialog.is_some() {
            return reply.send(Err(ASKING.into()));
        }
        let session = page.session.clone();
        let control = control.filter(|c| !c.trim().is_empty());
        let control = match control.map(|c| self.agents.found(&id, &c)).transpose() {
            Ok(control) => control,
            Err(why) => return reply.send(Err(why)),
        };
        self.take(&by, &id);
        let by = (down.is_some() || right.is_some())
            .then(|| (right.unwrap_or_default(), down.unwrap_or_default()));
        tokio::spawn(async move {
            let on = Some(session.as_str());
            let scrolled = async {
                let over = match &control {
                    Some((n, control)) => Some(act::place(&cdp, on, n, control).await?.0),
                    None => None,
                };
                let view = act::scroll(&cdp, on, over, by).await?;
                Ok(format!("{}\n{view}", info(&cdp, &id).await?))
            };
            reply.send(scrolled.await);
        });
    }
}

/// An act as asked: a click, a hover or a drag on a place, typing in a field (a ref) with keys, a script, or files
/// attached to a control (a ref).
enum Want {
    Click(Place, Hand),
    Type(Option<String>, Option<String>, bool, Option<String>),
    Script(String),
    Attach(String, Vec<String>),
}

/// An act, its control found.
enum Act {
    Click(Spot, Hand<Spot>),
    Type(Option<(String, Ref)>, Option<String>, bool, Vec<act::Key>),
    Script(String),
    Attach((String, Ref), Vec<String>),
}

/// What a click that opened a page's file chooser adds: an agent gives a file with its own tool.
const FILE: &str = "The page asks for a file: give it with browser_attach.";

/// Does the act, and follows it: its line, a line for each download it started, then the page's, a new page's if it
/// opened one. A script is followed as a click is, so a download it starts is told.
async fn acted(
    cdp: &Cdp,
    (id, session): (String, &str),
    act: Act,
    (ring, mut watch): (&(dyn Fn(Value) + Sync), Watch),
) -> Result<String, String> {
    let on = Some(session);
    let (done, follow) = match act {
        Act::Script(script) => {
            let value = act::script(cdp, on, &script).await?;
            let (page, _, downloads) = watch.after(id).await;
            let mut said = format!("{}\n{value}", info(cdp, &page).await?);
            for line in downloads {
                said = format!("{said}\n{line}");
            }
            return Ok(said);
        }
        Act::Click(spot, hand) => (
            act::click(cdp, on, &spot, &hand, (ring, &mut watch)).await?,
            true,
        ),
        Act::Type(field, text, add, keys) => {
            let typed = (field.as_ref(), text.as_deref(), add);
            let follow = !keys.is_empty();
            (
                act::type_in(cdp, on, typed, &keys, (ring, &mut watch)).await?,
                follow,
            )
        }
        Act::Attach(control, files) => (
            attach::attach(cdp, on, &control, &files, (ring, &mut watch)).await?,
            true,
        ),
    };
    let (page, asking, downloads) = match (done.asking, follow) {
        (false, true) => watch.after(id).await,
        _ => (id, done.asking, Vec::new()),
    };
    let mut said = done.said;
    if watch.chose() {
        said = format!("{said} {FILE}");
    }
    if asking {
        said = format!("{said} {ASKING}");
    }
    for line in downloads {
        said = format!("{said}\n{line}");
    }
    Ok(match info(cdp, &page).await {
        Ok(line) => format!("{said}\n{line}"),
        Err(_) => said,
    })
}

/// The page's line, as it is now.
async fn info(cdp: &Cdp, id: &str) -> Result<String, String> {
    let info = cdp
        .call("Target.getTargetInfo", json!({ "targetId": id }), None)
        .await?;
    let text = |key: &str| info["targetInfo"][key].as_str().unwrap_or_default();
    Ok(line(id, text("url"), text("title")))
}

/// Makes the move, waits for the page to load, at most `LOAD`, and says where the page is then. A page
/// asking whether to leave stays, as for the person's own move. An address that is a download loads nothing: the
/// page stays, and the download is told.
async fn went(
    cdp: &Cdp,
    (id, session, leaving): (&str, &str, bool),
    how: How,
    mut watch: Watch,
) -> Result<String, String> {
    let on = Some(session);
    let mut failed = None;
    let mut downloads = Vec::new();
    let moved = async {
        stay(cdp, session, leaving).await;
        match how {
            How::To(url) => {
                let went = cdp.call("Page.navigate", json!({ "url": url }), on).await?;
                if went["isDownload"] == true {
                    downloads = watch.after(id.to_string()).await.2;
                    return Ok(());
                }
                failed = went["errorText"]
                    .as_str()
                    .filter(|e| !e.is_empty())
                    .map(String::from);
                // A move that failed, or one within the document (no loader), starts no load to wait for.
                if let (None, Some(loader)) = (&failed, went["loaderId"].as_str()) {
                    watch.loaded_by(loader).await;
                }
                return Ok(());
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
        watch.loaded().await;
        Ok::<_, String>(())
    };
    if let Ok(Err(why)) = tokio::time::timeout(LOAD, moved).await {
        return Err(why);
    }
    let mut at = info(cdp, id).await?;
    if let Some(why) = failed {
        at = format!("{at}\nIt didn't load: {why}");
    }
    for line in downloads {
        at = format!("{at}\n{line}");
    }
    Ok(at)
}
