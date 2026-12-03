//! An Antigravity account's models and their efforts, as `session/new` answers them: the `model` config option's
//! families, and each family's thought levels from the flat `models.availableModels` (`gemini-4-neon-high`).

use serde_json::{Value, json};

/// Each family as a row a picker shows, the engine's own first: `{"id", "resolved", "name", "efforts", ...}`.
pub fn listed(opened: &Value) -> Result<Vec<Value>, String> {
    let options = opened["configOptions"].as_array().into_iter().flatten();
    let model = options
        .clone()
        .find(|o| o["id"] == "model")
        .ok_or("Antigravity gave no model option")?;
    let ids: Vec<&str> = opened["models"]["availableModels"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|m| m["modelId"].as_str())
        .collect();
    let efforts = |family: &str| -> Vec<String> {
        let mut levels: Vec<String> = ids
            .iter()
            .filter_map(|id| id.strip_prefix(family)?.strip_prefix('-'))
            .filter(|level| !level.contains('-'))
            .map(String::from)
            .collect();
        levels.sort_by_key(|level| rank(level));
        levels
    };
    let row = |id: &str, value: &str, name: &Value| {
        json!({ "id": id, "resolved": value, "latest": false, "name": name, "description": null,
            "efforts": efforts(value) })
    };
    let current = model["currentValue"].as_str().unwrap_or_default();
    let mut rows = vec![row("default", current, &"Engine default".into())];
    for option in model["options"].as_array().into_iter().flatten() {
        if let Some(value) = option["value"].as_str() {
            rows.push(row(value, value, &option["name"]));
        }
    }
    Ok(rows)
}

/// Thought levels from least to most, as their names say; one Gathr doesn't know goes last.
fn rank(level: &str) -> usize {
    ["minimal", "low", "medium", "high", "xhigh", "max"]
        .iter()
        .position(|known| *known == level)
        .unwrap_or(usize::MAX)
}
