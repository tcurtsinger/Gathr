//! A file into a page. Every page's file chooser is caught (`Page.setInterceptFileChooserDialog`). One the person's own
//! click opened is told to the window whose click it was, which opens the computer's own file dialog and sends back the
//! paths chosen. An agent's `browser_attach` sets files from the chat's folders (the tool checks them) on a file field,
//! or clicks the control that opens the chooser and gives the chooser the files: a chooser an agent's act opened is that
//! act's, and no window is told of it.

use std::path::Path;
use std::time::Duration;

use serde_json::{Value, json};

use super::{Agents, Hand};
use crate::browser::act::{self, Acted, Seen, Spot, Watch};
use crate::browser::cdp::Cdp;
use crate::browser::pages::{Actor, Out};
use crate::browser::read::Ref;

/// How long a control an agent clicks to attach a file has to open the page's file chooser.
const CHOOSER: Duration = Duration::from_secs(2);

impl Agents {
    /// An agent's act in the page is under way.
    fn acting(&mut self, page: &str) -> bool {
        self.loads.retain(|l| !l.to.is_closed());
        self.loads.iter().any(|l| l.follows && l.page == page)
    }
}

impl Actor {
    /// The page's file chooser opened: an agent's act under way there gets it, else the window that acted last, the
    /// one whose click it was, is told, with whether it takes several files. A chooser no file field opened (a page's
    /// own `showOpenFilePicker`) has no field to give files to, and is left.
    pub(in crate::browser) fn chooser(&mut self, page: &str, params: &Value) {
        let Some(node) = params["backendNodeId"].as_i64() else {
            return;
        };
        let several = params["mode"] == "selectMultiple";
        if self.agents.acting(page) {
            return self.agents.tell(page, || Seen::Chose(node, several));
        }
        let Some(window) = self.sizer else {
            return;
        };
        let said = json!({ "type": "choose", "page": page, "node": node, "several": several });
        let _ = self.out.send(Out::To(window, said.to_string().into()));
    }

    /// The files the person chose in the computer's file dialog, given to the field that asked. A cancel sends
    /// nothing, and the page carries on.
    pub(in crate::browser) fn chosen(&self, m: &Value) {
        let page = m["page"].as_str().and_then(|id| self.page(id));
        let files: Vec<&str> = m["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .collect();
        let (Some(cdp), Some(page), Some(node)) = (self.cdp(), page, m["node"].as_i64()) else {
            return;
        };
        if !files.is_empty() {
            let set = json!({ "files": files, "backendNodeId": node });
            cdp.send("DOM.setFileInputFiles", set, Some(&page.session));
        }
    }
}

/// Gives `files` to `control`: set on it when it is a file field, else it is clicked as a click is and the chooser it
/// opens is given them. `Attached price-list.pdf to button "Choose file".`
pub(super) async fn attach(
    cdp: &Cdp,
    on: Option<&str>,
    (n, control): &(String, Ref),
    files: &[String],
    (ring, watch): (&(dyn Fn(Value) + Sync), &mut Watch),
) -> Result<Acted, String> {
    // A file field is set on its own document's session, a frame from another site's included; a chooser a click
    // opened is the page's.
    let (node, several, its) = match field(cdp, control.on(on), n, control.node).await? {
        Some(several) => {
            let (_, edges) = act::place(cdp, on, n, control).await?;
            ring(edges);
            (control.node, several, control.on(on))
        }
        None => {
            let spot = Spot::Ref(n.clone(), control.clone());
            let clicked = act::click(cdp, on, &spot, &Hand::Click, (ring, watch)).await?;
            if clicked.asking {
                return Ok(clicked);
            }
            let chooser = watch.chooser(CHOOSER).await;
            let none = || {
                format!(
                    "{} opened no file chooser. Nothing was attached.",
                    control.named()
                )
            };
            let (node, several) = chooser.ok_or_else(none)?;
            (node, several, on)
        }
    };
    if files.len() > 1 && !several {
        return Err(format!(
            "{} takes one file. Nothing was attached.",
            control.named()
        ));
    }
    let set = json!({ "files": files, "backendNodeId": node });
    cdp.call("DOM.setFileInputFiles", set, its).await?;
    let names: Vec<String> = files
        .iter()
        .map(|f| {
            Path::new(f)
                .file_name()
                .map_or(f.clone(), |n| n.to_string_lossy().into())
        })
        .collect();
    let said = format!("Attached {} to {}.", names.join(", "), control.named());
    Ok(Acted {
        said,
        asking: false,
    })
}

/// Whether the control is a file field (`input type=file`), and if so whether it takes several files.
async fn field(cdp: &Cdp, on: Option<&str>, n: &str, node: i64) -> Result<Option<bool>, String> {
    let described = cdp
        .call("DOM.describeNode", json!({ "backendNodeId": node }), on)
        .await
        .map_err(|_| format!("No {n} on this page now. Read it again."))?;
    let node = &described["node"];
    let attributes: Vec<&str> = node["attributes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    let has = |name: &str| {
        let pair = attributes
            .chunks(2)
            .find(|a| a[0].eq_ignore_ascii_case(name));
        pair.map(|a| a.get(1).copied().unwrap_or_default())
    };
    let file =
        node["nodeName"] == "INPUT" && has("type").is_some_and(|t| t.eq_ignore_ascii_case("file"));
    Ok(file.then(|| has("multiple").is_some()))
}
