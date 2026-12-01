//! What an agent does in a page (`browser_click`, `browser_type`, `browser_script`, `browser_scroll`), as the
//! person's own mouse and keys do it: a control by its ref from the page's last read is scrolled into view and
//! pressed at its centre, hovered or dragged, a field is focused and typed in, a choice is picked so the page hears
//! it, the wheel turns. What follows an act, a page going somewhere or asking the person something, is watched
//! (`Watch`).

use std::collections::VecDeque;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{Value, json};
use tokio::sync::mpsc;

use super::cdp::Cdp;
use super::pages::agents::Hand;
use super::read::Ref;

/// How soon after an act a load must start to be waited for.
const SOON: Duration = Duration::from_millis(500);
/// How many moves a drag makes on its way, so a page that follows the pointer sees it travel.
const STEPS: u8 = 10;
/// How often the view is read after the wheel turns, at most how many times, and how many times in a row it may
/// not have moved before the wheel is taken to have moved nothing.
const STILL: Duration = Duration::from_millis(50);
const SETTLING: usize = 40;
const UNMOVED: usize = 8;
/// How long a load is waited for, as `browser_open` waits.
const LOAD: Duration = Duration::from_secs(15);
/// How long a script may run.
const SCRIPT: Duration = Duration::from_secs(15);
/// A script's answer at most.
const MOST: usize = 20_000;
/// Roles typed in, or chosen in: any other control is clicked.
const TYPED: &[&str] = &["textbox", "searchbox", "combobox", "spinbutton", "listbox"];
/// The keys an agent may press, with their key codes.
const KEYS: &[(&str, i64)] = &[
    ("Enter", 13),
    ("Tab", 9),
    ("Escape", 27),
    ("Backspace", 8),
    ("Delete", 46),
    ("ArrowUp", 38),
    ("ArrowDown", 40),
    ("ArrowLeft", 37),
    ("ArrowRight", 39),
    ("PageUp", 33),
    ("PageDown", 34),
    ("Home", 36),
    ("End", 35),
];
const KEYS_ARE: &str = "Keys can be Enter, Tab, Escape, Backspace, Delete, ArrowUp, ArrowDown, ArrowLeft, \
                        ArrowRight, PageUp, PageDown, Home and End, each with Ctrl+, Shift+ or Alt+ before it.";

/// Nothing when the node at the place is `t` or inside it (up through shadow roots' hosts), else what that node
/// is, by its role or tag and its first words. With no `t`, always what it is.
const AT: &str = "function (t) {
  for (let n = this; t && n; n = n.parentNode || n.host) if (n === t) return '';
  const e = this.nodeType === 1 ? this : this.parentElement;
  if (!e) return this.nodeName.toLowerCase();
  const words = (e.innerText || e.value || e.getAttribute('aria-label') || '').trim().split(/\\s+/).slice(0, 8).join(' ');
  const what = e.getAttribute('role') || e.localName;
  return words ? what + ' \"' + words + '\"' : what;
}";
/// A choice's options by their words: the option `want` names picked, so the page hears `input` and `change` as
/// from the person, or the options' words when none matches. A list of the page's own (not a select) has its
/// option clicked: its index. Null for a combobox that is a field to type in.
const CHOOSE: &str = "function (want) {
  const own = this.localName === 'select';
  if (!own && this.getAttribute('role') !== 'listbox') return null;
  const options = own ? [...this.options] : [...this.querySelectorAll('[role=option]')];
  const words = (o) => ((own ? o.text : o.innerText || o.textContent) || '').trim();
  const at = options.findIndex((o) => words(o).toLowerCase() === want.trim().toLowerCase());
  if (at < 0) return { choices: options.map(words) };
  if (own) {
    options[at].selected = true;
    this.dispatchEvent(new Event('input', { bubbles: true }));
    this.dispatchEvent(new Event('change', { bubbles: true }));
  }
  return { chose: words(options[at]), at: own ? -1 : at };
}";
const OPTION: &str = "function (at) { return this.querySelectorAll('[role=option]')[at]; }";
/// What a field holds selected, so typing replaces it; with `add`, nothing, and the caret at its end.
const SELECT: &str = "function (add) {
  if (typeof this.select === 'function' && typeof this.value === 'string') {
    if (!add) return this.select();
    try { this.setSelectionRange(this.value.length, this.value.length); } catch {}
    return;
  }
  const range = this.ownerDocument.createRange();
  range.selectNodeContents(this);
  if (add) range.collapse(false);
  const selection = this.ownerDocument.getSelection();
  selection.removeAllRanges();
  selection.addRange(range);
}";

/// What the page does after an act, as the browser tells it.
pub(crate) enum Seen {
    Started,
    Ended,
    /// It moved within its document: no load follows.
    Moved,
    /// It opened a new page, by its id: what follows is that page's.
    Opened(String),
    /// Its own dialog opened: the page waits for the person.
    Asking,
    /// Its main frame's load event, by the loader that loaded it (`Page.lifecycleEvent` "load").
    Loaded(String),
    /// A download began from it, by its id, to this file; then it was done, there. It makes no move.
    Downloading(String, PathBuf),
    Downloaded(String, PathBuf),
    /// Its file chooser opened: the file field's node, and whether it takes several files.
    Chose(i64, bool),
}

/// What an act did, in one line, and whether the page then asked the person something.
pub(crate) struct Acted {
    pub said: String,
    pub asking: bool,
}

/// A control by the ref the agent gave (`e12`), or a place in the page in CSS pixels.
pub(crate) enum Spot {
    Ref(String, Ref),
    At(f64, f64),
}

/// A key to press, as named.
pub(crate) struct Key {
    name: &'static str,
    code: i64,
    modifiers: i64,
    said: String,
}

/// What the page does, from just before an act until what follows it has been seen.
pub(crate) struct Watch {
    seen: mpsc::UnboundedReceiver<Seen>,
    early: VecDeque<Seen>,
    /// The file chooser the act opened, not given a file yet.
    chose: Option<(i64, bool)>,
}

impl Watch {
    pub fn new(seen: mpsc::UnboundedReceiver<Seen>) -> Watch {
        let early = VecDeque::new();
        Watch {
            seen,
            early,
            chose: None,
        }
    }

    /// Whether the act opened a file chooser that no file was given to.
    pub fn chose(&self) -> bool {
        self.chose.is_some()
    }

    /// The file chooser the act opened, waiting at most `wait` for it: its field's node, and whether it takes several.
    pub async fn chooser(&mut self, wait: Duration) -> Option<(i64, bool)> {
        let until = Instant::now() + wait;
        while self.chose.is_none() {
            match tokio::time::timeout_at(until.into(), self.seen.recv()).await {
                Ok(Some(Seen::Chose(node, several))) => self.chose = Some((node, several)),
                Ok(Some(seen)) => self.early.push_back(seen),
                _ => break,
            }
        }
        self.chose.take()
    }

    /// Runs `act`, unless the page asks the person something meanwhile (None): the page then waits for them,
    /// and so would the act.
    async fn during<T>(
        &mut self,
        act: impl Future<Output = Result<T, String>>,
    ) -> Result<Option<T>, String> {
        tokio::pin!(act);
        loop {
            tokio::select! {
                done = &mut act => return done.map(Some),
                seen = self.seen.recv() => match seen {
                    Some(Seen::Asking) => return Ok(None),
                    Some(Seen::Chose(node, several)) => self.chose = Some((node, several)),
                    Some(seen) => self.early.push_back(seen),
                    None => return act.await.map(Some),
                },
            }
        }
    }

    async fn next(&mut self, until: Instant) -> Option<Seen> {
        loop {
            let seen = match self.early.pop_front() {
                Some(seen) => seen,
                None => tokio::time::timeout_at(until.into(), self.seen.recv())
                    .await
                    .ok()
                    .flatten()?,
            };
            match seen {
                Seen::Chose(node, several) => self.chose = Some((node, several)),
                seen => return Some(seen),
            }
        }
    }

    /// What follows an act on `page`: a load that starts within `SOON`, or a page the act opened, is waited
    /// for until it has loaded, at most `LOAD`. A load that ends with no page loaded became a download (or
    /// failed): the download begins after it, so `SOON` more is waited for one. The page it ends on, whether it
    /// asks the person something, and a line for each download begun meanwhile: `Downloaded orders.csv to <path>.`
    /// once done, else `Downloading`.
    pub async fn after(&mut self, mut page: String) -> (String, bool, Vec<String>) {
        let mut until = Instant::now() + SOON;
        let (mut started, mut loaded, mut asking) = (false, false, false);
        let mut downloads: Vec<(String, PathBuf, bool)> = Vec::new();
        while let Some(seen) = self.next(until).await {
            match seen {
                Seen::Asking => {
                    asking = true;
                    break;
                }
                // A page opened this way is loading already when it is told of: its load's end is waited for.
                Seen::Opened(id) => {
                    (page, started, loaded) = (id, true, false);
                    until = Instant::now() + LOAD;
                }
                Seen::Started if !started => {
                    (started, loaded) = (true, false);
                    until = Instant::now() + LOAD;
                }
                Seen::Loaded(_) => loaded = true,
                Seen::Ended if started && loaded => break,
                Seen::Ended if started => {
                    started = false;
                    until = Instant::now() + SOON;
                }
                Seen::Moved if !started => break,
                Seen::Downloading(id, path) => downloads.push((id, path, false)),
                Seen::Downloaded(id, path) => {
                    for d in downloads.iter_mut().filter(|d| d.0 == id) {
                        (d.1, d.2) = (path.clone(), true);
                    }
                    if !started && downloads.iter().all(|d| d.2) {
                        break;
                    }
                }
                _ => {}
            }
        }
        let told = downloads.iter().map(|(_, path, done)| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let how = if *done { "Downloaded" } else { "Downloading" };
            format!("{how} {name} to {}.", path.display())
        });
        (page, asking, told.collect())
    }

    /// Until the load of `loader`, the move's own: a page's other loads (a new page's own blank first one)
    /// don't end it. The watch is older than the move, so its load can't have come before.
    pub async fn loaded_by(mut self, loader: &str) {
        while let Some(seen) = self.seen.recv().await {
            if matches!(&seen, Seen::Loaded(l) if l == loader) {
                return;
            }
        }
    }

    /// Until the load the move started has ended, or the page moved within its document: back, forward and
    /// reload, which give no loader to wait on.
    pub async fn loaded(mut self) {
        let mut started = false;
        while let Some(seen) = self.seen.recv().await {
            match seen {
                Seen::Started => started = true,
                Seen::Ended if started => return,
                Seen::Moved => return,
                _ => {}
            }
        }
    }
}

/// The keys as an agent names them, `Enter`, `Ctrl+Home`, several split by spaces or commas; anything else is
/// refused with the keys there are.
pub(crate) fn keys(said: &str) -> Result<Vec<Key>, String> {
    let named = said.split([' ', ',']).filter(|k| !k.is_empty());
    let key = |typed: &str| {
        let mut parts: Vec<&str> = typed.split('+').collect();
        let last = parts.pop().unwrap_or_default();
        let found = KEYS.iter().find(|(n, _)| n.eq_ignore_ascii_case(last));
        let &(name, code) = found.ok_or(KEYS_ARE)?;
        let (mut modifiers, mut said) = (0, String::new());
        for part in parts {
            let (bit, word) = match part.to_ascii_lowercase().as_str() {
                "alt" => (1, "Alt+"),
                "ctrl" => (2, "Ctrl+"),
                "shift" => (8, "Shift+"),
                _ => return Err(KEYS_ARE),
            };
            modifiers |= bit;
            said.push_str(word);
        }
        said.push_str(name);
        Ok(Key {
            name,
            code,
            modifiers,
            said,
        })
    };
    named
        .map(key)
        .collect::<Result<_, _>>()
        .map_err(String::from)
}

/// Clicks a control, unless something else is on top of it, or a place; or moves the pointer onto it, or drags it
/// to another. The control, a drag's start, is ringed in the window.
pub(crate) async fn click(
    cdp: &Cdp,
    on: Option<&str>,
    spot: &Spot,
    hand: &Hand<Spot>,
    (ring, watch): (&(dyn Fn(Value) + Sync), &mut Watch),
) -> Result<Acted, String> {
    // A drag's end is brought into view first: bringing its start into view then moves the page again only when
    // both can't show at once.
    if let Hand::Drag(Spot::Ref(n, control)) = hand {
        place(cdp, on, n, control).await?;
    }
    let (at, what) = match spot {
        Spot::Ref(n, control) => {
            let (at, edges) = place(cdp, on, n, control).await?;
            if let Some(what) = covering(cdp, on, at, control).await? {
                return Err(format!("Covered by {what}. Nothing was clicked."));
            }
            ring(edges);
            (at, control.named())
        }
        Spot::At(x, y) => (
            (*x, *y),
            at_place(cdp, on, (*x, *y), None).await?.unwrap_or_default(),
        ),
    };
    // Whether the page asked the person something meanwhile, and what was done.
    let (asking, said) = match hand {
        Hand::Hover => {
            let moved = mouse("mouseMoved", at, "none", 0, 0);
            let moved = cdp.call("Input.dispatchMouseEvent", moved, on);
            let asking = watch.during(moved).await?.is_none();
            (asking, format!("Hovered {what}."))
        }
        Hand::Drag(to) => {
            let (end, named) = match to {
                Spot::Ref(n, control) => (edges(cdp, on, n, control).await?.0, control.named()),
                Spot::At(x, y) => ((*x, *y), format!("{x}, {y}")),
            };
            let asking = watch.during(drag(cdp, on, at, end)).await?.is_none();
            (asking, format!("Dragged {what} to {named}."))
        }
        Hand::Click | Hand::Double | Hand::Right => {
            let (double, right) = (matches!(hand, Hand::Double), matches!(hand, Hand::Right));
            let asking = watch
                .during(press(cdp, on, at, double, right))
                .await?
                .is_none();
            (asking, format!("Clicked {what}."))
        }
    };
    Ok(Acted { said, asking })
}

/// Turns the wheel by `by` (right, down) over `over`, else over the middle of the view, as the person's: a page
/// that listens to the wheel, or loads more as it nears its end, hears it. With neither, one view's height down;
/// with `over` alone, nothing turns. Then, once the view is still, where it is: `View at 800 of 3400.`
pub(crate) async fn scroll(
    cdp: &Cdp,
    on: Option<&str>,
    over: Option<(f64, f64)>,
    by: Option<(f64, f64)>,
) -> Result<String, String> {
    let mut seen = view(cdp, on).await?;
    let by = by.or(over.is_none().then_some((0.0, seen[3])));
    if let Some((right, down)) = by {
        let (x, y) = over.unwrap_or((seen[2] / 2.0, seen[3] / 2.0));
        let wheel =
            json!({ "type": "mouseWheel", "x": x, "y": y, "deltaX": right, "deltaY": down });
        cdp.call("Input.dispatchMouseEvent", wheel, on).await?;
        // The page starts moving a while after the wheel's event is handled (about 150 ms seen on Edge), and
        // glides: once it has moved, until it is still; an area inside the page, or a page at its end, never
        // moves the view, and is given up on sooner.
        let (mut still, mut moved) = (0, false);
        for _ in 0..SETTLING {
            tokio::time::sleep(STILL).await;
            let now = view(cdp, on).await?;
            moved |= now != seen;
            still = if now == seen { still + 1 } else { 0 };
            seen = now;
            if still >= if moved { 2 } else { UNMOVED } {
                break;
            }
        }
    }
    let [x, y, width, _, across, long] = seen.map(f64::round);
    let mut said = format!("View at {y} of {long}");
    if across > width {
        said.push_str(&format!(", {x} of {across} across"));
    }
    Ok(format!("{said}."))
}

/// Where the view is in the page, in CSS pixels: its left and top, its width and height, and the page's.
async fn view(cdp: &Cdp, on: Option<&str>) -> Result<[f64; 6], String> {
    let metrics = cdp.call("Page.getLayoutMetrics", json!({}), on).await?;
    let (view, page) = (&metrics["cssVisualViewport"], &metrics["cssContentSize"]);
    let n = |v: &Value| v.as_f64().unwrap_or_default();
    Ok([
        n(&view["pageX"]),
        n(&view["pageY"]),
        n(&view["clientWidth"]),
        n(&view["clientHeight"]),
        n(&page["width"]),
        n(&page["height"]),
    ])
}

/// Types `text` in a field, replacing what it holds unless `add`, or chooses it in a choice; then presses
/// `keys`, with no field at the one that has the keys. The field is ringed in the window.
pub(crate) async fn type_in(
    cdp: &Cdp,
    on: Option<&str>,
    (field, text, add): (Option<&(String, Ref)>, Option<&str>, bool),
    keys: &[Key],
    (ring, watch): (&(dyn Fn(Value) + Sync), &mut Watch),
) -> Result<Acted, String> {
    let mut said = Vec::new();
    match (field, text) {
        (None, Some(_)) => return Err("Give the ref of the field to type in.".into()),
        (None, None) if keys.is_empty() => {
            return Err("Give text and a field's ref, or keys to press.".into());
        }
        (None, None) => {}
        (Some((_, control)), _) if !TYPED.contains(&control.role.as_str()) => {
            return Err(format!("{} isn't typed in: click it.", control.named()));
        }
        (Some((n, control)), text) => {
            let (_, edges) = place(cdp, on, n, control).await?;
            ring(edges);
            let node = json!({ "backendNodeId": control.node });
            let chose = match text {
                Some(text) => choose(cdp, on, control, text, watch).await?,
                None => None,
            };
            if let Some(chose) = chose {
                said.push(chose);
            } else {
                cdp.call("DOM.focus", node, control.on(on)).await?;
                if let Some(text) = text {
                    fill(cdp, on, control, text, add).await?;
                }
                said.push(format!("Typed in {}", control.named()));
            }
        }
    }
    if !keys.is_empty() {
        let pressing = async {
            for key in keys {
                press_key(cdp, on, key).await?;
            }
            Ok(())
        };
        let pressed = keys
            .iter()
            .map(|k| k.said.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        said.push(format!(
            "{}ressed {pressed}",
            if said.is_empty() { "P" } else { "p" }
        ));
        if watch.during(pressing).await?.is_none() {
            let said = format!("{}.", said.join(" and "));
            return Ok(Acted { said, asking: true });
        }
    }
    let said = format!("{}.", said.join(" and "));
    Ok(Acted {
        said,
        asking: false,
    })
}

/// Runs an agent's script in the page's main frame: its last value, as JSON, cut at `MOST`. A thrown error
/// fails with its own first line.
pub(crate) async fn script(cdp: &Cdp, on: Option<&str>, script: &str) -> Result<String, String> {
    let run = json!({
        "expression": script, "returnByValue": true, "awaitPromise": true, "userGesture": false,
        "timeout": SCRIPT.as_millis() as u64,
    });
    let ran = tokio::time::timeout(SCRIPT, cdp.call("Runtime.evaluate", run, on)).await;
    let ran = ran.map_err(|_| "The script didn't finish in 15 seconds.".to_string())??;
    if let Some(thrown) = ran.get("exceptionDetails") {
        let error = &thrown["exception"];
        let why = match (&error["description"], &error["value"]) {
            (Value::String(said), _) => said.clone(),
            (_, Value::String(value)) => value.clone(),
            (_, Value::Null) => thrown["text"].as_str().unwrap_or("It threw").to_string(),
            (_, value) => value.to_string(),
        };
        return Err(crate::text::first_line(&why)
            .unwrap_or("It threw")
            .to_string());
    }
    let result = &ran["result"];
    let text = match result.get("value") {
        Some(value) => value.to_string(),
        None => {
            let other = result["unserializableValue"].as_str();
            let other = other.or(result["description"].as_str());
            other
                .or(result["type"].as_str())
                .unwrap_or("undefined")
                .to_string()
        }
    };
    if text.chars().count() <= MOST {
        return Ok(text);
    }
    let kept: String = text.chars().take(MOST).collect();
    Ok(format!("{kept}\nThe answer was cut at 20,000 characters."))
}

/// A control scrolled into view: the centre of its first box, and that box, in the page's CSS pixels. A
/// control the page no longer has, as after it moved on, answers so.
pub(crate) async fn place(
    cdp: &Cdp,
    on: Option<&str>,
    n: &str,
    control: &Ref,
) -> Result<((f64, f64), Value), String> {
    let node = json!({ "backendNodeId": control.node });
    let failed = |why| failed(n, control, why);
    // A node of a document the page has left still answers where it was: it must be the page's now.
    object(cdp, control.on(on), control.node)
        .await
        .map_err(failed)?;
    cdp.call("DOM.scrollIntoViewIfNeeded", node, control.on(on))
        .await
        .map_err(failed)?;
    edges(cdp, on, n, control).await
}

/// Why a control can't be placed: the page no longer has it, or it shows nowhere.
fn failed(n: &str, control: &Ref, why: String) -> String {
    let gone = [
        "No node",
        "does not belong",
        "detached",
        "Session with given id",
    ];
    match gone.iter().any(|g| why.contains(g)) {
        true => format!("No {n} on this page now. Read it again."),
        false => format!("{} isn't shown on the page now.", control.named()),
    }
}

/// Where a control is now, as `place` gives it, without bringing it into view.
async fn edges(
    cdp: &Cdp,
    on: Option<&str>,
    n: &str,
    control: &Ref,
) -> Result<((f64, f64), Value), String> {
    let failed = |why| failed(n, control, why);
    let node = json!({ "backendNodeId": control.node });
    let quads = cdp
        .call("DOM.getContentQuads", node, control.on(on))
        .await
        .map_err(failed)?;
    let corners: Vec<f64> = quads["quads"][0]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_f64)
        .collect();
    if corners.len() != 8 {
        return Err(failed(String::new()));
    }
    // A document of a frame from another site gives places in its frame: each frame's place in the one above.
    let (mut x, mut y, mut above) = (0.0, 0.0, on);
    for hop in &control.frames {
        let (left, top) = corner(cdp, above, hop.owner).await.map_err(failed)?;
        (x, y, above) = (x + left, y + top, Some(hop.session.as_str()));
    }
    let xs = [corners[0], corners[2], corners[4], corners[6]].map(|c| c + x);
    let ys = [corners[1], corners[3], corners[5], corners[7]].map(|c| c + y);
    let low = |v: [f64; 4]| v.into_iter().fold(f64::MAX, f64::min);
    let high = |v: [f64; 4]| v.into_iter().fold(f64::MIN, f64::max);
    let centre = (xs.iter().sum::<f64>() / 4.0, ys.iter().sum::<f64>() / 4.0);
    let edges = json!({
        "x": low(xs), "y": low(ys), "width": high(xs) - low(xs), "height": high(ys) - low(ys),
    });
    Ok((centre, edges))
}

/// Where the frame `owner` holds begins in the view of the document on `on`: the top left of the box inside its
/// border and padding.
async fn corner(cdp: &Cdp, on: Option<&str>, owner: i64) -> Result<(f64, f64), String> {
    let owner = json!({ "backendNodeId": owner });
    let model = cdp.call("DOM.getBoxModel", owner, on).await?;
    let content = &model["model"]["content"];
    let at = |i: usize| content[i].as_f64().unwrap_or_default();
    Ok((at(0), at(1)))
}

/// What is on top of a control at `at`, its centre in the page's view: in each document on the way down, the
/// frame from another site that holds the next must be at the place, and at last the control.
async fn covering(
    cdp: &Cdp,
    on: Option<&str>,
    (mut x, mut y): (f64, f64),
    control: &Ref,
) -> Result<Option<String>, String> {
    let mut above = on;
    for hop in &control.frames {
        if let Some(what) = at_place(cdp, above, (x, y), Some(hop.owner)).await? {
            return Ok(Some(what));
        }
        let (left, top) = corner(cdp, above, hop.owner).await?;
        (x, y, above) = (x - left, y - top, Some(hop.session.as_str()));
    }
    at_place(cdp, above, (x, y), Some(control.node)).await
}

/// What is at a place in the view of the document on `on`, as a click there would find it: nothing when it is
/// `target` or inside it. The browser asks for the place in the document, the view's place plus its scroll.
async fn at_place(
    cdp: &Cdp,
    on: Option<&str>,
    (x, y): (f64, f64),
    target: Option<i64>,
) -> Result<Option<String>, String> {
    let metrics = cdp.call("Page.getLayoutMetrics", json!({}), on).await?;
    let view = &metrics["cssVisualViewport"];
    let scroll = |key: &str| view[key].as_f64().unwrap_or_default();
    let place = json!({
        "x": (x + scroll("pageX")).round() as i64, "y": (y + scroll("pageY")).round() as i64,
        "includeUserAgentShadowDOM": false, "ignorePointerEventsNone": true,
    });
    let hit = cdp.call("DOM.getNodeForLocation", place, on).await?;
    let hit = object(cdp, on, hit["backendNodeId"].as_i64().unwrap_or_default()).await?;
    let mut given = Vec::new();
    if let Some(target) = target {
        given.push(json!({ "objectId": object(cdp, on, target).await? }));
    }
    let ask = |given: Vec<Value>| json!({ "objectId": hit, "functionDeclaration": AT, "arguments": given, "returnByValue": true });
    // A target in another frame than what is on top can't be handed to it: it isn't there, so it is covered.
    let said = match cdp.call("Runtime.callFunctionOn", ask(given), on).await {
        Ok(said) => said,
        Err(_) => {
            cdp.call("Runtime.callFunctionOn", ask(Vec::new()), on)
                .await?
        }
    };
    let what = said["result"]["value"].as_str().unwrap_or_default();
    Ok((!what.is_empty()).then(|| what.to_string()))
}

/// The page's own handle on a node, to run a function on.
async fn object(cdp: &Cdp, on: Option<&str>, node: i64) -> Result<String, String> {
    let resolved = cdp
        .call("DOM.resolveNode", json!({ "backendNodeId": node }), on)
        .await?;
    let id = resolved["object"]["objectId"].as_str();
    id.map(String::from)
        .ok_or_else(|| "The page didn't give the control".into())
}

/// The mouse as the person's: a move, then a press and a release, twice for a double click.
async fn press(
    cdp: &Cdp,
    on: Option<&str>,
    (x, y): (f64, f64),
    double: bool,
    right: bool,
) -> Result<(), String> {
    let (button, held) = if right { ("right", 2) } else { ("left", 1) };
    let at = (x, y);
    let moved = mouse("mouseMoved", at, "none", 0, 0);
    cdp.call("Input.dispatchMouseEvent", moved, on).await?;
    for count in 1..=(1 + u8::from(double)) {
        let down = mouse("mousePressed", at, button, held, count);
        cdp.call("Input.dispatchMouseEvent", down, on).await?;
        let up = mouse("mouseReleased", at, button, 0, count);
        cdp.call("Input.dispatchMouseEvent", up, on).await?;
    }
    Ok(())
}

/// The left button pressed at `from`, held while the mouse moves to `to` in steps, and let go there: a page that
/// follows the pointer itself hears each move, and an HTML drag (`draggable`) starts and drops, as checked on Edge.
async fn drag(cdp: &Cdp, on: Option<&str>, from: (f64, f64), to: (f64, f64)) -> Result<(), String> {
    let moved = mouse("mouseMoved", from, "none", 0, 0);
    cdp.call("Input.dispatchMouseEvent", moved, on).await?;
    let down = mouse("mousePressed", from, "left", 1, 1);
    cdp.call("Input.dispatchMouseEvent", down, on).await?;
    for step in 1..=STEPS {
        let part = f64::from(step) / f64::from(STEPS);
        let at = (
            from.0 + (to.0 - from.0) * part,
            from.1 + (to.1 - from.1) * part,
        );
        let moved = mouse("mouseMoved", at, "left", 1, 0);
        cdp.call("Input.dispatchMouseEvent", moved, on).await?;
    }
    let up = mouse("mouseReleased", to, "left", 0, 1);
    cdp.call("Input.dispatchMouseEvent", up, on).await?;
    Ok(())
}

/// A mouse event at a place in the view, with the button it is about and the buttons held.
fn mouse(kind: &str, (x, y): (f64, f64), button: &str, buttons: u8, count: u8) -> Value {
    json!({ "type": kind, "x": x, "y": y, "button": button, "buttons": buttons, "clickCount": count })
}

/// `text` chosen in a choice: `Chose "In Progress" in combobox "State"`. None for a field to type in; an
/// option that isn't there fails with the choices there are, as a read doesn't list a closed select's.
async fn choose(
    cdp: &Cdp,
    on: Option<&str>,
    control: &Ref,
    text: &str,
    watch: &mut Watch,
) -> Result<Option<String>, String> {
    let its = control.on(on);
    let object = object(cdp, its, control.node).await?;
    let ask = json!({
        "objectId": object, "functionDeclaration": CHOOSE, "arguments": [{ "value": text }], "returnByValue": true,
    });
    let said = cdp.call("Runtime.callFunctionOn", ask, its).await?;
    let said = &said["result"]["value"];
    if let Some(choices) = said["choices"].as_array() {
        let choices: Vec<String> = choices
            .iter()
            .map(|c| format!("\"{}\"", c.as_str().unwrap_or_default()))
            .collect();
        let named = control.named();
        return Err(format!(
            "No choice \"{text}\" in {named}. Its choices: {}.",
            choices.join(", ")
        ));
    }
    let Some(chose) = said["chose"].as_str() else {
        return Ok(None);
    };
    // A list of the page's own hears its option clicked, as from the person.
    if let Some(at) = said["at"].as_i64().filter(|at| *at >= 0) {
        let ask = json!({ "objectId": object, "functionDeclaration": OPTION, "arguments": [{ "value": at }] });
        let option = cdp.call("Runtime.callFunctionOn", ask, its).await?;
        let option = json!({ "objectId": option["result"]["objectId"] });
        let node = cdp.call("DOM.describeNode", option, its).await?;
        let option = Ref {
            node: node["node"]["backendNodeId"].as_i64().unwrap_or_default(),
            role: "option".into(),
            name: chose.to_string(),
            frames: control.frames.clone(),
        };
        let (at, _) = place(cdp, on, "option", &option).await?;
        watch.during(press(cdp, on, at, false, false)).await?;
    }
    Ok(Some(format!("Chose \"{chose}\" in {}", control.named())))
}

/// Focused already: what the field holds selected unless `add`, then `text` in its place, as the person's
/// typing, so the page's own `input` handling runs. No text clears it.
async fn fill(
    cdp: &Cdp,
    on: Option<&str>,
    field: &Ref,
    text: &str,
    add: bool,
) -> Result<(), String> {
    let object = object(cdp, field.on(on), field.node).await?;
    let select = json!({ "objectId": object, "functionDeclaration": SELECT, "arguments": [{ "value": add }] });
    cdp.call("Runtime.callFunctionOn", select, field.on(on))
        .await?;
    if !text.is_empty() {
        cdp.call("Input.insertText", json!({ "text": text }), on)
            .await?;
    } else if !add {
        let delete = Key {
            name: "Delete",
            code: 46,
            modifiers: 0,
            said: String::new(),
        };
        press_key(cdp, on, &delete).await?;
    }
    Ok(())
}

/// A key pressed and let go, as the person's; Enter with its text, so a form hears it.
async fn press_key(cdp: &Cdp, on: Option<&str>, key: &Key) -> Result<(), String> {
    let text = if key.name == "Enter" && key.modifiers & 3 == 0 {
        "\r"
    } else {
        ""
    };
    let event = |kind: &str, text: &str| {
        json!({
            "type": kind, "key": key.name, "code": key.name, "modifiers": key.modifiers, "text": text,
            "unmodifiedText": text, "windowsVirtualKeyCode": key.code, "nativeVirtualKeyCode": key.code,
        })
    };
    let down = if text.is_empty() {
        "rawKeyDown"
    } else {
        "keyDown"
    };
    cdp.call("Input.dispatchKeyEvent", event(down, text), on)
        .await?;
    cdp.call("Input.dispatchKeyEvent", event("keyUp", ""), on)
        .await?;
    Ok(())
}
