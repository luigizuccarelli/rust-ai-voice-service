pub mod generic;
pub mod gmail;
pub mod llm;
pub mod serpapi;
pub mod typesafe_ai;

/// Pretty-print a JSON string.
///
/// Client responses that are already JSON text (for example a proxied HTTP
/// body) are re-indented so every client returns human readable output. Text
/// that is not valid JSON is returned unchanged.
pub fn pretty_json(raw: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(raw) {
        Ok(value) => serde_json::to_string_pretty(&value).unwrap_or_else(|_| raw.to_string()),
        Err(_) => raw.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pretty_prints_valid_json() {
        assert_eq!(
            pretty_json(r#"{"a":1,"b":[2,3]}"#),
            "{\n  \"a\": 1,\n  \"b\": [\n    2,\n    3\n  ]\n}"
        );
    }

    #[test]
    fn leaves_non_json_unchanged() {
        assert_eq!(pretty_json("not json"), "not json");
    }
}
