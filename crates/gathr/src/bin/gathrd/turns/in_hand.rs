//! What the agent had in hand before an engine compacted its conversation (`gathr::in_hand`), sent
//! with the restored opening after `heard`, counted on its trace. A failed read is recorded, and the
//! turn goes without it.

use gathr::event::Event;

use super::{Ids, Task};

/// The most files given as changed against the main line.
const CHANGED: usize = 20;

impl Task {
    pub(super) async fn in_hand(&self, ids: &Ids) -> Option<String> {
        let (agent, cwd) = (ids.agent.clone()?, self.cwd.clone()?);
        let event = Event::point("gathr.context.in_hand")
            .trace(&ids.trace)
            .chat(&ids.chat)
            .attr("gathr.turn.id", ids.turn.clone())
            .attr("gen_ai.agent.id", agent.clone());
        let read = self.read_in_hand(ids, agent, cwd).await;
        let (said, changed, looked, waits) = match read {
            Ok(read) => read,
            Err(why) => {
                self.record(event.error("in_hand").attr("why", why));
                return None;
            }
        };
        let chars = said.as_ref().map_or(0, |s| s.chars().count());
        let event = event.ok().attr("chars", chars);
        let event = event.attr("changed", changed).attr("looked", looked);
        self.record(event.attr("waits", waits));
        said
    }

    /// The part, and how many files it gives as changed and as looked at, and how many open waits.
    async fn read_in_hand(
        &self,
        ids: &Ids,
        agent: String,
        cwd: std::path::PathBuf,
    ) -> Result<(Option<String>, usize, usize, usize), String> {
        let (chat, data) = (ids.chat.clone(), self.chats.data.path().to_path_buf());
        let read = self
            .chats
            .writer
            .call(move |c| {
                let steps = gathr::in_hand::steps(c, &chat, &agent)?;
                let waits = gathr::waits::lines(&gathr::waits::mine(c, &chat, &agent)?);
                let project = gathr::files::tree(c, &data, &chat)?.project.map(|p| p.path);
                Ok::<_, gathr::Error>((steps, waits, project))
            })
            .await;
        let (steps, waits, project) = match read {
            Some(Ok(read)) => read,
            failed => return Err(format!("the steps weren't read: {failed:?}")),
        };
        let own = Some(gathr::folders::real(&cwd)).filter(|c| c.join(".git").exists());
        let looked = tokio::task::spawn_blocking(move || {
            let is_file = |p: &std::path::Path| p.is_file();
            gathr::in_hand::looked(&steps, &cwd, is_file, gathr::in_hand::top)
        })
        .await
        .map_err(|e| format!("the files weren't looked at: {e}"))?;
        // What its own checkout has that the main line hasn't, as the window's Changes tab reads it.
        let changed = match &own {
            Some(own) => {
                let project = project.as_deref().unwrap_or(own);
                let change = gathr::changes::list(project, own, CHANGED).await;
                change
                    .map_err(|e| format!("its change wasn't read: {e}"))?
                    .files
            }
            None => Vec::new(),
        };
        let changed: Vec<_> = changed.into_iter().map(|f| f.path).collect();
        let said = gathr::in_hand::told(&waits, &changed.join(", "), &looked);
        Ok((said, changed.len(), looked.len(), waits.len()))
    }
}
