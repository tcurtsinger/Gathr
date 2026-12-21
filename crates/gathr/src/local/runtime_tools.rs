//! Responses namespaces are not understood by llama-server b13418.
use crate::Error;
use serde_json::Value;
use std::collections::HashMap;

#[derive(Default)]
pub struct Tools(HashMap<String, (String, String)>);

impl Tools {
    pub fn flatten(&mut self, body: &mut Value) -> Result<(), Error> {
        // Codex 0.179's reviewer may inspect files before its final JSON decision.
        // llama-server rejects a response grammar together with those tools. Keep
        // the tools and Codex's output-contract instructions/parser; only omit the
        // grammar for its exact unscored review schema. Parse failures still deny.
        let review_schema = serde_json::json!({
            "type":"object", "additionalProperties":false,
            "properties":{
                "risk_level":{"type":"string","enum":["low","medium","high","critical"]},
                "user_authorization":{"type":"string","enum":["unknown","low","medium","high"]},
                "outcome":{"type":"string","enum":["allow","deny"]},
                "rationale":{"type":"string"}
            }, "required":["outcome"]
        });
        if body["text"]["format"]["type"] == "json_schema"
            && body["text"]["format"]["schema"] == review_schema
            && body["tools"]
                .as_array()
                .is_some_and(|tools| !tools.is_empty())
        {
            body["text"]
                .as_object_mut()
                .expect("review text object")
                .remove("format");
        }
        if let Some(tools) = body.get_mut("tools").and_then(Value::as_array_mut) {
            let mut flat = Vec::new();
            for tool in tools.drain(..) {
                if tool["type"] != "namespace" {
                    flat.push(tool);
                    continue;
                }
                let namespace = tool["name"].as_str().ok_or_else(invalid)?.to_owned();
                let children = tool["tools"].as_array().ok_or_else(invalid)?;
                for child in children {
                    if child["type"] != "function" {
                        return Err(invalid());
                    }
                    let name = child["name"].as_str().ok_or_else(invalid)?.to_owned();
                    let key = format!("{namespace}__{name}");
                    if self
                        .0
                        .insert(key.clone(), (namespace.clone(), name))
                        .is_some()
                    {
                        return Err(invalid());
                    }
                    let mut child = child.clone();
                    child["name"] = key.into();
                    flat.push(child);
                }
            }
            let mut names = std::collections::HashSet::new();
            for tool in &flat {
                if let Some(name) = tool["name"].as_str()
                    && !names.insert(name)
                {
                    return Err(invalid());
                }
            }
            *tools = flat;
        }
        if let Some(input) = body.get_mut("input").and_then(Value::as_array_mut) {
            for item in input {
                if item["type"] != "function_call" {
                    continue;
                }
                let Some(namespace) = item["namespace"].as_str() else {
                    continue;
                };
                let name = item["name"].as_str().ok_or_else(invalid)?;
                let key = format!("{namespace}__{name}");
                item.as_object_mut()
                    .ok_or_else(invalid)?
                    .remove("namespace");
                item["name"] = key.into();
            }
        }
        Ok(())
    }
    pub fn restore(&self, value: &mut Value) {
        match value {
            Value::Object(object) => {
                if object.get("type").and_then(Value::as_str) == Some("function_call")
                    && let Some((namespace, name)) = object
                        .get("name")
                        .and_then(Value::as_str)
                        .and_then(|n| self.0.get(n))
                {
                    object.insert("name".into(), name.clone().into());
                    object.insert("namespace".into(), namespace.clone().into());
                }
                for child in object.values_mut() {
                    self.restore(child);
                }
            }
            Value::Array(array) => {
                for child in array {
                    self.restore(child);
                }
            }
            _ => {}
        }
    }
    pub fn line(&self, line: &[u8]) -> Vec<u8> {
        if let Some(data) = line.strip_prefix(b"data: ")
            && let Ok(mut event) = serde_json::from_slice::<Value>(data)
        {
            self.restore(&mut event);
            let mut result = b"data: ".to_vec();
            result.extend(serde_json::to_vec(&event).expect("JSON event"));
            result.push(b'\n');
            return result;
        }
        line.to_vec()
    }
}
fn invalid() -> Error {
    Error::Refused("Unsupported or ambiguous local tool definition".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reviewer_grammar_is_omitted_without_removing_tools_or_other_formats() {
        let schema = serde_json::json!({"type":"object","additionalProperties":false,
            "properties":{
                "risk_level":{"type":"string","enum":["low","medium","high","critical"]},
                "user_authorization":{"type":"string","enum":["unknown","low","medium","high"]},
                "outcome":{"type":"string","enum":["allow","deny"]},
                "rationale":{"type":"string"}},"required":["outcome"]});
        let original = serde_json::json!({"text":{"verbosity":"low","format":{
            "type":"json_schema","name":"review","schema":schema}},
            "tool_choice":"auto","tools":[{"type":"function","name":"exec_command"}],
            "input":[{"role":"developer","content":"review contract"}]});
        let mut request = original.clone();
        Tools::default().flatten(&mut request).unwrap();
        assert!(request["text"].get("format").is_none());
        assert_eq!(request["tools"], original["tools"]);
        assert_eq!(request["tool_choice"], original["tool_choice"]);
        assert_eq!(request["input"], original["input"]);
        assert_eq!(request["text"]["verbosity"], "low");
        let mut unrelated = original.clone();
        unrelated["text"]["format"]["schema"]["required"] = serde_json::json!(["rationale"]);
        let expected = unrelated.clone();
        Tools::default().flatten(&mut unrelated).unwrap();
        assert_eq!(unrelated, expected);
        let mut no_tools = original;
        no_tools["tools"] = serde_json::json!([]);
        let expected = no_tools.clone();
        Tools::default().flatten(&mut no_tools).unwrap();
        assert_eq!(no_tools, expected);
    }
    use serde_json::json;
    #[test]
    fn namespaces_and_history_round_trip_without_changing_arguments() {
        let mut request = json!({"tools":[{"type":"namespace","name":"mcp__gathr","tools":[
            {"type":"function","name":"react","parameters":{"type":"object"}}
        ]}],"input":[{"type":"function_call","namespace":"mcp__gathr","name":"react","arguments":"{}"}]});
        let mut tools = Tools::default();
        tools.flatten(&mut request).unwrap();
        assert_eq!(request["tools"][0]["name"], "mcp__gathr__react");
        assert!(request["input"][0].get("namespace").is_none());
        let mut event = json!({"item":{"type":"function_call","name":"mcp__gathr__react","arguments":"{\"name\":\"mcp__gathr__react\"}"}});
        tools.restore(&mut event);
        assert_eq!(event["item"]["namespace"], "mcp__gathr");
        assert_eq!(event["item"]["name"], "react");
        assert_eq!(
            event["item"]["arguments"],
            "{\"name\":\"mcp__gathr__react\"}"
        );
        assert_eq!(tools.line(b"data: [DONE]\n"), b"data: [DONE]\n");
    }
}
