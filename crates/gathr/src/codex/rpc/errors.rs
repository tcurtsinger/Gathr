//! What a failed turn says: the error's own words, without the JSON llama.cpp wraps them in.
use serde_json::Value;

/// A local model's refusal comes as its whole JSON answer (llama.cpp b13418): its message alone, or for a prompt over
/// the context, how far over. Any other words stay as they are.
pub(super) fn plain(message: &str) -> String {
    let Ok(answer) = serde_json::from_str::<Value>(message) else {
        return message.into();
    };
    let error = &answer["error"];
    match (error["n_prompt_tokens"].as_u64(), error["n_ctx"].as_u64()) {
        (Some(used), Some(limit)) => {
            let (used, limit) = (used / 1000, limit / 1000);
            format!("Context limit exceeded: {used}K / {limit}K tokens")
        }
        _ => error["message"].as_str().unwrap_or(message).into(),
    }
}

#[cfg(test)]
mod tests {
    use super::plain;

    #[test]
    fn a_local_models_refusal_is_said_in_plain_words() {
        let over = r#"{"error":{"code":400,"message":"request (81024 tokens) exceeds the available context size
            (65536 tokens), try increasing it","n_ctx":65536,"n_prompt_tokens":81024,
            "type":"exceed_context_size_error"}}"#
            .replace('\n', "");
        assert_eq!(plain(&over), "Context limit exceeded: 81K / 65K tokens");
        let other = r#"{"error":{"code":400,"message":"failed to parse grammar","type":"invalid_request_error"}}"#;
        assert_eq!(plain(other), "failed to parse grammar");
        for kept in [
            "unexpected status 401 Unauthorized",
            r#"{"detail":"no"}"#,
            "7",
        ] {
            assert_eq!(plain(kept), kept);
        }
    }
}
