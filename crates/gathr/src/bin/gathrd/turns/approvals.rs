//! The questions a turn asks the person and their answers (0029). A push or check Gathr itself asks
//! about is in `pushes.rs`.

use gathr::event::Event;
use serde_json::{Value, json};

use super::{Running, Task};

/// What becomes of an engine's ask (`Task::site`).
pub(super) enum Site {
    /// Answered Allow already: an earlier Allow covers its site, or it has none.
    Answered,
    /// It goes to the person, with the site a browser step is on.
    Ask(Option<String>),
}

impl Running {
    /// Whether an approval of it waits for the person. A service action whose caller gave up has
    /// no one to answer.
    pub(super) fn asks(&self) -> bool {
        self.approvals.keys().any(|request_id| {
            let service = self.service_approvals.get(request_id);
            service.is_none_or(|(_, reply)| !reply.is_closed())
        })
    }
}

impl Task {
    pub(super) async fn approve(&mut self, chat: &str, request_id: &str, allow: bool) -> bool {
        let Some(turn) = self.turn.as_mut().filter(|t| t.ids.chat == chat) else {
            return false;
        };
        let Some((tool, input, _, site)) = turn.approvals.remove(request_id) else {
            return false;
        };
        // It waited on the person until now: that was no silence of its own (0052).
        turn.progress_at = std::time::Instant::now();
        if let Some((kind, reply)) = turn.service_approvals.remove(request_id) {
            return self.answer_service(kind, request_id, allow, reply);
        }
        if allow && gathr::approvals::runs_push(&tool, &input) {
            turn.push_allowed = true;
        }
        let turn = turn.ids.turn.clone();
        if allow {
            self.cover(&tool, &input, site).await;
        }
        let Some(answer) = self.driver.approval(request_id, allow, &input) else {
            return false;
        };
        self.write(&answer, Some(&turn)).await.is_ok()
    }

    /// An Allow of a write Gathr asked about because it's outside the agent's folders covers its
    /// folder for the rest of the chat (`Chats::cover`), worked out again from the tool's own input;
    /// one of a browser step covers the site it was asked on.
    async fn cover(&self, tool: &str, input: &Value, site: Option<String>) {
        let Some(caller) = self.caller() else {
            return;
        };
        if let Some(site) = site {
            let site = gathr::approvals::Cover::Site(site);
            return self.chats.cover(caller.agent, caller.chat, site);
        }
        let (folders, data) = (&caller.folders, self.chats.data.path());
        // Only a file tool's write is covered.
        let Some(path) = gathr::approvals::written(tool, input, folders) else {
            return;
        };
        let asked =
            gathr::approvals::ask(tool, input, folders, None, data, caller.from_before).await;
        let cover = (asked == Some(gathr::approvals::OUTSIDE)).then_some(path);
        if let Some(cover) = cover.and_then(|p| gathr::approvals::cover(&p)) {
            self.chats.cover(caller.agent, caller.chat, cover);
        }
    }

    /// The engine's own caller of Gathr's tools: its agent and chat.
    fn caller(&self) -> Option<crate::tools::Caller> {
        let pass = self.pass.as_ref()?;
        self.chats.passes.caller(&pass.token)
    }

    /// An ask about one of Gathr's browser tools that ask, on the site its step is on: answered Allow
    /// at once, with no card, on a page with no site or on a site an earlier Allow covers for the
    /// agent in the chat (`Chats::cover`); else it goes to the person with the site. The engine
    /// still decides when to ask. Any other ask goes to the person as it is.
    pub(super) async fn site(&mut self, request_id: &str, tool: &str, input: &Value) -> Site {
        let (Some(step), Some(caller)) = (gathr::browser::asked(tool, input), self.caller()) else {
            return Site::Ask(None);
        };
        let agent = caller.agent.as_deref();
        let site = match step {
            gathr::browser::Step::At(site) => site,
            gathr::browser::Step::Page(page) => {
                let browser = &self.chats.browser;
                let address = browser.address_of(agent.unwrap_or_default(), &caller.chat, page);
                address.await.and_then(|a| gathr::browser::site(&a))
            }
        };
        let covered = site
            .as_deref()
            .is_none_or(|s| self.chats.covers_site(agent, &caller.chat, s));
        let Some(ids) = self
            .turn
            .as_ref()
            .map(|t| t.ids.clone())
            .filter(|_| covered)
        else {
            return Site::Ask(site);
        };
        let event = Event::point("gathr.approvals.covered")
            .trace(&ids.trace)
            .chat(&ids.chat)
            .ok()
            .attr("gen_ai.tool.name", tool.to_string())
            .attr("gen_ai.agent.id", caller.agent.clone());
        // Nothing of the page: only whether it had a site at all.
        self.record(event.attr("blank", site.is_none()));
        if let Some(answer) = self.driver.approval(request_id, true, input) {
            let _ = self.write(&answer, Some(&ids.turn)).await;
        }
        Site::Answered
    }

    /// The chat's questions still open, as the live socket sent them, for a window that opens
    /// the chat later.
    pub(super) fn open_approvals(&self, chat: &str) -> Vec<Value> {
        let Some(turn) = self.turn.as_ref().filter(|t| t.ids.chat == chat) else {
            return Vec::new();
        };
        // A service action whose caller gave up has no one to answer.
        let open = turn.approvals.iter().filter(|(request_id, _)| {
            let push = turn.service_approvals.get(*request_id);
            push.is_none_or(|(_, reply)| !reply.is_closed())
        });
        let open = open.map(|(request_id, (tool, input, why, site))| {
            json!({ "turn": turn.ids.turn, "request_id": request_id, "tool": tool, "input": input,
                "by": self.asked_by(why.as_deref()), "mode": self.mode_note(), "why": why,
                "site": site, "agent": turn.ids.agent })
        });
        open.collect()
    }

    /// Tells the chat list after an approval of the turn under way was answered.
    pub(super) async fn approvals_changed(&self) {
        if let Some(ids) = self.turn.as_ref().map(|t| t.ids.clone()) {
            self.chat_state(&ids).await;
        }
    }

    /// Who asks: Gathr, for its own asks, else the engine.
    pub(super) fn asked_by(&self, why: Option<&str>) -> &str {
        match why.is_some_and(|w| w.starts_with(gathr::approvals::GATHR_ASKS)) {
            true => "Gathr",
            false => self.engine_label(),
        }
    }

    /// The engine's approvals and the agent's, while they differ: `{running, set}`.
    pub(super) fn mode_note(&self) -> Value {
        match (self.running_as, self.assigned.as_ref()) {
            (Some(running), Some(a)) if running != a.approvals => {
                json!({ "running": running.as_str(), "set": a.approvals.as_str() })
            }
            _ => Value::Null,
        }
    }
}
