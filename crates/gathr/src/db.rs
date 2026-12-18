//! The database: one SQLite file, its pragmas and numbered migrations (docs/archive/decisions/0003-storage.md).

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, TransactionBehavior};

use crate::Error;

const MIGRATIONS: &[&str] = &[
    include_str!("../migrations/0001_init.sql"),
    include_str!("../migrations/0002_turns.sql"),
    include_str!("../migrations/0003_accounts.sql"),
    include_str!("../migrations/0004_agents.sql"),
    include_str!("../migrations/0005_engine_sessions.sql"),
    include_str!("../migrations/0006_teams.sql"),
    include_str!("../migrations/0007_approvals.sql"),
    include_str!("../migrations/0008_tasks.sql"),
    include_str!("../migrations/0009_projects.sql"),
    include_str!("../migrations/0010_person_tasks.sql"),
    include_str!("../migrations/0011_pauses.sql"),
    include_str!("../migrations/0012_archive_stale.sql"),
    include_str!("../migrations/0013_engine_waits.sql"),
    include_str!("../migrations/0014_agent_folder.sql"),
    include_str!("../migrations/0015_search.sql"),
    include_str!("../migrations/0016_project_settings.sql"),
    include_str!("../migrations/0017_task_heard_in.sql"),
    include_str!("../migrations/0018_check_approvals.sql"),
    include_str!("../migrations/0019_up_to_date_wait.sql"),
    include_str!("../migrations/0020_check_runs.sql"),
    include_str!("../migrations/0021_agent_messages.sql"),
    include_str!("../migrations/0022_task_pr_head.sql"),
    include_str!("../migrations/0023_setting_sources.sql"),
    include_str!("../migrations/0024_pr_cleanup.sql"),
    include_str!("../migrations/0025_agent_context.sql"),
    include_str!("../migrations/0026_completed_reviews.sql"),
    include_str!("../migrations/0027_chat_state.sql"),
    include_str!("../migrations/0028_thinking.sql"),
    include_str!("../migrations/0029_review_only.sql"),
    include_str!("../migrations/0030_compact_told.sql"),
    include_str!("../migrations/0031_context_ran.sql"),
    include_str!("../migrations/0032_reports.sql"),
    include_str!("../migrations/0033_hear_backs.sql"),
    include_str!("../migrations/0034_review_judged.sql"),
    include_str!("../migrations/0035_friction.sql"),
    include_str!("../migrations/0036_wait_seen.sql"),
    include_str!("../migrations/0037_landings.sql"),
    include_str!("../migrations/0038_landing_looks.sql"),
    include_str!("../migrations/0039_quiet.sql"),
    include_str!("../migrations/0040_review_notes.sql"),
    include_str!("../migrations/0041_changes.sql"),
    include_str!("../migrations/0042_task_sessions.sql"),
    include_str!("../migrations/0043_turn_opened.sql"),
    include_str!("../migrations/0044_reactions.sql"),
    include_str!("../migrations/0045_task_briefs.sql"),
    include_str!("../migrations/0046_asks.sql"),
    include_str!("../migrations/0047_plans.sql"),
    include_str!("../migrations/0048_hold.sql"),
    include_str!("../migrations/0049_held_turns.sql"),
    include_str!("../migrations/0050_change_lines.sql"),
    include_str!("../migrations/0051_removed_agents.sql"),
    include_str!("../migrations/0052_agent_faces.sql"),
    include_str!("../migrations/0053_cut_turns_stopped.sql"),
    include_str!("../migrations/0054_message_picks.sql"),
    include_str!("../migrations/0055_topics.sql"),
    include_str!("../migrations/0056_replies.sql"),
    include_str!("../migrations/0057_reads.sql"),
    include_str!("../migrations/0058_chat_of_one.sql"),
    include_str!("../migrations/0059_placed.sql"),
    include_str!("../migrations/0060_open_checks.sql"),
    include_str!("../migrations/0061_failed_at.sql"),
    include_str!("../migrations/0062_turn_session.sql"),
    include_str!("../migrations/0063_summed_sessions.sql"),
    include_str!("../migrations/0064_board_lines.sql"),
    include_str!("../migrations/0065_chat_room.sql"),
    include_str!("../migrations/0066_agent_picture.sql"),
    include_str!("../migrations/0067_questions.sql"),
    include_str!("../migrations/0068_drop_old_tables.sql"),
    include_str!("../migrations/0069_no_agent_pause.sql"),
    include_str!("../migrations/0070_agent_description.sql"),
    include_str!("../migrations/0071_agent_marks.sql"),
    include_str!("../migrations/0072_tools.sql"),
    include_str!("../migrations/0073_tool_sign_in.sql"),
    include_str!("../migrations/0074_tool_client_id.sql"),
    include_str!("../migrations/0075_no_reviewer.sql"),
    include_str!("../migrations/0076_closed_questions.sql"),
    include_str!("../migrations/0077_pc_tools.sql"),
    include_str!("../migrations/0078_blocks.sql"),
    include_str!("../migrations/0079_schedules.sql"),
    include_str!("../migrations/0080_schedule_name.sql"),
    include_str!("../migrations/0081_stays.sql"),
    include_str!("../migrations/0082_added_by.sql"),
    include_str!("../migrations/0083_from_app.sql"),
    include_str!("../migrations/0084_background_ended.sql"),
    include_str!("../migrations/0085_computer.sql"),
    include_str!("../migrations/0086_question_parts.sql"),
    include_str!("../migrations/0087_turn_sent.sql"),
    include_str!("../migrations/0088_indexes.sql"),
    include_str!("../migrations/0089_drop_reads.sql"),
    include_str!("../migrations/0090_apps_off.sql"),
    include_str!("../migrations/0091_checked_waits.sql"),
    include_str!("../migrations/0092_chat_timer.sql"),
    include_str!("../migrations/0093_account_kind.sql"),
    include_str!("../migrations/0094_account_sealed.sql"),
    include_str!("../migrations/0095_question_closed_why.sql"),
    include_str!("../migrations/0096_board_note.sql"),
    include_str!("../migrations/0097_computers.sql"),
    include_str!("../migrations/0098_chat_remote.sql"),
    include_str!("../migrations/0099_remote_chats.sql"),
    include_str!("../migrations/0100_unread.sql"),
    include_str!("../migrations/0101_schedule_run_name.sql"),
    include_str!("../migrations/0102_local_pauses.sql"),
    include_str!("../migrations/0103_local_models.sql"),
];

/// The schema version this build writes.
pub const SCHEMA_VERSION: i64 = MIGRATIONS.len() as i64;

/// Opens the database for writing, creating it if needed, and brings its schema up to date.
pub fn open(path: &Path) -> Result<Connection, Error> {
    let mut conn = Connection::open(path)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    let mode: String = conn.query_row("PRAGMA journal_mode = WAL", [], |row| row.get(0))?;
    if !mode.eq_ignore_ascii_case("wal") {
        return Err(Error::Other(format!(
            "the database stayed in journal mode {mode}, not WAL"
        )));
    }
    conn.execute_batch("PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;")?;
    migrate(&mut conn)?;
    Ok(conn)
}

/// Opens an existing database read-only, for diagnostics. Fails if the file isn't a Gathr
/// database this build can read.
pub fn open_read_only(path: &Path) -> Result<(Connection, i64), Error> {
    let conn = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    conn.busy_timeout(Duration::from_secs(5))?;
    let version = schema_version(&conn)?;
    if version > SCHEMA_VERSION {
        return Err(Error::NewerDatabase {
            found: version,
            known: SCHEMA_VERSION,
        });
    }
    Ok((conn, version))
}

pub fn schema_version(conn: &Connection) -> Result<i64, Error> {
    Ok(conn.query_row("PRAGMA user_version", [], |row| row.get(0))?)
}

fn migrate(conn: &mut Connection) -> Result<(), Error> {
    let current = schema_version(conn)?;
    if current > SCHEMA_VERSION {
        return Err(Error::NewerDatabase {
            found: current,
            known: SCHEMA_VERSION,
        });
    }
    // A migration that rebuilds a table other tables point at drops it first, which foreign keys
    // refuse even deferred; so they're off while migrating, as SQLite's own procedure says, and each
    // migration is checked before it commits.
    conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
    let migrated = (|| {
        for (number, sql) in (1..).zip(MIGRATIONS).skip(current as usize) {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute_batch(sql)?;
            let broken: i64 =
                tx.query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |r| {
                    r.get(0)
                })?;
            if broken > 0 {
                return Err(Error::Refused(format!(
                    "migration {number} leaves {broken} broken references"
                )));
            }
            tx.pragma_update(None, "user_version", number)?;
            tx.commit()?;
        }
        Ok(())
    })();
    conn.execute_batch("PRAGMA foreign_keys = ON;")?;
    migrated
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod drop_old_tables_test;
