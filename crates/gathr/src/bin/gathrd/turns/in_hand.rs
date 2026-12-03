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
                let folder = gathr::folders::place(c, &data, &chat, &agent)?.agent;
                Ok::<_, gathr::Error>((steps, id.flatten().zip(project), folder))
            })
            .await;
        let (steps, project, folder) = match read {
            Some(Ok(read)) => read,
            failed => return Err(format!("the steps weren't read: {failed:?}")),
        };
        let own = Some(gathr::folders::real(&cwd)).filter(|c| c.join(".git").exists());
        let (named, looked) = tokio::task::spawn_blocking(move || {
            let named = gathr::in_hand::checkouts(&steps, gathr::in_hand::top);
            let is_file = |p: &std::path::Path| p.is_file();
            (
                named,
                gathr::in_hand::looked(&steps, &cwd, is_file, gathr::in_hand::top),
            )
        })
        .await
        .map_err(|e| format!("the files weren't looked at: {e}"))?;
        // Its Gathr worktree first, then the checkouts in its own folder its steps name, newest
        // first: one it only looked at in a teammate's folder isn't its change.
        let folder = gathr::folders::real(&folder);
        let others = named
            .into_iter()
            .filter(|c| Some(c) != own.as_ref() && c.starts_with(&folder));
        let others: Vec<_> = others
            .take(gathr::code::CHECKOUTS)
            .map(|dir| (dir, true))
            .collect();
        let trees: Vec<_> = (own.map(|dir| (dir, false)).into_iter().chain(others))
            .map(|(dir, named)| gathr::code::Tree {
                name: String::new(),
                dir,
                named,
            })
            .collect();
        // The code tools work only in a git checkout of a chat with a project.
        let tools = project.is_some() && !trees.is_empty();
        let (changed, files) = match project.filter(|_| tools) {
            Some((id, project)) => {
                let store = gathr::code::place(self.chats.data.path(), &id);
                gathr::code::yours(&store, &project, trees, CHANGED).await?
            }
            None => (String::new(), 0),
        };
        let said = gathr::in_hand::told(&changed, &looked, tools);
        Ok((said, files, looked.len()))
    }
}
