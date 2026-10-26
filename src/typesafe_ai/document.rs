//! Action-aware document parameter normalization. `jev.json` defines the
//! canonical path syntax; these forms translate spoken requests into it.
use crate::typesafe_ai::{route::Action, schema::ParseError};
use regex::Regex;
use std::{collections::BTreeMap, sync::LazyLock};

static QUERY_IN_DIRECTORY: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^(?<query>.+?)\s+in\s+directory\s+(?<directory>.+)$").unwrap()
});
static QUERY_DIRECTORY: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^in\s+directory\s+(?<query>.+)$").unwrap());
static WRITE_BUFFER: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^current\s+buffer\s+in\s+directory\s+(?<directory>.+?)\s+with\s+format\s+(?<format>[a-z]+)\s+file\s+name\s+(?<name>.+)$").unwrap()
});
static READ_FILE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)^format\s+(?<format>[a-z]+)\s+file\s+(?<name>.+?)\s+from\s+directory\s+(?<directory>.+)$").unwrap()
});

pub(crate) fn normalize(
    action: Action,
    text: &str,
) -> Result<BTreeMap<String, String>, ParseError> {
    let text = text.trim();
    if text.is_empty() {
        return Err(mismatch());
    }

    if action == Action::Query {
        let query = if let Some(captures) = QUERY_DIRECTORY.captures(text) {
            captures.name("query").unwrap().as_str().trim()
        } else if let Some(captures) = QUERY_IN_DIRECTORY.captures(text) {
            // The directory scopes the search; the document service receives
            // the search term, not the preposition or directory.
            let directory = captures.name("directory").unwrap().as_str();
            valid_path(directory)?;
            captures.name("query").unwrap().as_str().trim()
        } else {
            text
        };
        return Ok(BTreeMap::from([("query".into(), query.into())]));
    }

    let path = match action {
        Action::Write => WRITE_BUFFER
            .captures(text)
            .map(|captures| build_path(&captures))
            .transpose()?,
        Action::Read => READ_FILE
            .captures(text)
            .map(|captures| build_path(&captures))
            .transpose()?,
        _ => None,
    };
    // Existing explicit paths remain valid for read/write/update.
    let path = path.unwrap_or_else(|| text.to_string());
    valid_path(&path)?;
    Ok(BTreeMap::from([("path".into(), path)]))
}

fn build_path(captures: &regex::Captures<'_>) -> Result<String, ParseError> {
    let directory = captures.name("directory").unwrap().as_str().trim();
    valid_path(directory)?;
    let name = captures.name("name").unwrap().as_str().trim();
    // Spoken names become snake_case, without guessing or correcting words.
    if name.is_empty()
        || !name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == ' ' || c == '_' || c == '-')
    {
        return Err(mismatch());
    }
    let name = name
        .split_whitespace()
        .collect::<Vec<_>>()
        .join("_")
        .to_ascii_lowercase();
    let format = captures
        .name("format")
        .unwrap()
        .as_str()
        .to_ascii_lowercase();
    let extension = match format.as_str() {
        "rust" | "rs" => "rs",
        "markdown" | "md" => "md",
        "text" | "txt" => "txt",
        "json" => "json",
        "python" | "py" => "py",
        "javascript" | "js" => "js",
        "typescript" | "ts" => "ts",
        "html" => "html",
        "css" => "css",
        "csv" => "csv",
        "yaml" | "yml" => "yaml",
        "toml" => "toml",
        _ => return Err(mismatch()),
    };
    Ok(format!("{directory}/{name}.{extension}"))
}

fn valid_path(path: &str) -> Result<(), ParseError> {
    if crate::typesafe_ai::parse::contains_path_traversal(path) {
        return Err(ParseError::PathTraversal);
    }
    if !crate::typesafe_ai::spec::param_regex(crate::typesafe_ai::route::Route::Document)
        .is_some_and(|regex| regex.is_match(path))
    {
        return Err(mismatch());
    }
    Ok(())
}

fn mismatch() -> ParseError {
    ParseError::ParameterMismatch {
        route: crate::typesafe_ai::route::Route::Document,
    }
}
