//! Interpret configured hooks and normalize a single response. Native session
//! storage and the decision to resume belong to the harness and the caller.
use anyhow::{Context, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::lua::Vm;

pub fn check_id(id: &str) -> Result<()> {
    ensure!(
        !id.is_empty()
            && id.len() <= 256
            && !id.starts_with('-')
            && id
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)),
        "invalid session ID"
    );
    Ok(())
}

pub fn encode(source: Option<&str>, prompt: String) -> Result<String> {
    let Some(code) = source else {
        return Ok(prompt);
    };
    let input = Vm::compile(code)?
        .run(c"prompt", &Value::String(prompt))
        .context("Lua input")?;
    match input {
        Value::String(text) => Ok(text),
        Value::Object(_) | Value::Array(_) => Ok(serde_json::to_string(&input)? + "\n"),
        _ => bail!("Lua input must return a string or a table"),
    }
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    session_id: Option<String>,
    answer: Option<String>,
    error: Option<String>,
    usage: Option<Value>,
}

#[derive(Serialize)]
pub struct Reply {
    answer: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    usage: Option<Value>,
}

pub fn decode(
    source: Option<&str>,
    output: String,
    expected: Option<&str>,
    resumable: bool,
    isolated: bool,
) -> Result<Reply> {
    let mut reply = Reply {
        answer: String::new(),
        session_id: None,
        usage: None,
    };
    if let Some(code) = source {
        let mut vm = Vm::compile(code)?;
        let events = serde_json::Deserializer::from_str(&output).into_iter::<Value>();
        for (i, event) in events.enumerate() {
            let context = || format!("output event {}", i + 1);
            let event = event.context("invalid JSON").with_context(context)?;
            let value = vm
                .run(c"event", &event)
                .context("Lua output")
                .with_context(context)?;
            if value.is_null() {
                continue;
            }
            let update: Update = serde_json::from_value(value)
                .context("expected an output table or nil")
                .with_context(context)?;
            if let Some(error) = update.error {
                bail!("harness error: {error}");
            }
            if let Some(id) = update.session_id
                && !isolated
            {
                check_id(&id)?;
                ensure!(
                    expected.is_none_or(|wanted| wanted == id),
                    "harness returned a different session ID"
                );
                ensure!(
                    reply.session_id.as_ref().is_none_or(|seen| seen == &id),
                    "conflicting session IDs"
                );
                reply.session_id = Some(id);
            }
            if let Some(answer) = update.answer {
                reply.answer = answer;
            }
            if let Some(usage) = update.usage {
                reply.usage = Some(usage);
            }
        }
    } else {
        reply.answer = output;
    }
    ensure!(!reply.answer.trim().is_empty(), "empty answer");
    ensure!(
        !resumable || reply.session_id.is_some(),
        "missing session ID"
    );
    Ok(reply)
}
