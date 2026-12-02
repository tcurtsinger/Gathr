//! What the agent had in hand before an engine compacted its conversation (`gathr::in_hand`), sent
//! with the restored opening after `heard`, counted on its trace. A failed read is recorded, and the
//! turn goes without it.

use gathr::event::Event;
use rusqlite::OptionalExtension;

use super::{Ids, Task};

/// About this many characters of what the agent changed against the main line.
const CHANGED: usize = 1_200;

impl Task {
    pub(super) async fn in_hand(&self, ids: &Ids) -> Option<String> {
        let (agent, cwd) = (ids.agent.clone()?, self.cwd.clone()?);
        let event = Event::point("gathr.context.in_hand")
            .trace(&ids.trace)
            .chat(&ids.chat)
            .attr("gathr.turn.id", ids.turn.clone())
            .attr("gen_ai.agent.id", agent.clone());
        let read = self.read_in_hand(ids, agent, cwd).await;
        let (said, changed, looked) = match read {
            Ok(read) => read,
            Err(why) => {
                self.record(event.error("in_hand").attr("why", why));
                return None;
            }
        };
        let chars = said.as_ref().map_or(0, |s| s.chars().count());
        let event = event.ok().attr("chars", chars);
        self.record(event.attr("changed", changed).attr("looked", looked));
        said
    }

    /// The part, and how many files it gives as changed and as looked at.
    async fn read_in_hand(
        &self,
        ids: &Ids,
        agent: String,
        cwd: std::path::PathBuf,
    ) -> Result<(Option<String>, usize, usize), String> {
        let (chat, data) = (ids.chat.clone(), self.chats.data.path().to_path_buf());
        let read = self
            .chats
            .writer
            .call(move |c| {
                let steps = gathr::in_hand::steps(c, &chat, &agent)?;
                let sql = "SELECT project_id FROM chats WHERE id = ?1";
                let id: Option<Option<String>> =
                    c.query_row(sql, [&chat], |r| r.get(0)).optional()?;
                let project = gathr::files::tree(c, &data, &chat)?.project.map(|p| p.path);
                Ok::<_, gathr::Error>((steps, id.flatten().zip(project)))
            })
            .await;
        let (steps, project) = match read {
            Some(Ok(read)) => read,
            failed => return Err(format!("the steps weren't read: {failed:?}")),
        };
        // The code tools work only in a git worktree of a chat's project.
        let tree = project.filter(|_| cwd.join(".git").exists());
        let (changed, files) = match &tree {
            Some((id, project)) => {
                let store = gathr::code::place(self.chats.data.path(), id);
                gathr::code::yours(&store, project, cwd.clone(), CHANGED).await?
            }
            None => (String::new(), 0),
        };
        let looked = tokio::task::spawn_blocking(move || {
            gathr::in_hand::looked(&steps, &cwd, |p| p.is_file())
        })
        .await
        .map_err(|e| format!("the files weren't looked at: {e}"))?;
        let said = gathr::in_hand::told(&changed, &looked, tree.is_some());
        Ok((said, files, looked.len()))
    }
}
