//! A page as lines an agent acts on (`browser_read`): each control with a ref, `button "Save" [e12]`,
//! headings as `## Orders desk`, and the page's other words between them, in the page's order. Read
//! from the accessibility tree, which holds open shadow roots but not frames: each frame is read on its own
//! and put in at its frame's place, one from another site on its own session (`Hop`).

use std::collections::HashMap;

use serde_json::{Value, json};

use super::cdp::Cdp;

/// What a read gives at most; past it, one line says how many lines were left out.
const MOST: usize = 40_000;
/// A control's name or value at most, as a link around a whole card is named by all its words.
const NAME: usize = 200;
const CONTROLS: &[&str] = &[
    "button",
    "link",
    "textbox",
    "searchbox",
    "combobox",
    "checkbox",
    "radio",
    "slider",
    "spinbutton",
    "switch",
    "tab",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "listbox",
    "option",
    "treeitem",
];
/// Controls that hold controls of their own: a list's options, a tree item's items, a menu item's menu.
const HOLDERS: &[&str] = &["listbox", "treeitem", "menuitem"];

/// What was asked of a read: only the lines holding every word of `find`, case ignored; with `text`,
/// the words alone, without the controls' roles and refs.
pub(crate) struct Asked {
    pub find: Option<String>,
    pub text: bool,
}

/// A control a read gave a ref: its node (`backendDOMNodeId`), its role and its name, and the frames from other
/// sites it is in, for acting on it.
#[derive(Clone)]
pub(crate) struct Ref {
    pub node: i64,
    pub role: String,
    pub name: String,
    pub frames: Vec<Hop>,
}

/// A frame from another site, which the browser runs as a target of its own: the element that holds it, in the
/// document above, and the frame's session.
#[derive(Clone)]
pub(crate) struct Hop {
    pub owner: i64,
    pub session: String,
}

/// Each frame from another site by its frame's id: its session, and the session of the document it is in.
pub(crate) type Frames = HashMap<String, (String, String)>;

/// How many frames from other sites deep a read goes.
const DEEP: usize = 4;

impl Ref {
    /// The session the control's document is on: its frame's, else the page's `on`.
    pub fn on<'a>(&'a self, on: Option<&'a str>) -> Option<&'a str> {
        self.frames.last().map(|h| h.session.as_str()).or(on)
    }

    /// `button "Save"`, or the role alone for a control with no name.
    pub fn named(&self) -> String {
        match self.name.is_empty() {
            true => self.role.clone(),
            false => format!(
                "{} \"{}\"",
                self.role,
                crate::text::cut(&self.name, NAME, false)
            ),
        }
    }
}

enum Line {
    Words(String),
    Heading(String),
    /// The control's line, and its name.
    Control(String, String),
}

/// A document's accessibility tree, the session it is read on, and the frames from other sites on the way to it.
struct Tree {
    nodes: Value,
    on: String,
    frames: Vec<Hop>,
}

/// The page on `session` under `head`, its first line, and each ref's control, the first ref's at 0.
pub(crate) async fn read(
    cdp: &Cdp,
    session: &str,
    head: String,
    asked: &Asked,
    sessions: &Frames,
) -> Result<(String, Vec<Ref>), String> {
    let mut trees: Vec<Tree> = Vec::new();
    // Each frame's tree by the session and node of the element that holds it.
    let mut held = HashMap::new();
    // A session's own document, or a frame's of the same site by its id; and what holds it.
    let mut todo = vec![(session.to_string(), Vec::new(), None, None)];
    while let Some((on, frames, frame, holder)) = todo.pop() {
        let id = frame
            .as_ref()
            .map_or(json!({}), |f| json!({ "frameId": f }));
        let nodes = match cdp.call("Accessibility.getFullAXTree", id, Some(&on)).await {
            Ok(nodes) => nodes["nodes"].clone(),
            Err(why) if trees.is_empty() => return Err(why),
            Err(_) => continue,
        };
        if let Some(holder) = holder {
            held.insert(holder, trees.len());
        }
        let tree = Tree {
            nodes,
            on: on.clone(),
            frames: frames.clone(),
        };
        trees.push(tree);
        // A session's frames: those of its site from its frame tree, those from another site on their own.
        if frame.is_some() {
            continue;
        }
        let tree = cdp.call("Page.getFrameTree", json!({}), Some(&on)).await;
        let mut ids = Vec::new();
        children(&tree.unwrap_or_default()["frameTree"], &mut ids);
        let mut ids: Vec<_> = ids.into_iter().map(|id| (id, None)).collect();
        if frames.len() < DEEP {
            let other = sessions.iter().filter(|(_, (_, above))| *above == on);
            ids.extend(other.map(|(id, (own, _))| (id.clone(), Some(own.clone()))));
        }
        for (id, own) in ids {
            let owner = cdp.call("DOM.getFrameOwner", json!({ "frameId": id }), Some(&on));
            let Some(owner) = owner.await.ok().and_then(|o| o["backendNodeId"].as_i64()) else {
                continue;
            };
            let holder = Some((on.clone(), owner));
            match own {
                Some(own) => {
                    let mut deeper = frames.clone();
                    deeper.push(Hop {
                        owner,
                        session: own.clone(),
                    });
                    todo.push((own, deeper, None, holder));
                }
                None => todo.push((on.clone(), frames.clone(), Some(id), holder)),
            }
        }
    }
    let (lines, refs) = walk(&trees, &held);
    Ok((shown(head, &lines, asked), refs))
}

/// The ids of every frame under `tree`, its own not among them: a frame from another site isn't among them.
fn children(tree: &Value, ids: &mut Vec<String>) {
    for child in tree["childFrames"].as_array().into_iter().flatten() {
        if let Some(id) = child["frame"]["id"].as_str() {
            ids.push(id.to_string());
        }
        children(child, ids);
    }
}

/// The page's lines in its order, and each control.
fn walk(trees: &[Tree], held: &HashMap<(String, i64), usize>) -> (Vec<Line>, Vec<Ref>) {
    let tree = |nodes: &Value| -> HashMap<String, Value> {
        let all = nodes.as_array().into_iter().flatten();
        all.filter_map(|n| Some((n["nodeId"].as_str()?.to_string(), n.clone())))
            .collect()
    };
    let root = |nodes: &Value| {
        let all = nodes.as_array().into_iter().flatten();
        let mut roots = all.filter(|n| n.get("parentId").is_none());
        roots
            .next()
            .and_then(|n| n["nodeId"].as_str())
            .map(String::from)
    };
    let nodes: Vec<_> = trees.iter().map(|t| tree(&t.nodes)).collect();
    let (mut lines, mut refs) = (Vec::new(), Vec::new());
    // Depth first, with a stack of its own: a page nested deep must not run out of the task's.
    let first = trees.first().and_then(|t| root(&t.nodes));
    let mut stack: Vec<(usize, String)> = first.map(|r| (0, r)).into_iter().collect();
    while let Some((at, id)) = stack.pop() {
        let Some(node) = nodes[at].get(&id) else {
            continue;
        };
        let role = node["role"]["value"].as_str().unwrap_or_default();
        let name = plain(node["name"]["value"].as_str().unwrap_or_default());
        let ignored = node["ignored"].as_bool().unwrap_or(false);
        if !ignored && CONTROLS.contains(&role) {
            refs.push(Ref {
                node: node["backendDOMNodeId"].as_i64().unwrap_or_default(),
                role: role.to_string(),
                name: name.clone(),
                frames: trees[at].frames.clone(),
            });
            // A label just before its control names it too: said once, by the control.
            if matches!(lines.last(), Some(Line::Words(w)) if *w == name) {
                lines.pop();
            }
            lines.push(Line::Control(control(role, &name, &node, refs.len()), name));
            if HOLDERS.contains(&role) {
                let kids = node["childIds"].as_array().into_iter().flatten().rev();
                stack.extend(kids.filter_map(|k| Some((at, k.as_str()?.to_string()))));
            }
            continue;
        }
        if !ignored && role == "heading" {
            if !name.is_empty() {
                lines.push(Line::Heading(name));
            }
            continue;
        }
        if !ignored && role == "StaticText" {
            // A holder's own words come right after it, and it has said them as its name.
            let said = matches!(lines.last(), Some(Line::Control(_, n)) if *n == name);
            if !name.is_empty() && !said {
                lines.push(Line::Words(name));
            }
            continue;
        }
        let owner = node["backendDOMNodeId"].as_i64();
        let frame = owner.and_then(|n| held.get(&(trees[at].on.clone(), n)));
        if let (false, "Iframe", Some(&frame)) = (ignored, role, frame) {
            if let Some(top) = root(&trees[frame].nodes) {
                stack.push((frame, top));
            }
            continue;
        }
        let kids = node["childIds"].as_array().into_iter().flatten().rev();
        stack.extend(kids.filter_map(|k| Some((at, k.as_str()?.to_string()))));
    }
    (lines, refs)
}

/// `textbox "Short description" = "Export fails" [e13]`, a box's tick as `checked`.
fn control(role: &str, name: &str, node: &Value, n: usize) -> String {
    let mut line = format!("{role} \"{}\"", crate::text::cut(name, NAME, false));
    let value = match &node["value"]["value"] {
        Value::String(s) => plain(s),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    };
    if !value.is_empty() {
        line.push_str(&format!(" = \"{}\"", crate::text::cut(&value, NAME, false)));
    }
    let properties = node["properties"].as_array().into_iter().flatten();
    let checked = properties
        .filter(|p| p["name"] == "checked")
        .find_map(|p| p["value"]["value"].as_str().map(String::from));
    match checked.as_deref() {
        Some("true") => line.push_str(" checked"),
        Some("mixed") => line.push_str(" partly checked"),
        _ => {}
    }
    format!("{line} [e{n}]")
}

/// Its words on one line, the space between them one space.
fn plain(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The lines as the agent gets them: `head` first, only those `find` names, cut at `MOST`.
fn shown(head: String, lines: &[Line], asked: &Asked) -> String {
    let words: Vec<String> = asked
        .find
        .iter()
        .flat_map(|f| f.split_whitespace())
        .map(str::to_lowercase)
        .collect();
    let kept = lines.iter().filter_map(|line| {
        let said = match (line, asked.text) {
            (Line::Words(w), _) => w.clone(),
            (Line::Heading(h), true) => h.clone(),
            (Line::Heading(h), false) => format!("## {h}"),
            (Line::Control(_, name), true) => name.clone(),
            (Line::Control(line, _), false) => line.clone(),
        };
        let lower = said.to_lowercase();
        let found = words.iter().all(|w| lower.contains(w.as_str()));
        (found && !said.is_empty()).then_some(said)
    });
    let kept: Vec<String> = kept.collect();
    let mut out = head;
    let mut size = out.chars().count();
    for (n, line) in kept.iter().enumerate() {
        size += line.chars().count() + 1;
        if size > MOST {
            let left = kept.len() - n;
            out.push_str(&format!(
                "\n{left} more lines left out. Narrow it with find."
            ));
            break;
        }
        out.push('\n');
        out.push_str(line);
    }
    out
}
