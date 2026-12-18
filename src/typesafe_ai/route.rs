//! Routes and actions declared by `jev.json`.
//!
//! The prompt format is `<route> <action> <parameters>` (see
//! `state.input_format`). This module provides the typed vocabulary used to
//! parse that prefix; the allowed route/action combinations are read from
//! `state.route_actions` so `jev.json` remains authoritative.
use crate::typesafe_ai::spec::spec;
use std::fmt;

/// A routing target selected by the leading `<route>` token.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Route {
    Cron,
    Gpio,
    Document,
    Gmail,
    ApiSearch,
    Generic,
    MessageApi,
}

impl Route {
    pub const ALL: [Route; 7] = [
        Route::Cron,
        Route::Gpio,
        Route::Document,
        Route::Gmail,
        Route::ApiSearch,
        Route::Generic,
        Route::MessageApi,
    ];

    /// The canonical token, exactly as listed in `jev.json`.
    pub fn as_str(&self) -> &'static str {
        match self {
            Route::Cron => "cron",
            Route::Gpio => "gpio",
            Route::Document => "document",
            Route::Gmail => "gmail",
            Route::ApiSearch => "api",
            Route::Generic => "generic",
            Route::MessageApi => "message",
        }
    }

    /// Match a route token case-insensitively. A leading `/` is accepted so
    /// both `document` and the older `/document` form work. The older
    /// `api-search` and `message-api` tokens remain accepted as aliases.
    pub fn from_token(token: &str) -> Option<Self> {
        let token = token.trim();
        let token = token.strip_prefix('/').unwrap_or(token);
        if token.eq_ignore_ascii_case("api-search") {
            return Some(Route::ApiSearch);
        }
        if token.eq_ignore_ascii_case("message-api") {
            return Some(Route::MessageApi);
        }
        Self::ALL
            .into_iter()
            .find(|route| route.as_str().eq_ignore_ascii_case(token))
    }
}

impl fmt::Display for Route {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// An action verb selected by the second token of the prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Action {
    Read,
    Write,
    Set,
    Update,
    Execute,
    Query,
    Create,
}

impl Action {
    pub const ALL: [Action; 7] = [
        Action::Read,
        Action::Write,
        Action::Set,
        Action::Update,
        Action::Execute,
        Action::Query,
        Action::Create,
    ];

    /// The canonical token, exactly as listed in `jev.json`.
    pub fn as_str(&self) -> &'static str {
        match self {
            Action::Read => "read",
            Action::Write => "write",
            Action::Set => "set",
            Action::Update => "update",
            Action::Execute => "execute",
            Action::Query => "query",
            Action::Create => "create",
        }
    }

    /// Match an action token case-insensitively.
    pub fn from_token(token: &str) -> Option<Self> {
        let token = token.trim();
        Self::ALL
            .into_iter()
            .find(|action| action.as_str().eq_ignore_ascii_case(token))
    }

    /// Actions that mutate state or run code. These require confirmation when a
    /// required parameter is missing or was inferred (`confirmation_policy`).
    pub fn is_mutating(&self) -> bool {
        matches!(
            self,
            Action::Write | Action::Set | Action::Update | Action::Execute | Action::Create
        )
    }
}

impl fmt::Display for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// Is `action` listed for `route` in `state.route_actions`?
pub fn allowed_on(route: Route, action: Action) -> bool {
    spec()
        .state
        .route_actions
        .get(route.as_str())
        .is_some_and(|actions| {
            actions
                .iter()
                .any(|candidate| candidate.eq_ignore_ascii_case(action.as_str()))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn route_tokens_match_with_or_without_slash() {
        assert_eq!(Route::from_token("cron"), Some(Route::Cron));
        assert_eq!(Route::from_token("/cron"), Some(Route::Cron));
        assert_eq!(Route::from_token("/API"), Some(Route::ApiSearch));
        assert_eq!(Route::from_token("api-search"), Some(Route::ApiSearch));
        assert_eq!(Route::from_token("message"), Some(Route::MessageApi));
        assert_eq!(Route::from_token("message-api"), Some(Route::MessageApi));
        assert_eq!(Route::from_token("unknown"), None);
    }

    #[test]
    fn action_tokens_are_case_insensitive() {
        assert_eq!(Action::from_token("read"), Some(Action::Read));
        assert_eq!(Action::from_token("EXECUTE"), Some(Action::Execute));
        assert_eq!(Action::from_token("CREATE"), Some(Action::Create));
        assert_eq!(Action::from_token("save"), None);
    }

    #[test]
    fn enums_match_jev_route_and_action_lists() {
        let spec = spec();
        let mut expected: Vec<&str> = Route::ALL.iter().map(|route| route.as_str()).collect();
        expected.sort_unstable();
        let mut declared: Vec<&str> = spec.state.routes.iter().map(String::as_str).collect();
        declared.sort_unstable();
        assert_eq!(expected, declared);

        let mut expected: Vec<&str> = Action::ALL.iter().map(|action| action.as_str()).collect();
        expected.sort_unstable();
        let mut declared: Vec<&str> = spec.state.actions.iter().map(String::as_str).collect();
        declared.sort_unstable();
        assert_eq!(expected, declared);
    }

    #[test]
    fn route_actions_are_read_from_jev() {
        assert!(allowed_on(Route::Document, Action::Write));
        assert!(allowed_on(Route::Document, Action::Query));
        assert!(allowed_on(Route::Generic, Action::Execute));
        assert!(allowed_on(Route::Generic, Action::Create));
        assert!(allowed_on(Route::MessageApi, Action::Write));
        assert!(!allowed_on(Route::Gmail, Action::Write));
        assert!(!allowed_on(Route::ApiSearch, Action::Read));
        assert!(!allowed_on(Route::Gpio, Action::Execute));
    }

    #[test]
    fn mutating_actions_are_classified() {
        for action in Action::ALL {
            let expected = matches!(
                action,
                Action::Write | Action::Set | Action::Update | Action::Execute | Action::Create
            );
            assert_eq!(action.is_mutating(), expected);
        }
    }
}
