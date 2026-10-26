use crate::CURRENT_BUFFER;
use custom_logger as log;
use imap::{ImapConnection, Session};
use mail_parser::{Address, MessageParser};
use serde_derive::Serialize;
use std::fmt;

const GMAIL_IMAP_HOST: &str = "imap.gmail.com";
const GMAIL_IMAP_PORT: u16 = 993;

#[derive(Debug)]
#[allow(unused)]
pub struct Email {
    pub subject: Option<String>,
    pub from: Vec<String>,
    pub to: Vec<String>,
    pub date: Option<String>,
    pub body_text: Option<String>,
    pub body_html: Option<String>,
    pub headers: Vec<(String, String)>,
}

#[derive(Debug, Default)]
#[allow(unused)]
pub struct SearchCriteria {
    pub from: Option<String>,
    pub subject: Option<String>,
    /// IMAP date format: "01-Jan-2025"
    pub since: Option<String>,
    /// IMAP date format: "01-Jan-2025"
    pub before: Option<String>,
    pub unseen_only: bool,
}

#[derive(Debug, Default, Serialize)]
pub struct MinimalEmail {
    pub from: String,
    pub subject: String,
}

#[derive(Debug)]
#[allow(unused)]
pub enum GmailError {
    Tls(rustls::Error),
    Imap(imap::Error),
    Parse(String),
}

impl fmt::Display for GmailError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            GmailError::Tls(e) => write!(f, "TLS error: {e}"),
            GmailError::Imap(e) => write!(f, "IMAP error: {e}"),
            GmailError::Parse(msg) => write!(f, "parse error: {msg}"),
        }
    }
}

impl std::error::Error for GmailError {}

impl From<rustls::Error> for GmailError {
    fn from(e: rustls::Error) -> Self {
        GmailError::Tls(e)
    }
}

impl From<imap::Error> for GmailError {
    fn from(e: imap::Error) -> Self {
        GmailError::Imap(e)
    }
}

fn connect(user: &str, token: &str) -> Result<Session<Box<dyn ImapConnection>>, GmailError> {
    let client = imap::ClientBuilder::new(GMAIL_IMAP_HOST, GMAIL_IMAP_PORT).connect()?;
    let mut session = client.login(user, token).map_err(|e| e.0)?;
    session.examine("INBOX")?;
    Ok(session)
}

fn parse_email(raw: &[u8]) -> Email {
    let parser = MessageParser::default();
    match parser.parse(raw) {
        Some(msg) => {
            let from = msg.from().map(extract_addresses).unwrap_or_default();
            let to = msg.to().map(extract_addresses).unwrap_or_default();

            let headers = msg
                .headers()
                .iter()
                .map(|h| {
                    let value = h.value().as_text().unwrap_or_default().to_string();
                    (h.name().to_string(), value)
                })
                .collect();

            Email {
                subject: msg.subject().map(|s| s.to_string()),
                from,
                to,
                date: msg.date().map(|d| d.to_rfc3339()),
                body_text: msg.body_text(0).map(|s| s.to_string()),
                body_html: msg.body_html(0).map(|s| s.to_string()),
                headers,
            }
        }
        None => Email {
            subject: None,
            from: vec![],
            to: vec![],
            date: None,
            body_text: None,
            body_html: None,
            headers: vec![],
        },
    }
}

fn extract_addresses(addr: &Address) -> Vec<String> {
    match addr {
        Address::List(list) => list.iter().map(format_address).collect(),
        Address::Group(groups) => groups
            .iter()
            .flat_map(|g| g.addresses.iter().map(format_address))
            .collect(),
    }
}

fn format_address(addr: &mail_parser::Addr) -> String {
    match (addr.name.as_deref(), addr.address.as_deref()) {
        (Some(name), Some(email)) => format!("{name} <{email}>"),
        (None, Some(email)) => email.to_string(),
        (Some(name), None) => name.to_string(),
        (None, None) => String::new(),
    }
}

fn fetch_sequence(
    session: &mut Session<Box<dyn ImapConnection>>,
    sequence: &str,
) -> Result<Vec<Email>, GmailError> {
    let messages = session.fetch(sequence, "RFC822")?;
    let emails = messages
        .iter()
        .filter_map(|m| m.body().map(parse_email))
        .collect();
    Ok(emails)
}

/// Fetch the most recent `count` emails from the inbox.
pub fn fetch_recent(
    user: &str,
    token: &str,
    count: u32,
) -> Result<String, Box<dyn std::error::Error>> {
    let mut session = connect(user, token)?;
    let mailbox = session.examine("INBOX")?;
    let total = mailbox.exists;
    if total == 0 {
        session.logout()?;
        return Ok("".to_string());
    }
    let start = total.saturating_sub(count).saturating_add(1);
    let sequence = format!("{start}:{total}");
    let emails = fetch_sequence(&mut session, &sequence)?;
    session.logout()?;
    let mut results: Vec<MinimalEmail> = vec![];
    for email in emails.iter() {
        let subj = match email.subject.clone() {
            Some(subject) => subject,
            None => "".to_string(),
        };
        let em = MinimalEmail {
            from: email.from[0].clone(),
            subject: subj,
        };
        results.push(em);
    }
    let json_res = serde_json::to_string_pretty(&results)?;
    let msg = "[run] gmail client completed successfully".to_string();
    log::info!("{}", msg);
    println!("{}", json_res);
    *CURRENT_BUFFER.lock()? = json_res;
    Ok(msg)
}

/// Search emails matching the given criteria and return them.
#[allow(unused)]
pub fn search(
    user: &str,
    token: &str,
    criteria: &SearchCriteria,
) -> Result<Vec<Email>, GmailError> {
    let mut session = connect(user, token)?;
    session.examine("INBOX")?;

    let query = build_search_query(criteria);
    let uids = session.search(&query)?;

    if uids.is_empty() {
        session.logout()?;
        return Ok(vec![]);
    }

    let uid_list: String = uids
        .iter()
        .map(|u| u.to_string())
        .collect::<Vec<_>>()
        .join(",");

    let messages = session.fetch(&uid_list, "RFC822")?;
    let emails = messages
        .iter()
        .filter_map(|m| m.body().map(parse_email))
        .collect();

    session.logout()?;
    Ok(emails)
}

fn build_search_query(criteria: &SearchCriteria) -> String {
    let mut parts = Vec::new();

    if let Some(from) = &criteria.from {
        parts.push(format!("FROM \"{from}\""));
    }
    if let Some(subject) = &criteria.subject {
        parts.push(format!("SUBJECT \"{subject}\""));
    }
    if let Some(since) = &criteria.since {
        parts.push(format!("SINCE {since}"));
    }
    if let Some(before) = &criteria.before {
        parts.push(format!("BEFORE {before}"));
    }
    if criteria.unseen_only {
        parts.push("UNSEEN".to_string());
    }

    if parts.is_empty() {
        "ALL".to_string()
    } else {
        parts.join(" ")
    }
}
