//! Failure reports only. Don't serialize the command arguments, prompt, raw
//! stdout (which can contain reasoning), or unbounded logs.
use std::process::ExitStatus;
use std::time::Duration;

use anyhow::Error;
use serde::Serialize;

#[derive(Serialize)]
pub struct Failure {
    error: String,
    diagnostics: Diagnostics,
}

#[derive(Serialize)]
pub(super) struct Diagnostics {
    program: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    model: Option<String>,
    pub stage: &'static str,
    elapsed_ms: u128,
    isolated: bool,
    resumed: bool,
    #[serde(flatten)]
    capture: Option<Capture>,
}

#[derive(Serialize)]
struct Capture {
    exit_code: Option<i32>,
    stdout_bytes: usize,
    stderr_bytes: usize,
    stderr_truncated: bool,
    #[serde(skip_serializing_if = "String::is_empty")]
    stderr_tail: String,
}

// Stderr and even structured tool errors may echo the input. This is a
// best-effort filter for common cases. Treat reports like other local logs.
fn safe_line<'a>(line: &'a str, brief: &str) -> &'a str {
    let lower = line.to_ascii_lowercase();
    let sensitive = [
        "authorization:",
        "bearer ",
        "api_key",
        "api-key",
        "password",
        "secret=",
        "token=",
        "access_token",
        "\"token\"",
        "cookie:",
        "private key",
    ];
    let echo = |part: &str| {
        let part = part.trim();
        if part.is_empty() || part.len() > line.len() {
            return false;
        }
        if line.trim() == part {
            return true;
        }
        if part.len() < 6 {
            return false;
        }
        if line.contains(part) {
            return true;
        }
        if part.contains(['"', '\\', '\t']) {
            let escaped = serde_json::to_string(part).expect("string is JSON serializable");
            return line.contains(&escaped[1..escaped.len() - 1]);
        }
        false
    };
    if sensitive.iter().any(|key| lower.contains(key)) || brief.lines().any(echo) {
        "[redacted]"
    } else {
        line
    }
}

impl Diagnostics {
    pub fn new(program: &str, model: Option<&str>, isolated: bool, resumed: bool) -> Self {
        Self {
            program: program.to_owned(),
            model: model.map(str::to_owned),
            stage: "setup",
            elapsed_ms: 0,
            isolated,
            resumed,
            capture: None,
        }
    }

    pub fn capture(&mut self, status: ExitStatus, stdout_bytes: usize, stderr: &[u8], brief: &str) {
        // Drop the partial first line so truncation cannot split a sensitive
        // header from its value.
        const LIMIT: usize = 4096;
        let mut tail = &stderr[stderr.len().saturating_sub(LIMIT)..];
        if stderr.len() > LIMIT && stderr[stderr.len() - LIMIT - 1] != b'\n' {
            tail = tail.splitn(2, |b| *b == b'\n').nth(1).unwrap_or_default();
        }
        let text = String::from_utf8_lossy(tail);
        let mut lines = text.lines().rev().filter(|line| !line.trim().is_empty());
        let mut kept: Vec<_> = lines
            .by_ref()
            .take(12)
            .map(|line| safe_line(line, brief))
            .collect();
        kept.reverse();
        self.capture = Some(Capture {
            exit_code: status.code(),
            stdout_bytes,
            stderr_bytes: stderr.len(),
            stderr_truncated: stderr.len() > LIMIT || lines.next().is_some(),
            stderr_tail: kept.join("\n"),
        });
    }

    pub fn exit_error(&self, status: ExitStatus, reason: Option<Error>) -> Error {
        let mut message = status.to_string();
        if status.code() == Some(124) {
            message.push_str(" (possible timeout, check the agent or wrapper deadline)");
        }
        if let Some(error) = reason {
            message.push_str(&format!(": {error:#}"));
        } else if let Some(line) = self
            .capture
            .as_ref()
            .and_then(|c| c.stderr_tail.lines().next_back())
        {
            message.push_str(&format!(": {line}"));
        }
        Error::msg(message)
    }

    pub fn failure(mut self, error: Error, elapsed: Duration, brief: &str) -> Failure {
        self.elapsed_ms = elapsed.as_millis();
        let message = format!("{error:#}");
        let lines: Vec<_> = message
            .lines()
            .take(12)
            .map(|l| safe_line(l, brief))
            .collect();
        Failure {
            error: lines.join("\n").chars().take(2048).collect(),
            diagnostics: self,
        }
    }
}
