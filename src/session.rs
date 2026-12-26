//! Interpret configured hooks and normalize a single response. Native session
//! storage and the decision to resume belong to the CLI and the caller.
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

pub fn encode(hook: Option<&mut Vm>, prompt: String) -> Result<String> {
    let Some(vm) = hook else {
        return Ok(prompt);
    };
    let input = vm
        .run(c"input", &Value::String(prompt))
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
    hook: Option<&mut Vm>,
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
    if let Some(vm) = hook {
        let mut count = 0;
        let events = serde_json::Deserializer::from_str(&output).into_iter::<Value>();
        for (i, event) in events.enumerate() {
            count = i + 1;
            let context = || format!("output event {}", i + 1);
            let event = event.context("invalid JSON").with_context(context)?;
            let value = vm
                .run(c"output", &event)
                .context("Lua output")
                .with_context(context)?;
            if value.is_null() {
                continue;
            }
            let update: Update = serde_json::from_value(value)
                .context("expected an output table or nil")
                .with_context(context)?;
            if let Some(error) = update.error {
                bail!("agent error: {error}");
            }
            if let Some(id) = update.session_id
                && !isolated
            {
                check_id(&id)?;
                ensure!(
                    expected.is_none_or(|wanted| wanted == id),
                    "agent returned a different session ID"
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
        ensure!(
            !reply.answer.trim().is_empty(),
            "empty answer: no answer from the Lua output hook after {count} events. Check stderr and the CLI's final result event"
        );
    } else {
        ensure!(!output.trim().is_empty(), "empty answer");
        reply.answer = output;
    }
    ensure!(
        !resumable || reply.session_id.is_some(),
        "missing session ID"
    );
    Ok(reply)
}
