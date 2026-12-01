//! A page as lines an agent acts on (`browser_read`): each control with a ref, `button "Save" [e12]`,
//! headings as `## Orders desk`, and the page's other words between them, in the page's order. Read
//! from the accessibility tree, which holds open shadow roots but not frames: each same-origin frame is
//! read on its own and put in at its frame's place. A frame from another site isn't read.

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

/// A control a read gave a ref: its node (`backendDOMNodeId`), its role and its name, for acting on it.
#[derive(Clone)]
pub(crate) struct Ref {
    pub node: i64,
    pub role: String,
    pub name: String,
}

impl Ref {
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

/// The page on `session` under `head`, its first line, and each ref's control, the first ref's at 0.
pub(crate) async fn read(
    cdp: &Cdp,
    session: &str,
    head: String,
    asked: &Asked,
) -> Result<(String, Vec<Ref>), String> {
    let on = Some(session);
    let main = cdp
        .call("Accessibility.getFullAXTree", json!({}), on)
        .await?;
    let tree = cdp.call("Page.getFrameTree", json!({}), on).await?;
    let mut frames = Vec::new();
    children(&tree["frameTree"], &mut frames);
    // Each frame's tree by the node of the element that holds it.
    let mut held = HashMap::new();
    for frame in frames {
        let id = json!({ "frameId": frame });
        let owner = cdp.call("DOM.getFrameOwner", id.clone(), on).await;
        let nodes = cdp.call("Accessibility.getFullAXTree", id, on).await;
        if let (Ok(owner), Ok(nodes)) = (owner, nodes)
            && let Some(owner) = owner["backendNodeId"].as_i64()
        {
            held.insert(owner, nodes["nodes"].clone());
        }
    }
    let (lines, refs) = walk(&main["nodes"], &held);
    Ok((shown(head, &lines, asked), refs))
}

/// The ids of every frame under `tree`, its own not among them.
fn children(tree: &Value, ids: &mut Vec<String>) {
    for child in tree["childFrames"].as_array().into_iter().flatten() {
        if let Some(id) = child["frame"]["id"].as_str() {
            ids.push(id.to_string());
        }
        children(child, ids);
    }
}

/// The page's lines in its order, and each control.
fn walk(main: &Value, held: &HashMap<i64, Value>) -> (Vec<Line>, Vec<Ref>) {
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
    let mut trees = vec![tree(main)];
    let (mut lines, mut refs) = (Vec::new(), Vec::new());
    // Depth first, with a stack of its own: a page nested deep must not run out of the task's.
    let mut stack: Vec<(usize, String)> = root(main).map(|r| (0, r)).into_iter().collect();
    while let Some((at, id)) = stack.pop() {
        let Some(node) = trees[at].get(&id).cloned() else {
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
        let frame = node["backendDOMNodeId"].as_i64().and_then(|n| held.get(&n));
        if let (false, "Iframe", Some(nodes)) = (ignored, role, frame) {
            if let Some(top) = root(nodes) {
                trees.push(tree(nodes));
                stack.push((trees.len() - 1, top));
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
