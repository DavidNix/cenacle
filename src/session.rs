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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::lua::Program;
    use proptest::prelude::*;
    use serde_json::json;

    fn vm_with_output(body: &str) -> Vm {
        let source =
            format!("return {{ test = {{ one = {{ output = function(event) {body} end }} }} }}");
        let program =
            Program::load(json!({"path": "test", "source": source, "modules": {}})).unwrap();
        program.hooks("test", json!("one")).open().unwrap()
    }

    fn vm_with_input(body: &str) -> Vm {
        let source =
            format!("return {{ test = {{ one = {{ input = function(prompt) {body} end }} }} }}");
        let program =
            Program::load(json!({"path": "test", "source": source, "modules": {}})).unwrap();
        program.hooks("test", json!("one")).open().unwrap()
    }

    #[derive(Debug, Clone)]
    enum TestEvent {
        Null,
        Answer(String),
        SessionId(String),
        Error(String),
        Usage(i64),
        Combined {
            answer: String,
            session_id: String,
            usage: i64,
        },
    }

    impl TestEvent {
        fn to_json(&self) -> Value {
            match self {
                Self::Null => Value::Null,
                Self::Answer(a) => json!({ "answer": a }),
                Self::SessionId(id) => json!({ "session_id": id }),
                Self::Error(e) => json!({ "error": e }),
                Self::Usage(u) => json!({ "usage": u }),
                Self::Combined {
                    answer,
                    session_id,
                    usage,
                } => json!({
                    "answer": answer,
                    "session_id": session_id,
                    "usage": usage,
                }),
            }
        }
    }

    fn session_id_str() -> impl Strategy<Value = String> {
        prop_oneof![
            3 => prop::sample::select(vec![
                "sess-1".to_owned(),
                "sess-2".to_owned(),
                "abc_123.def".to_owned(),
            ]),
            1 => prop::sample::select(vec![
                String::new(),
                "-bad".to_owned(),
                "bad id".to_owned(),
                "a".repeat(257),
            ]),
        ]
    }

    fn answer_str() -> impl Strategy<Value = String> {
        prop_oneof![
            3 => any::<String>().prop_map(|s| s.chars().take(40).collect()),
            1 => prop::sample::select(vec![
                String::new(),
                "   \t\n".to_owned(),
                "ok".to_owned(),
            ]),
        ]
    }

    fn test_event() -> impl Strategy<Value = TestEvent> {
        prop_oneof![
            Just(TestEvent::Null),
            answer_str().prop_map(TestEvent::Answer),
            session_id_str().prop_map(TestEvent::SessionId),
            any::<String>()
                .prop_map(|s| s.chars().take(24).collect())
                .prop_map(TestEvent::Error),
            any::<i64>().prop_map(TestEvent::Usage),
            (answer_str(), session_id_str(), any::<i64>()).prop_map(
                |(answer, session_id, usage)| TestEvent::Combined {
                    answer,
                    session_id,
                    usage,
                }
            ),
        ]
    }

    fn reference_decode(
        events: &[TestEvent],
        expected: Option<&str>,
        resumable: bool,
        isolated: bool,
    ) -> Result<(String, Option<String>, Option<Value>), &'static str> {
        let mut answer = String::new();
        let mut session_id: Option<String> = None;
        let mut usage: Option<Value> = None;
        for event in events {
            let (ev_err, ev_id, ev_ans, ev_usage) = match event {
                TestEvent::Null => continue,
                TestEvent::Error(_) => (true, None, None, None),
                TestEvent::SessionId(id) => (false, Some(id.as_str()), None, None),
                TestEvent::Answer(a) => (false, None, Some(a.as_str()), None),
                TestEvent::Usage(u) => (false, None, None, Some(Value::from(*u))),
                TestEvent::Combined {
                    answer: a,
                    session_id: id,
                    usage: u,
                } => (
                    false,
                    Some(id.as_str()),
                    Some(a.as_str()),
                    Some(Value::from(*u)),
                ),
            };
            if ev_err {
                return Err("agent error");
            }
            if let Some(id) = ev_id
                && !isolated
            {
                if check_id(id).is_err() {
                    return Err("invalid session ID");
                }
                if expected.is_some_and(|wanted| wanted != id) {
                    return Err("different session ID");
                }
                if session_id.as_deref().is_some_and(|seen| seen != id) {
                    return Err("conflicting session IDs");
                }
                session_id = Some(id.to_owned());
            }
            if let Some(a) = ev_ans {
                answer = a.to_owned();
            }
            if let Some(u) = ev_usage {
                usage = Some(u);
            }
        }
        if answer.trim().is_empty() {
            return Err("empty answer");
        }
        if resumable && session_id.is_none() {
            return Err("missing session ID");
        }
        Ok((answer, session_id, usage))
    }

    #[derive(Debug, Clone, Copy)]
    enum Delimiter {
        Newline,
        Concat,
        Pretty,
    }

    fn format_stream(events: &[TestEvent], delim: Delimiter) -> String {
        let mut out = String::new();
        for (i, event) in events.iter().enumerate() {
            let value = event.to_json();
            match delim {
                Delimiter::Newline => {
                    out.push_str(&value.to_string());
                    out.push('\n');
                }
                Delimiter::Concat => {
                    if i > 0
                        && matches!(events[i - 1], TestEvent::Null)
                        && matches!(event, TestEvent::Null)
                    {
                        out.push(' ');
                    }
                    out.push_str(&value.to_string());
                }
                Delimiter::Pretty => {
                    out.push_str(&serde_json::to_string_pretty(&value).unwrap());
                    out.push('\n');
                }
            }
        }
        out
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn decode_matches_reference_model_across_arbitrary_event_streams(
            events in prop::collection::vec(test_event(), 0..=15),
            expected in prop::option::of(prop::sample::select(vec![
                "sess-1".to_owned(),
                "sess-2".to_owned(),
            ])),
            resumable in any::<bool>(),
            isolated in any::<bool>(),
            delim in prop::sample::select(vec![
                Delimiter::Newline,
                Delimiter::Concat,
                Delimiter::Pretty,
            ]),
        ) {
            let stream = format_stream(&events, delim);
            let mut vm = vm_with_output("return event");
            let actual = decode(
                Some(&mut vm),
                stream,
                expected.as_deref(),
                resumable,
                isolated,
            );
            let model = reference_decode(&events, expected.as_deref(), resumable, isolated);
            match (actual, model) {
                (Ok(reply), Ok((answer, session_id, usage))) => {
                    prop_assert_eq!(reply.answer, answer);
                    prop_assert_eq!(reply.session_id, session_id);
                    prop_assert_eq!(reply.usage, usage);
                }
                (Err(err), Err(needle)) => {
                    let msg = err.to_string();
                    prop_assert!(msg.contains(needle), "expected {needle:?} in {msg:?}");
                }
                (actual, model) => {
                    panic!("mismatch: actual={:?}, model={model:?}", actual.err().map(|e| e.to_string()));
                }
            }
        }

        #[test]
        fn plain_text_decode_and_encode_preserve_content(
            text in any::<String>(),
            expected in prop::option::of("[a-z0-9-]{1,12}"),
            resumable in any::<bool>(),
            isolated in any::<bool>(),
        ) {
            let result = decode(None, text.clone(), expected.as_deref(), resumable, isolated);
            if !text.trim().is_empty() && !resumable {
                let reply = result.unwrap();
                prop_assert_eq!(reply.answer, text.clone());
                prop_assert!(reply.session_id.is_none());
            } else {
                prop_assert!(result.is_err());
            }

            prop_assert_eq!(encode(None, text.clone()).unwrap(), text.clone());

            let mut str_vm = vm_with_input("return prompt");
            prop_assert_eq!(encode(Some(&mut str_vm), text.clone()).unwrap(), text.clone());

            let mut tbl_vm = vm_with_input("return { prompt = prompt }");
            let encoded = encode(Some(&mut tbl_vm), text.clone()).unwrap();
            prop_assert!(encoded.ends_with('\n'));
            prop_assert_eq!(encoded.matches('\n').count(), 1);
            let parsed: Value = serde_json::from_str(&encoded).unwrap();
            prop_assert_eq!(parsed, json!({ "prompt": text }));
        }
    }
}
