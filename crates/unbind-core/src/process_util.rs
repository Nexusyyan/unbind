use std::io::{self, ErrorKind, Read};
use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

const MAX_CAPTURED_STREAM_BYTES: u64 = 16 * 1024 * 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(25);

fn read_bounded<R: Read>(reader: Option<R>) -> Vec<u8> {
    let Some(r) = reader else {
        return Vec::new();
    };
    let mut buf = Vec::new();
    let _ = r.take(MAX_CAPTURED_STREAM_BYTES).read_to_end(&mut buf);
    buf
}

/// Spawn a child command with piped stdout/stderr and enforce an upper-bound wall-clock timeout.
/// Drains both pipes concurrently so large outputs cannot deadlock the child process, and kills
/// plus reaps the child if the deadline expires.
pub fn run_command_with_timeout(cmd: &mut Command, timeout: Duration) -> io::Result<Output> {
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;

    let stdout_pipe = child.stdout.take();
    let stderr_pipe = child.stderr.take();

    let stdout_handle = std::thread::spawn(move || read_bounded(stdout_pipe));
    let stderr_handle = std::thread::spawn(move || read_bounded(stderr_pipe));

    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait()? {
            Some(status) => break Some(status),
            None => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                let remaining = deadline.saturating_duration_since(Instant::now());
                std::thread::sleep(remaining.min(POLL_INTERVAL));
            }
        }
    };

    let stdout = stdout_handle.join().unwrap_or_default();
    let stderr = stderr_handle.join().unwrap_or_default();

    match status {
        Some(status) => Ok(Output {
            status,
            stdout,
            stderr,
        }),
        None => Err(io::Error::new(
            ErrorKind::TimedOut,
            format!("External command timed out after {}s", timeout.as_secs()),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_run_command_with_timeout_succeeds_quickly() {
        #[cfg(not(windows))]
        let mut cmd = {
            let mut c = Command::new("/bin/echo");
            c.arg("hello-timeout-guard");
            c
        };
        #[cfg(windows)]
        let mut cmd = {
            let mut c = Command::new("cmd.exe");
            c.args(["/C", "echo", "hello-timeout-guard"]);
            c
        };

        let out = run_command_with_timeout(&mut cmd, Duration::from_secs(5)).unwrap();
        assert!(out.status.success());
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(text.contains("hello-timeout-guard"));
    }

    #[test]
    fn test_run_command_with_timeout_kills_hanging_process() {
        #[cfg(not(windows))]
        let mut cmd = {
            let mut c = Command::new("/bin/sleep");
            c.arg("10");
            c
        };
        #[cfg(windows)]
        let mut cmd = {
            let mut c = Command::new("ping.exe");
            c.args(["-n", "12", "127.0.0.1"]);
            c
        };

        let started = Instant::now();
        let err = run_command_with_timeout(&mut cmd, Duration::from_millis(150)).unwrap_err();
        assert_eq!(err.kind(), ErrorKind::TimedOut);
        assert!(
            started.elapsed() < Duration::from_secs(3),
            "timed-out child should be killed promptly"
        );
    }
}
