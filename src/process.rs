//! Run one child, draining both output streams while sending the brief.
use std::process::Stdio;

use anyhow::{Context, Result, ensure};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
#[cfg(unix)]
use tokio::signal::unix::{Signal, SignalKind, signal};

#[cfg(unix)]
pub struct Signals {
    interrupt: Signal,
    terminate: Signal,
    hangup: Signal,
}

#[cfg(unix)]
impl Signals {
    pub fn new() -> std::io::Result<Self> {
        Ok(Self {
            interrupt: signal(SignalKind::interrupt())?,
            terminate: signal(SignalKind::terminate())?,
            hangup: signal(SignalKind::hangup())?,
        })
    }

    pub async fn recv(&mut self) -> std::io::Result<u8> {
        Ok(tokio::select! {
            _ = self.interrupt.recv() => 130,
            _ = self.terminate.recv() => 143,
            _ = self.hangup.recv() => 129,
        })
    }
}

// A launcher can leave descendants holding the pipes after it exits.
#[cfg(unix)]
struct ProcessGroup(Option<rustix::process::Pid>);

#[cfg(unix)]
impl ProcessGroup {
    fn signal(&self, signal: rustix::process::Signal) {
        // The group may already be gone when the caller cancels.
        if let Some(pid) = self.0 {
            let _ = rustix::process::kill_process_group(pid, signal);
        }
    }
}

#[cfg(unix)]
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        self.signal(rustix::process::Signal::KILL);
    }
}

async fn capture(pipe: impl AsyncRead + Unpin) -> Result<Vec<u8>> {
    const LIMIT: u64 = 8 * 1024 * 1024;
    let mut bytes = Vec::new();
    pipe.take(LIMIT + 1).read_to_end(&mut bytes).await?;
    ensure!(bytes.len() as u64 <= LIMIT, "harness output exceeded 8 MiB");
    Ok(bytes)
}

pub async fn run(
    mut command: Command,
    input: String,
    mut cancelled: tokio::sync::watch::Receiver<bool>,
) -> Result<String> {
    ensure!(!*cancelled.borrow(), "cancelled");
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
    let group = ProcessGroup(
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
    // Reap the leader independently of EOF. A surviving helper may still
    // hold any of our three pipes, even after a successful launcher exit.
    #[cfg(unix)]
    let mut group = Some(group);
    let wait = async {
        let status = child.wait().await.context("waiting for harness")?;
        #[cfg(unix)]
        drop(group.take());
        Ok::<_, anyhow::Error>(status)
    };
    let io = async { tokio::try_join!(write, capture(stdout), capture(stderr), wait) };
    let result = tokio::select! {
        output = io => output,
        _ = cancelled.changed() => {
            #[cfg(unix)]
            if let Some(group) = &group {
                group.signal(rustix::process::Signal::TERM);
                // Only cancellation has a grace period. Normal runs wait indefinitely.
                let _ = tokio::time::timeout(std::time::Duration::from_secs(1), child.wait()).await;
            }
            Err(anyhow::anyhow!("cancelled"))
        }
    };
    #[cfg(unix)]
    drop(group);
    if result.is_err() {
        // Also reap on pipe errors and forced cancellation.
        if child.id().is_some() {
            let _ = child.kill().await;
        }
    }
    let (sent, stdout, stderr, status) = result?;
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
