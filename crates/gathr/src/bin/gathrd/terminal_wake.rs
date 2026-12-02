//! The turn an agent gets when a command it ran in a terminal ends by itself (`gathr::terminal`): one turn in that
//! chat, with Gathr's words saying which terminal, how it ended and its last lines, queued as a turn Gathr starts does
//! (`Chats::start`), so it waits behind a turn the agent is running. A stopped command and the person's terminals
//! wake nobody. One an update or a restart ended is named in its agent's carry-on instead (`gathr::carry`).

use std::sync::Arc;

use gathr::event::Event;
use gathr::store::Start;
use gathr::terminal::Ended;
use gathr::words::Opened;
use tokio::sync::broadcast::{Receiver, error::RecvError};

use crate::chats::Chats;

/// Wakes each agent whose command ends by itself, while the service runs. `ends` is taken before any terminal starts.
pub async fn every(chats: Arc<Chats>, mut ends: Receiver<Ended>) {
    loop {
        let ended = match ends.recv().await {
            Ok(ended) => ended,
            Err(RecvError::Lagged(missed)) => {
                let event = Event::point("gathr.terminal.wake")
                    .trace(&gathr::ids::trace_id())
                    .error("lagged")
                    .attr("missed", missed);
                chats.writer.record(event);
                continue;
            }
            Err(RecvError::Closed) => return,
        };
        let Some(agent) = ended.info.agent.clone() else {
            continue;
        };
        let (chat, text) = (ended.info.chat.clone(), ended.words());
        let queued = chats
            .writer
            .call(move |c| {
                let tx = c.transaction()?;
                gathr::archive::refuse_archived(&tx, &chat)?;
                let start = Start::queue(&tx, (&chat, &agent), None, Opened::Terminal, text)?;
                Event::point("gathr.turn.terminal")
                    .trace(&start.trace)
                    .chat(&chat)
                    .ok()
                    .attr("gathr.turn.id", start.turn.as_str())
                    .attr("gen_ai.agent.id", agent.as_str())
                    .insert(&tx)?;
                tx.commit()?;
                Ok::<_, gathr::Error>(start)
            })
            .await;
        match queued {
            Some(Ok(start)) => chats.start(vec![start]),
            // An archived chat's terminals are stopped: one archived as its command ended wakes nobody.
            Some(Err(gathr::Error::Refused(_))) | None => {}
            Some(Err(e)) => {
                let event = Event::point("gathr.terminal.wake")
                    .trace(&gathr::ids::trace_id())
                    .chat(&ended.info.chat)
                    .error("sqlite")
                    .attr("why", e.to_string());
                chats.writer.record(event);
            }
        }
    }
}
