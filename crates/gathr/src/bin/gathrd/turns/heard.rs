//! What an agent hears as its turn opens, since its last turn there was sent: its chat's lines (0081)
//! and the notes others kept in Memory. Read when the turn is sent, which marks it sent, counted on its
//! trace. A failed read is recorded, and the turn goes without it.

use gathr::event::Event;

use super::{Ids, Task};
use crate::tools::briefing::memory::told;

/// When the agent's previous turn in the chat was sent (`None`: it had none), or why that wasn't read.
type Since = Result<Option<i64>, String>;

impl Task {
    /// Marks the turn sent: when the agent's previous turn in the chat was. `None` for no agent.
    pub(super) async fn sent(&self, ids: &Ids) -> Option<Since> {
        let agent = ids.agent.clone()?;
        let (chat, turn) = (ids.chat.clone(), ids.turn.clone());
        let read = self
            .chats
            .writer
            .call(move |c| gathr::room::sent(c, &chat, &turn, &agent))
            .await;
        Some(match read {
            Some(Ok(since)) => Ok(since),
            failed => Err(format!("{failed:?}")),
        })
    }

    /// The chat's lines the agent hasn't heard as its turn opens: the last of them when `fresh`, else
    /// since its last turn there was sent.
    pub(super) async fn heard(&self, ids: &Ids, since: &Since, fresh: bool) -> Option<String> {
        let agent = ids.agent.clone()?;
        let (chat, turn) = (ids.chat.clone(), ids.turn.clone());
        let since = since.clone().map(|s| s.filter(|_| !fresh));
        let read = match since {
            Ok(since) => {
                let read = move |c: &mut rusqlite::Connection| {
                    gathr::room::catch_up(c, &chat, (&turn, &agent), since)
                };
                self.chats.writer.call(read).await
            }
            Err(why) => Some(Err(gathr::Error::Other(why))),
        };
        let event = Event::point("gathr.room.heard")
            .trace(&ids.trace)
            .chat(&ids.chat)
            .attr("gathr.turn.id", ids.turn.clone())
            .attr("gen_ai.agent.id", ids.agent.clone());
        let heard = match read {
            Some(Ok(heard)) => heard?,
            failed => {
                let why = format!("the chat's lines weren't read: {failed:?}");
                self.record(event.error("sqlite").attr("why", why));
                return None;
            }
        };
        let chars = heard.text.chars().count();
        self.record(
            event
                .ok()
                .attr("lines", heard.lines)
                .attr("chars", chars)
                .attr("cut", heard.cut)
                .attr("fresh", heard.fresh),
        );
        Some(heard.text)
    }

    /// The notes others kept in the agent's places in Memory since its last turn in the chat was sent.
    /// For an engine already running: one started for this turn was briefed with them just now.
    pub(super) async fn told(&self, ids: &Ids, since: &Since) -> Option<String> {
        let (agent, since) = (ids.agent.clone()?, (*since.as_ref().ok()?)?);
        let (chat, data) = (ids.chat.clone(), self.chats.data.path().to_path_buf());
        // A note's time is to the second, so a note kept in the second the turn was sent is told.
        let since = format!("{}Z", &gathr::ids::utc(since)[..19]);
        let read = self
            .chats
            .writer
            .call(move |c| {
                let root = gathr::memory::root(c, &data)?;
                let known = gathr::memory::known(c, &root, &chat, Some(&agent))?;
                let me = gathr::agents::name_of(c, &agent)?;
                let person = gathr::assistant::person_name(c)?;
                Ok::<_, gathr::Error>(told(&known, &since, (&agent, &me), person.as_deref()))
            })
            .await;
        let event = Event::point("gathr.memory.told")
            .trace(&ids.trace)
            .chat(&ids.chat)
            .attr("gathr.turn.id", ids.turn.clone())
            .attr("gen_ai.agent.id", ids.agent.clone());
        match read {
            Some(Ok(told)) => {
                let (text, notes) = told?;
                self.record(event.ok().attr("notes", notes));
                Some(text)
            }
            failed => {
                let why = format!("Memory wasn't read: {failed:?}");
                self.record(event.error("memory").attr("why", why));
                None
            }
        }
    }
}
