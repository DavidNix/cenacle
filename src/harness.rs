//! Run the configured argv verbatim and adapt headless input and output.

use anyhow::{Context, Result, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::process::Command;

use crate::config::{Agent, Invocation};
use crate::process;

// The same resolved call is used for dry runs and for execution.
#[derive(Serialize)]
pub struct Call {
    pub harness: String,
    #[serde(flatten)]
    pub invocation: Invocation,
    #[serde(skip_serializing_if = "Option::is_none")]
    instructions: Option<String>,
    writes: bool,
}

impl Agent {
    pub fn prepare(self) -> Call {
        Call {
            harness: self.harness,
            invocation: self.command,
            instructions: self.instructions,
            writes: self.writes,
        }
    }
}

impl Invocation {
    fn flag(&self, name: &str, value: &str) -> bool {
        let args = &self.argv[1..];
        args.windows(2)
            .any(|pair| pair[0] == name && pair[1] == value)
            || args
                .iter()
                .any(|arg| arg.split_once('=') == Some((name, value)))
    }
}

impl Call {
    pub async fn ask(&self, brief: &str) -> Result<String> {
        let argv = &self.invocation.argv;
        let mut cmd = Command::new(&argv[0]);
        cmd.args(&argv[1..]);
        let prompt = match &self.instructions {
            Some(text) => format!(
                "{text}\nDo not delegate or invoke council. Return your answer to the main agent.\nTask and context:\n{brief}"
            ),
            None => brief.to_owned(),
        };
        let input =
            if self.harness == "agy" && self.invocation.flag("--input-format", "stream-json") {
                json!({"event":"user","message":{"content":prompt}}).to_string() + "\n"
            } else {
                prompt
            };
        let output = process::run(cmd, input).await?;
        let answer = match self.harness.as_str() {
            "agy" if self.invocation.flag("--output-format", "stream-json") => agy_answer(&output)?,
            "claude" if self.invocation.flag("--output-format", "json") => {
                let result: Value = serde_json::from_str(&output).context("invalid Claude JSON")?;
                ensure!(
                    result["is_error"] != true,
                    "Claude reported an error: {}",
                    result["result"]
                );
                result["result"]
                    .as_str()
                    .context("missing Claude result")?
                    .to_owned()
            }
            _ => output,
        };
        ensure!(!answer.trim().is_empty(), "empty answer");
        Ok(answer)
    }
}

fn agy_answer(output: &str) -> Result<String> {
    let line = output
        .lines()
        .rev()
        .find(|l| !l.trim().is_empty())
        .context("no agy events")?;
    let event: Value = serde_json::from_str(line).context("invalid agy JSON")?;
    ensure!(event["event"] == "result", "missing final agy result");
    let result = &event["result"];
    ensure!(
        result["status"] == "SUCCESS",
        "agy failed: {}",
        result["error"]
    );
    Ok(result["response"]
        .as_str()
        .context("missing agy response")?
        .to_owned())
}
