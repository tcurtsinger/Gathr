//! A page laid out at the size an agent set, and light or dark (`browser_size`), to check how it looks on a phone, a
//! tablet or a desktop. It lasts while an agent has control of the page: when control ends (the turn ends, the
//! person's Stop) the page is back at the tab's size and its own light or dark. Another agent that takes the page
//! keeps the size it finds; a page that closes, or a browser that stops, takes its size with it.

use serde_json::{Value, json};

use super::agents::{By, NAME_ONE, Reply, line, missing};
use super::{Actor, Size};

/// What an agent asked: back at the tab's size and the page's own light or dark, or a size and light or dark (each
/// kept as it was when not given).
pub enum Sizing {
    Fit,
    Set(Option<(u32, u32)>, Option<bool>),
}

/// A page's set size in CSS pixels and light or dark (true), each while set.
#[derive(Clone, Copy, Default, PartialEq)]
pub(crate) struct Set {
    size: Option<(u32, u32)>,
    dark: Option<bool>,
}

impl Actor {
    /// The size the page is laid out at while an agent's is set: the agent's, at the tab's device scale.
    pub(super) fn set_size(&self, id: &str) -> Option<Size> {
        let (width, height) = self.agents.sizes.get(id)?.size?;
        let ratio = self.size().ratio;
        Some(Size {
            width,
            height,
            ratio,
        })
    }

    /// Sets the page's size and light or dark, or puts both back: the page's line, then its size now.
    pub(super) fn size_for(&mut self, by: By, page: Option<String>, sizing: Sizing, reply: Reply) {
        let Some(id) = self.named(&by, page) else {
            return reply.send(Err(NAME_ONE.into()));
        };
        let (Some(cdp), Some(page)) = (self.cdp(), self.page(&id)) else {
            return reply.send(Err(missing(&id)));
        };
        let (session, head) = (page.session.clone(), line(&page.id, &page.url, &page.title));
        let was = self.agents.sizes.remove(&id).unwrap_or_default();
        let set = match sizing {
            Sizing::Fit => Set::default(),
            Sizing::Set(size, dark) => Set {
                size: size.or(was.size),
                dark: dark.or(was.dark),
            },
        };
        if set.dark != was.dark {
            cdp.send(
                "Emulation.setEmulatedMedia",
                media(set.dark),
                Some(&session),
            );
        }
        if set != Set::default() {
            self.agents.sizes.insert(id.clone(), set);
        }
        if set.size.is_some() || was.size.is_some() {
            let size = self.set_size(&id).unwrap_or_else(|| self.size());
            self.lay_out(&id, size);
        }
        self.take(&by, &id);
        let size = self.page(&id).map_or_else(|| self.size(), |p| p.size);
        let shade = match set.dark {
            Some(true) => ", dark",
            Some(false) => ", light",
            None => "",
        };
        let said = format!("{head}\nSize {} by {}{shade}.", size.width, size.height);
        reply.send(Ok(said));
    }

    /// Each page whose agent's control ended is back at the tab's size and its own light or dark.
    pub(super) fn unset(&mut self) {
        let ended: Vec<String> = (self.agents.sizes.keys())
            .filter(|id| self.agents.of(id).is_null())
            .cloned()
            .collect();
        for id in ended {
            let Some(set) = self.agents.sizes.remove(&id) else {
                continue;
            };
            let session = self.page(&id).map(|p| p.session.clone());
            if let (Some(cdp), Some(session), Some(_)) = (self.cdp(), session, set.dark) {
                cdp.send("Emulation.setEmulatedMedia", media(None), Some(&session));
            }
            if set.size.is_some() {
                let tab = self.size();
                self.lay_out(&id, tab);
            }
        }
    }
}

/// What the page's CSS sees for `prefers-color-scheme`: dark, light, or, with none, what it saw before any was set.
fn media(dark: Option<bool>) -> Value {
    let features = match dark {
        Some(dark) => {
            let value = if dark { "dark" } else { "light" };
            json!([{ "name": "prefers-color-scheme", "value": value }])
        }
        None => json!([]),
    };
    json!({ "media": "", "features": features })
}
