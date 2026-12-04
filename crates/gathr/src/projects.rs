//! Projects (F8b): a name, a git folder and a team of agents with their roles. A new chat made in a
//! project copies its folder and team; the chat's own are what count after that (0028), but an
//! agent added to the team also joins the project's chats that aren't archived.

use rusqlite::{Connection, OptionalExtension, params};
use serde::Serialize;

use crate::Error;
use crate::team::{Member, Role};

#[derive(Debug, Clone, Serialize)]
pub struct Project {
    pub id: String,
    pub name: String,
    pub folder: String,
    pub members: Vec<Member>,
    pub created: String,
    /// The AI app outside Gathr that made it, if one did.
    pub added_by: Option<String>,
}

/// What a change sets; `None` leaves it as it is. Each is already checked.
#[derive(Default)]
pub struct Change {
    pub name: Option<String>,
    pub folder: Option<String>,
    pub team: Option<Vec<(String, Role)>>,
}

/// The name as saved, trimmed, or why it can't be one.
pub fn name(name: &str) -> Result<&str, &'static str> {
    crate::accounts::checked(name).map_err(|refused| refused.why())
}

/// Saves a project whose name, folder and team are already checked. A name another project has,
/// ignoring case, is refused.
pub fn create(
    conn: &mut Connection,
    name: &str,
    folder: &str,
    team: &[(String, Role)],
) -> Result<Project, Error> {
    let tx = conn.transaction()?;
    let id = add(&tx, name, folder, team)?;
    tx.commit()?;
    get(conn, &id)?.ok_or_else(|| Error::Other("the project wasn't saved".into()))
}

/// `create` within the caller's transaction: the new project's id.
pub fn add(
    conn: &Connection,
    name: &str,
    folder: &str,
    team: &[(String, Role)],
) -> Result<String, Error> {
    let ts = crate::ids::now_us();
    let id = crate::ids::ulid(ts);
    let added = conn.execute(
        "INSERT INTO projects (id, name, name_key, folder, created_ts) VALUES (?1, ?2, ?3, ?4, ?5)",
        params![id, name, crate::accounts::key(name), folder, ts],
    );
    name_taken(added)?;
    seat(conn, &id, team)?;
    Ok(id)
}

/// Whether another project has the name, ignoring case, as `create` would refuse it.
pub fn taken(conn: &Connection, name: &str) -> Result<bool, Error> {
    let sql = "SELECT EXISTS (SELECT 1 FROM projects WHERE name_key = ?1)";
    Ok(conn.query_row(sql, [crate::accounts::key(name)], |r| r.get(0))?)
}

/// Each chat an agent new to a project's team joined, with the chat's agents after.
pub type Joined = Vec<(String, Vec<Member>)>;

/// Saves what `change` sets, in one step: `None` when there's no such project.
pub fn update(
    conn: &mut Connection,
    id: &str,
    change: Change,
) -> Result<Option<(Project, Joined)>, Error> {
    let tx = conn.transaction()?;
    let Some(joined) = apply(&tx, id, &change)? else {
        return Ok(None);
    };
    tx.commit()?;
    Ok(get(conn, id)?.map(|project| (project, joined)))
}

/// `update` within the caller's transaction: `None` when there's no such project.
pub fn apply(conn: &Connection, id: &str, change: &Change) -> Result<Option<Joined>, Error> {
    let found: Option<String> = conn
        .query_row("SELECT id FROM projects WHERE id = ?1", [id], |r| r.get(0))
        .optional()?;
    if found.is_none() {
        return Ok(None);
    }
    if let Some(name) = &change.name {
        let renamed = conn.execute(
            "UPDATE projects SET name = ?2, name_key = ?3 WHERE id = ?1",
            params![id, name, crate::accounts::key(name)],
        );
        name_taken(renamed)?;
    }
    if let Some(folder) = &change.folder {
        conn.execute(
            "UPDATE projects SET folder = ?2 WHERE id = ?1",
            params![id, folder],
        )?;
    }
    let mut joined = Vec::new();
    if let Some(team) = &change.team {
        let mut was =
            conn.prepare_cached("SELECT agent_id FROM project_members WHERE project_id = ?1")?;
        let was: Vec<String> = was
            .query_map([id], |r| r.get(0))?
            .collect::<Result<_, _>>()?;
        conn.execute("DELETE FROM project_members WHERE project_id = ?1", [id])?;
        seat(conn, id, team)?;
        let new: Vec<&str> = (team.iter().map(|(agent, _)| agent.as_str()))
            .filter(|agent| !was.iter().any(|w| w == agent))
            .collect();
        joined = join_chats(conn, id, &new)?;
    }
    Ok(Some(joined))
}

/// The agents new to the project's team join its chats that aren't archived, as members, where they fit.
fn join_chats(conn: &Connection, id: &str, new: &[&str]) -> Result<Joined, Error> {
    let sql =
        "SELECT id FROM chats WHERE project_id = ?1 AND archived_ts IS NULL ORDER BY created_ts";
    let mut chats = conn.prepare_cached(sql)?;
    let chats: Vec<String> = chats
        .query_map([id], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    let mut joined = Vec::new();
    for chat in chats {
        let mut seated = false;
        for agent in new {
            seated |= crate::team::seat(conn, &chat, agent)?;
        }
        if seated {
            let members = crate::team::members(conn, &chat)?;
            joined.push((chat, members));
        }
    }
    Ok(joined)
}

/// The write, or refused when it hit the name's own constraint (a trigger's abort is a constraint
/// violation too, so only that one).
fn name_taken(written: rusqlite::Result<usize>) -> Result<(), Error> {
    match written {
        Err(rusqlite::Error::SqliteFailure(e, _))
            if e.extended_code == rusqlite::ffi::SQLITE_CONSTRAINT_UNIQUE =>
        {
            Err(Error::Refused("That name is taken.".into()))
        }
        other => {
            other?;
            Ok(())
        }
    }
}

fn seat(conn: &Connection, id: &str, team: &[(String, Role)]) -> Result<(), Error> {
    for (position, (agent, role)) in team.iter().enumerate() {
        conn.execute(
            "INSERT INTO project_members (project_id, agent_id, role, position) VALUES (?1, ?2, ?3, ?4)",
            params![id, agent, role.as_str(), position as i64],
        )?;
    }
    Ok(())
}

/// Every project, by name.
pub fn list(conn: &Connection) -> Result<Vec<Project>, Error> {
    let mut stmt = conn.prepare_cached("SELECT id FROM projects ORDER BY name_key")?;
    let ids: Vec<String> = stmt
        .query_map([], |r| r.get(0))?
        .collect::<Result<_, _>>()?;
    ids.iter()
        .filter_map(|id| get(conn, id).transpose())
        .collect()
}

pub fn get(conn: &Connection, id: &str) -> Result<Option<Project>, Error> {
    let found: Option<(String, String, i64)> = conn
        .query_row(
            "SELECT name, folder, created_ts FROM projects WHERE id = ?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let Some((name, folder, created)) = found else {
        return Ok(None);
    };
    let mut stmt = conn.prepare_cached(
        "SELECT m.agent_id, a.name, m.role FROM project_members m JOIN agents a ON a.id = m.agent_id
         WHERE m.project_id = ?1 ORDER BY m.role != 'supervisor', m.position",
    )?;
    let members = stmt
        .query_map([id], |r| {
            Ok(Member {
                agent: r.get(0)?,
                name: r.get(1)?,
                // The table's CHECK allows only the three.
                role: Role::named(&r.get::<_, String>(2)?).unwrap_or(Role::Member),
            })
        })?
        .collect::<Result<_, _>>()?;
    Ok(Some(Project {
        id: id.to_string(),
        name,
        folder,
        members,
        created: crate::ids::utc(created),
        added_by: crate::added_by::of(conn, "project", id)?,
    }))
}
