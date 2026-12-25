use std::io::Read;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use crate::core::{json_escape, AkitError, ExitCode, SandboxRoot};

fn read_capped<R: Read>(mut reader: R, max_bytes: usize) -> (String, bool) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    let mut truncated = false;
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if buf.len() < max_bytes {
                    let take = (max_bytes - buf.len()).min(n);
                    buf.extend_from_slice(&chunk[..take]);
                    if take < n {
                        truncated = true;
                    }
                } else {
                    truncated = true;
                }
            }
            Err(_) => break,
        }
    }
    (String::from_utf8_lossy(&buf).to_string(), truncated)
}

pub fn run(args: &[String], sandbox: &SandboxRoot) -> Result<String, AkitError> {
    let mut cwd_opt: Option<String> = None;
    let mut timeout_ms: u64 = 30_000;
    let mut max_output_bytes: usize = 32_768;
    let mut env_vars: Vec<(String, String)> = Vec::new();
    let mut shell_cmd: Option<String> = None;
    let mut cmd_args: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--" => {
                cmd_args.extend_from_slice(&args[i + 1..]);
                break;
            }
            "--cwd" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| {
                    AkitError::new(ExitCode::InvalidArgs, "--cwd requires a directory")
                })?;
                cwd_opt = Some(v.clone());
            }
            "--timeout-ms" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| {
                    AkitError::new(ExitCode::InvalidArgs, "--timeout-ms requires an integer")
                })?;
                timeout_ms = v.parse::<u64>().map_err(|_| {
                    AkitError::new(ExitCode::InvalidArgs, format!("invalid --timeout-ms '{}'", v))
                })?;
            }
            "--max-output-bytes" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| {
                    AkitError::new(ExitCode::InvalidArgs, "--max-output-bytes requires an integer")
                })?;
                max_output_bytes = v.parse::<usize>().map_err(|_| {
                    AkitError::new(
                        ExitCode::InvalidArgs,
                        format!("invalid --max-output-bytes '{}'", v),
                    )
                })?;
            }
            "--env" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| {
                    AkitError::new(ExitCode::InvalidArgs, "--env requires KEY=VAL")
                })?;
                let (k, val) = v.split_once('=').ok_or_else(|| {
                    AkitError::new(ExitCode::InvalidArgs, format!("invalid --env '{}' (expected KEY=VAL)", v))
                })?;
                env_vars.push((k.to_string(), val.to_string()));
            }
            "--shell" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| {
                    AkitError::new(ExitCode::InvalidArgs, "--shell requires a command string")
                })?;
                shell_cmd = Some(v.clone());
            }
            flag if flag.starts_with("--") => {
                return Err(AkitError::new(
                    ExitCode::InvalidArgs,
                    format!("unknown flag '{}' for run", flag),
                )
                .with_hint("put target command after `--`, e.g. `akit run -- cargo check`"));
            }
            _ => {
                cmd_args.extend_from_slice(&args[i..]);
                break;
            }
        }
        i += 1;
    }

    let cwd = match cwd_opt {
        Some(c) => sandbox.resolve_existing(&c)?,
        None => sandbox.root.clone(),
    };
    if !cwd.is_dir() {
        return Err(AkitError::new(
            ExitCode::InvalidArgs,
            format!("--cwd '{}' is not a directory", cwd.display()),
        ));
    }

    let mut command = if let Some(sh) = shell_cmd {
        let mut c = Command::new("sh");
        c.arg("-c").arg(sh);
        c
    } else if let Some((prog, rest)) = cmd_args.split_first() {
        let mut c = Command::new(prog);
        c.args(rest);
        c
    } else {
        return Err(
            AkitError::new(ExitCode::InvalidArgs, "run requires `-- <cmd> [args...]` or `--shell <cmd>`")
                .with_hint("example: `akit run --timeout-ms 5000 -- cargo check`"),
        );
    };

    command
        .current_dir(&cwd)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    for (k, v) in &env_vars {
        command.env(k, v);
    }

    let start = Instant::now();
    let mut child = command.spawn().map_err(|e| {
        AkitError::new(ExitCode::General, format!("failed to spawn command: {}", e))
    })?;

    let stdout_pipe = child.stdout.take().unwrap();
    let stderr_pipe = child.stderr.take().unwrap();

    let out_handle = thread::spawn(move || read_capped(stdout_pipe, max_output_bytes));
    let err_handle = thread::spawn(move || read_capped(stderr_pipe, max_output_bytes));

    let deadline = Duration::from_millis(timeout_ms);
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if start.elapsed() >= deadline {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                thread::sleep(Duration::from_millis(10));
            }
            Err(e) => {
                return Err(AkitError::new(
                    ExitCode::General,
                    format!("error waiting for child process: {}", e),
                ));
            }
        }
    };

    let (stdout, stdout_truncated) = out_handle.join().unwrap_or_default();
    let (stderr, stderr_truncated) = err_handle.join().unwrap_or_default();
    let duration_ms = start.elapsed().as_millis();

    if timed_out {
        return Err(AkitError::new(
            ExitCode::Timeout,
            format!("command timed out after {} ms", timeout_ms),
        )
        .with_detail(format!(
            "stdout_len={}, stderr_len={}",
            stdout.len(),
            stderr.len()
        ))
        .with_hint("increase --timeout-ms or check for hanging process"));
    }

    let exit_code = status.and_then(|s| s.code()).unwrap_or(-1);
    Ok(format!(
        "{{\"ok\":true,\"cmd\":\"run\",\"cwd\":\"{}\",\"exit_code\":{},\"duration_ms\":{},\"stdout_truncated\":{},\"stderr_truncated\":{},\"stdout\":\"{}\",\"stderr\":\"{}\"}}",
        json_escape(&sandbox.display_rel(&cwd)),
        exit_code,
        duration_ms,
        stdout_truncated,
        stderr_truncated,
        json_escape(&stdout),
        json_escape(&stderr)
    ))
}
