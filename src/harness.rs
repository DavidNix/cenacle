use crate::config::{Agent, Invocation};
use serde::Serialize;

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
