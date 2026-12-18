//! Numeric timings from real Responses streams. No prompt or response text is retained.
use serde_json::{Value, json};
use std::time::Instant;

pub struct RequestMetrics {
    started: Instant,
    first_text_ms: Option<f64>,
}
impl Default for RequestMetrics {
    fn default() -> Self {
        Self {
            started: Instant::now(),
            first_text_ms: None,
        }
    }
}
impl RequestMetrics {
    pub fn observe(&mut self, line: &[u8]) -> Option<Value> {
        let data = line.strip_prefix(b"data: ")?;
        let event: Value = serde_json::from_slice(data).ok()?;
        let kind = event["type"].as_str()?;
        if kind == "response.output_text.delta"
            && self.first_text_ms.is_none()
            && event["delta"].as_str().is_some_and(|s| !s.is_empty())
        {
            self.first_text_ms = Some(self.started.elapsed().as_secs_f64() * 1000.0);
        }
        if !matches!(kind, "response.completed" | "response.incomplete") {
            return None;
        }
        let timings = &event["timings"];
        let rate = timings["predicted_per_second"]
            .as_f64()
            .filter(|r| r.is_finite() && *r > 0.0)?;
        Some(json!({"generation_tok_s":rate,"ttft_ms":self.first_text_ms,
            "prompt_tokens":timings["prompt_n"].as_u64(),"generated_tokens":timings["predicted_n"].as_u64(),
            "prompt_ms":timings["prompt_ms"].as_f64(),"generation_ms":timings["predicted_ms"].as_f64(),
            "recorded":crate::ids::utc(crate::ids::now_us())}))
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn reasoning_is_not_visible_text_and_only_native_timings_are_reported() {
        let mut stats = RequestMetrics::default();
        assert!(
            stats
                .observe(br#"data: {"type":"response.reasoning_text.delta","delta":"private"}"#)
                .is_none()
        );
        assert!(
            stats
                .observe(br#"data: {"type":"response.completed"}"#)
                .is_none()
        );
        let result=stats.observe(br#"data: {"type":"response.completed","timings":{"predicted_per_second":42.5,"predicted_n":100}}"#).unwrap();
        assert_eq!(result["generation_tok_s"], 42.5);
        assert!(result["ttft_ms"].is_null());
        stats.observe(br#"data: {"type":"response.output_text.delta","delta":"hello"}"#);
        let result = stats
            .observe(
                br#"data: {"type":"response.completed","timings":{"predicted_per_second":42.5}}"#,
            )
            .unwrap();
        assert!(result["ttft_ms"].is_number());
        assert!(!result.to_string().contains("hello"));
    }
}
