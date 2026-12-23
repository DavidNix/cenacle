//! Run one child, draining both output streams while sending the brief.
use std::process::Stdio;

use anyhow::{Context, Result, ensure};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;

// A launcher can leave descendants holding the pipes after it exits.
#[cfg(unix)]
struct ProcessGroup(Option<rustix::process::Pid>);

#[cfg(unix)]
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        use rustix::process::{Signal, kill_process_group};
        // The group may already be gone when the caller cancels.
        if let Some(pid) = self.0 {
            let _ = kill_process_group(pid, Signal::KILL);
        }
    }
}

async fn capture(pipe: impl AsyncRead + Unpin) -> Result<Vec<u8>> {
    const LIMIT: u64 = 8 * 1024 * 1024;
    let mut bytes = Vec::new();
    pipe.take(LIMIT + 1).read_to_end(&mut bytes).await?;
    ensure!(bytes.len() as u64 <= LIMIT, "harness output exceeded 8 MiB");
    Ok(bytes)
}

pub async fn run(mut command: Command, input: String) -> Result<String> {
    #[cfg(unix)]
    command.process_group(0);
    let mut child = command
        .env("CENACLE_CHILD", "1")
        .env("NO_COLOR", "1")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .with_context(|| {
            format!(
                "starting {}",
                command.as_std().get_program().to_string_lossy()
            )
        })?;

    #[cfg(unix)]
    let mut group = ProcessGroup(
        child
            .id()
            .and_then(|id| rustix::process::Pid::from_raw(id as i32)),
    );
    let mut stdin = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let stderr = child.stderr.take().unwrap();
    let write = async move {
        let result = stdin.write_all(input.as_bytes()).await;
        drop(stdin);
        // Keep the child's diagnostics if it exits before reading the brief.
        Ok::<_, anyhow::Error>(result)
    };
    let wait = async { child.wait().await.context("waiting for harness") };
    let (sent, stdout, stderr, status) =
        tokio::try_join!(write, capture(stdout), capture(stderr), wait)?;
    #[cfg(unix)]
    group.0.take();
    if !status.success() {
        let log = String::from_utf8_lossy(&stderr);
        let last = log
            .lines()
            .rev()
            .find(|s| !s.trim().is_empty())
            .unwrap_or_default();
        anyhow::bail!("{status} {}", last.chars().take(512).collect::<String>());
    }
    sent.context("sending brief")?;
    String::from_utf8(stdout).context("harness returned invalid UTF-8")
}
