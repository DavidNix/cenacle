//! Run the configured argv verbatim and adapt headless input and output.

use anyhow::{Result, ensure};
use serde::Serialize;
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
        let answer = process::run(cmd, prompt).await?;
        ensure!(!answer.trim().is_empty(), "empty answer");
        Ok(answer)
    }
}
