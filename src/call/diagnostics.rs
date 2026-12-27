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

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    #[cfg(unix)]
    fn exit_status(code: i32) -> ExitStatus {
        use std::os::unix::process::ExitStatusExt;
        ExitStatus::from_raw(code << 8)
    }

    #[cfg(not(unix))]
    fn exit_status(code: i32) -> ExitStatus {
        use std::os::windows::process::ExitStatusExt;
        ExitStatus::from_raw(code as u32)
    }

    const SENSITIVE_MARKERS: [&str; 11] = [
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

    fn single_line_string(max_len: usize) -> impl Strategy<Value = String> {
        any::<String>()
            .prop_map(|s| s.replace(['\r', '\n'], " "))
            .prop_map(move |s| s.chars().take(max_len).collect())
    }

    fn stderr_bytes() -> impl Strategy<Value = Vec<u8>> {
        prop::collection::vec(
            prop_oneof![
                3 => any::<u8>(),
                2 => prop::sample::select(vec![b'\n', b'\r', b' ', b'a', b'Z', 0xff, 0x80]),
            ],
            0..=10_000,
        )
    }

    fn toggle_case(marker: &'static str) -> impl Strategy<Value = String> {
        prop::collection::vec(any::<bool>(), marker.len()).prop_map(move |bits| {
            marker
                .bytes()
                .zip(bits)
                .map(|(b, upper)| {
                    if upper {
                        b.to_ascii_uppercase() as char
                    } else {
                        b.to_ascii_lowercase() as char
                    }
                })
                .collect()
        })
    }

    proptest! {
        #[test]
        fn capture_and_failure_enforce_bounds_on_arbitrary_bytes(
            stderr in stderr_bytes(),
            brief in any::<String>(),
            error_msg in any::<String>(),
        ) {
            let mut diag = Diagnostics::new("tool", Some("m"), false, false);
            diag.capture(exit_status(1), 42, &stderr, &brief);
            let capture = diag.capture.as_ref().unwrap();
            prop_assert_eq!(capture.stderr_bytes, stderr.len());
            prop_assert!(capture.stderr_tail.lines().count() <= 12);
            prop_assert!(capture.stderr_tail.lines().all(|l| !l.trim().is_empty()));
            if stderr.len() > 4096 {
                prop_assert!(capture.stderr_truncated);
            }
            if !capture.stderr_truncated {
                prop_assert!(stderr.len() <= 4096);
                let text = String::from_utf8_lossy(&stderr);
                let non_blank = text.lines().filter(|l| !l.trim().is_empty()).count();
                prop_assert!(non_blank <= 12);
                prop_assert_eq!(non_blank, capture.stderr_tail.lines().count());
            }

            let failure = diag.failure(Error::msg(error_msg), Duration::from_millis(7), &brief);
            prop_assert!(failure.error.chars().count() <= 2048);
            prop_assert!(failure.error.lines().count() <= 12);
        }

        #[test]
        fn safe_line_redacts_all_sensitive_keywords_case_insensitively(
            cased in SENSITIVE_MARKERS
                .into_iter()
                .map(toggle_case)
                .collect::<Vec<_>>(),
            prefix in single_line_string(12),
            suffix in single_line_string(12),
        ) {
            for kw in cased {
                let line = format!("{prefix}{kw}{suffix}");
                prop_assert_eq!(safe_line(&line, ""), "[redacted]");
            }
        }

        #[test]
        fn safe_line_redacts_raw_and_json_escaped_brief_echoes(
            before in prop::collection::vec(single_line_string(12), 0..=2),
            secret in "[a-zA-Z0-9 '\"\\\\\\t]{6,24}"
                .prop_filter("trimmed len >= 6", |s| s.trim().len() >= 6),
            after in prop::collection::vec(single_line_string(12), 0..=2),
            short_secret in "[a-zA-Z0-9]{1,5}",
            prefix in single_line_string(12),
            suffix in single_line_string(12),
        ) {
            let trimmed = secret.trim();
            let mut brief_lines = before;
            brief_lines.push(secret.clone());
            brief_lines.push(short_secret.clone());
            brief_lines.extend(after);
            let brief = brief_lines.join("\n");

            let raw_echo = format!("{prefix}{trimmed}{suffix}");
            prop_assert_eq!(safe_line(&raw_echo, &brief), "[redacted]");

            if trimmed.contains(['"', '\\', '\t']) {
                let escaped = serde_json::to_string(trimmed).unwrap();
                let inner = &escaped[1..escaped.len() - 1];
                let json_echo = format!("{prefix}{inner}{suffix}");
                prop_assert_eq!(safe_line(&json_echo, &brief), "[redacted]");
            }

            let exact_short = format!("  {short_secret}  ");
            prop_assert_eq!(safe_line(&exact_short, &brief), "[redacted]");
        }

        #[test]
        fn capture_drops_partial_first_line_on_4kib_truncation(
            token_len in 4100usize..=5000,
            blob_len in 4097usize..=6000,
            safe_tail in "[a-z0-9]{4,32}".prop_filter("non-sensitive", |s| {
                let lower = s.to_ascii_lowercase();
                SENSITIVE_MARKERS.iter().all(|m| !lower.contains(m))
            }),
        ) {
            let mut stderr = b"Authorization: Bearer ".to_vec();
            stderr.extend(std::iter::repeat_n(b'x', token_len));
            stderr.push(b'\n');
            stderr.extend_from_slice(safe_tail.as_bytes());
            stderr.push(b'\n');
            let mut diag = Diagnostics::new("tool", None, false, false);
            diag.capture(exit_status(1), 0, &stderr, "");
            let capture = diag.capture.as_ref().unwrap();
            prop_assert!(capture.stderr_truncated);
            prop_assert_eq!(&capture.stderr_tail, &safe_tail);

            let blob = vec![b'z'; blob_len];
            let mut diag = Diagnostics::new("tool", None, false, false);
            diag.capture(exit_status(1), 0, &blob, "");
            let capture = diag.capture.as_ref().unwrap();
            prop_assert!(capture.stderr_truncated);
            prop_assert!(capture.stderr_tail.is_empty());
        }
    }
}
