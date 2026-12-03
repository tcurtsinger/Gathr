//! The names the person picked from the window's `@` list, or typed whole, kept with their message so
//! it draws them blue (0072), and every picked agent gets it (0028). A span counts UTF-16 code units of
//! the text, as the window does.

use std::collections::HashMap;

use serde::{Deserialize, Serialize};

/// One picked `@Name`: where it starts, how long it is with its `@`, and whose it is.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct Pick {
    pub at: usize,
    pub len: usize,
    pub agent: String,
}

/// The picks as they're kept, in the order they stand in `text`, or none when there are none. Refused
/// when a span isn't inside the text, cuts a character in half, isn't `@` and a name, or overlaps another.
pub fn kept(text: &str, mut picks: Vec<Pick>) -> Result<Option<String>, &'static str> {
    if picks.is_empty() {
        return Ok(None);
    }
    let mut starts = HashMap::new();
    let mut end = 0;
    for c in text.chars() {
        starts.insert(end, c);
        end += c.len_utf16();
    }
    picks.sort_by_key(|p| p.at);
    let mut free = 0;
    for p in &picks {
        let stop = match p.at.checked_add(p.len) {
            Some(stop) if stop <= end => stop,
            _ => return Err("a picked name isn't inside the text"),
        };
        if p.at < free {
            return Err("two picked names overlap");
        }
        if !starts.contains_key(&p.at) || (stop < end && !starts.contains_key(&stop)) {
            return Err("a picked name cuts a character in half");
        }
        if starts.get(&p.at) != Some(&'@') {
            return Err("a picked name doesn't start with @");
        }
        if p.len < 2 {
            return Err("a picked name has no name after @");
        }
        free = stop;
    }
    Ok(Some(
        serde_json::to_string(&picks).expect("picks serialize"),
    ))
}

/// The picks with each `@Name` typed in `text` that names one of `offered` (the chat's `@` list) added
/// where no pick stands, by the rule an agent's words follow (`team::mentions`): a typed name counts as
/// one picked, but not on a line quoted with `>`: the words quoted are another's, and a name in them
/// picks nobody. In the order they stand.
pub fn typed(text: &str, mut picks: Vec<Pick>, offered: &[crate::team::Member]) -> Vec<Pick> {
    let mut units = vec![0];
    for c in text.chars() {
        units.push(units[units.len() - 1] + c.len_utf16());
    }
    let mut quoted = Vec::new();
    for line in text.split_inclusive('\n') {
        let q = line.trim_start().starts_with('>');
        quoted.extend(std::iter::repeat_n(q, line.chars().count()));
    }
    for (at, len, member) in crate::team::mentions(offered, text) {
        if quoted[at] {
            continue;
        }
        let (at, end) = (units[at], units[at + len]);
        if !picks
            .iter()
            .any(|p| p.at < end && at < p.at.saturating_add(p.len))
        {
            let agent = member.agent.clone();
            picks.push(Pick {
                at,
                len: end - at,
                agent,
            });
        }
    }
    picks.sort_by_key(|p| p.at);
    picks
}

/// The agents of the picks as kept, in the order their names stand, each once: everyone the message
/// went to besides the agent it was sent to (0028).
pub fn agents(kept: Option<&str>) -> Vec<String> {
    let picks: Vec<Pick> = kept
        .and_then(|k| serde_json::from_str(k).ok())
        .unwrap_or_default();
    let mut agents: Vec<String> = Vec::new();
    for p in picks {
        if !agents.contains(&p.agent) {
            agents.push(p.agent);
        }
    }
    agents
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::team::{Member, Role};

    #[test]
    fn a_name_in_a_quoted_line_picks_nobody() {
        let member = |name: &str| Member {
            agent: name.to_lowercase(),
            name: name.to_string(),
            role: Role::Member,
        };
        let team = [member("Bo"), member("Ann")];
        let agents = |text: &str| -> Vec<(usize, String)> {
            typed(text, Vec::new(), &team)
                .into_iter()
                .map(|p| (p.at, p.agent))
                .collect()
        };
        let text = "> Bo: ask @Ann\n>\n  > and @Bo\n\nYes @Bo";
        assert_eq!(agents(text), [(34, "bo".to_string())]);
        assert!(agents("> Bo: ask @Ann\r\n> more @Bo").is_empty());
    }
}
