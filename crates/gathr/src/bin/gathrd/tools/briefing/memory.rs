//! The briefing's part on Memory: the notes the agent has as its engine starts, and when to keep one.
//! A note kept later reaches it at its next turn (`told`).

use std::path::Path;

use gathr::memory::{Known, Note, PERSON, Place};

/// Each kind's notes shown at most, newest first, and their characters at most.
const MOST: usize = 60;
const CHARS: usize = 8_000;

pub(super) const ASK: &str = "When you learn something that will still matter in later chats (how the person likes \
to work, a lasting fact about this project, a lesson about doing your work, how to use a tool the person added), \
call note with one short line. Not what the code, the chat or a file already says, and not what only matters today.";

/// A part for each place that has notes: its heading, its notes, and what was left out. `me` is the
/// agent's name, whose own notes are its own.
pub(super) fn known(known: &[Known], me: Option<&str>, person: Option<&str>) -> Vec<String> {
    known
        .iter()
        .map(|(place, name, path, notes)| {
            let heading = match place {
                Place::You => format!("What you know about {}:", person.unwrap_or("the person")),
                Place::Project(_) => "About this project:".to_string(),
                Place::Agent(_) if Some(name.as_str()) == me => {
                    "Your own notes from earlier work:".to_string()
                }
                Place::Agent(_) => format!("{name}'s notes from earlier work:"),
                Place::Tool(_) => format!("About the tool {name}:"),
            };
            let mut lines = vec![heading];
            lines.extend(listed(notes, path));
            lines.join("\n")
        })
        .collect()
}

/// The notes as listed, newest first, up to the caps, then how many more the file has.
pub(crate) fn listed(notes: &[Note], path: &Path) -> Vec<String> {
    let mut lines = Vec::new();
    let mut used = 0;
    for note in notes.iter().take(MOST) {
        used += note.text.chars().count() + 3;
        if used > CHARS {
            break;
        }
        lines.push(format!("- {}", note.text));
    }
    let left = notes.len() - lines.len();
    if left > 0 {
        lines.push(format!(
            "{left} more in \"{}\": read it for them.",
            path.display()
        ));
    }
    lines
}

/// What a turn is told of the notes in `known` kept since `since` (to the second, as a note's time
/// is) by someone but the agent `me` (its id and name), and how many. A line with no time is not told.
pub(crate) fn told(
    known: &[Known],
    since: &str,
    (id, me): (&str, &str),
    person: Option<&str>,
) -> Option<(String, usize)> {
    let mut lines = vec!["Kept in Memory since your last turn:".to_string()];
    for (place, name, _, notes) in known {
        let new = notes.iter().filter(|n| {
            n.when.as_deref().is_some_and(|w| w >= since) && n.by.as_deref() != Some(me)
        });
        for note in new {
            let by = note.by.as_deref().unwrap_or_default();
            let about = match place {
                Place::You if by == PERSON => "about themself".to_string(),
                Place::You => format!("about {}", person.unwrap_or("the person")),
                Place::Project(_) => "about this project".to_string(),
                Place::Agent(_) if by == name => "for own work".to_string(),
                Place::Agent(a) if a == id => "for your work".to_string(),
                Place::Agent(_) => format!("for {name}'s work"),
                Place::Tool(_) => format!("about the tool {name}"),
            };
            let by = match by {
                PERSON => person.unwrap_or("The person"),
                by => by,
            };
            lines.push(format!("- {by}, {about}: {}", note.text));
        }
    }
    let count = lines.len() - 1;
    (count > 0).then(|| (lines.join("\n"), count))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_is_told_the_notes_others_kept_since_its_last() {
        let note = |text: &str, by: &str, when: Option<&str>| Note {
            text: text.into(),
            by: Some(by.into()).filter(|b: &String| !b.is_empty()),
            when: when.map(String::from),
        };
        let path = std::path::PathBuf::from("Ivo.md");
        let known = vec![
            (
                Place::Project("p".into()),
                "Seeds".into(),
                path.clone(),
                vec![
                    note(
                        "Builds need the seed catalogue",
                        "Ivo",
                        Some("2026-11-21T14:02:00Z"),
                    ),
                    note("My own lesson", "Wren", Some("2026-11-21T14:03:00Z")),
                    note("Too old", "Ivo", Some("2026-11-21T14:01:59Z")),
                    note("Written by hand", "", None),
                ],
            ),
            (
                Place::Agent("ivo".into()),
                "Ivo".into(),
                path.clone(),
                vec![note(
                    "Run the slow tests last",
                    "Ivo",
                    Some("2026-11-21T15:00:00Z"),
                )],
            ),
            (
                Place::You,
                String::new(),
                path,
                vec![note("Short answers", PERSON, Some("2026-11-22T09:00:00Z"))],
            ),
        ];
        let (text, count) = told(&known, "2026-11-21T14:02:00Z", ("wren", "Wren"), None).unwrap();
        assert_eq!(count, 3);
        assert_eq!(
            text,
            "Kept in Memory since your last turn:\n\
             - Ivo, about this project: Builds need the seed catalogue\n\
             - Ivo, for own work: Run the slow tests last\n\
             - The person, about themself: Short answers"
        );
        assert_eq!(
            told(&known, "2026-11-23T00:00:00Z", ("wren", "Wren"), None),
            None
        );
    }
}
