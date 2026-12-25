use std::fs;
use std::process;

use crate::core::{
    file_hash, json_escape, read_all_stdin, AkitError, ExitCode, SandboxRoot,
};

pub fn run(args: &[String], sandbox: &SandboxRoot) -> Result<String, AkitError> {
    let mut target: Option<String> = None;
    let mut use_stdin = false;
    let mut expected_hash: Option<String> = None;
    let mut if_not_exists = false;
    let mut dry_run = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--stdin" => use_stdin = true,
            "--if-not-exists" => if_not_exists = true,
            "--dry-run" => dry_run = true,
            "--expected-hash" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| {
                    AkitError::new(ExitCode::InvalidArgs, "--expected-hash requires a hash")
                })?;
                expected_hash = Some(v.clone());
            }
            flag if flag.starts_with("--") => {
                return Err(AkitError::new(
                    ExitCode::InvalidArgs,
                    format!("unknown flag '{}' for write", flag),
                )
                .with_hint("run `akit write --schema` to see valid options"));
            }
            p => {
                if target.is_none() {
                    target = Some(p.to_string());
                } else {
                    return Err(AkitError::new(
                        ExitCode::InvalidArgs,
                        format!("unexpected extra argument '{}'", p),
                    ));
                }
            }
        }
        i += 1;
    }

    let Some(raw_path) = target else {
        return Err(AkitError::new(
            ExitCode::InvalidArgs,
            "write requires <path> --stdin",
        ));
    };
    if !use_stdin {
        return Err(AkitError::new(
            ExitCode::InvalidArgs,
            "write requires --stdin to read content",
        )
        .with_hint("pass content via stdin with `--stdin`"));
    }

    let abs = sandbox.resolve_target(&raw_path)?;
    let existed = abs.exists();
    let old_bytes = if existed {
        Some(fs::read(&abs).map_err(|e| {
            AkitError::new(ExitCode::General, format!("failed to read '{}': {}", raw_path, e))
        })?)
    } else {
        None
    };
    let old_hash = old_bytes.as_ref().map(|b| file_hash(b));

    if if_not_exists && existed {
        return Err(AkitError::new(
            ExitCode::Conflict,
            format!("file '{}' already exists (--if-not-exists)", raw_path),
        )
        .with_detail(format!(
            "current_hash={}",
            old_hash.as_deref().unwrap_or("")
        ))
        .with_hint(format!(
            "use `--expected-hash {}` to overwrite safely, or `akit ed` for partial edits",
            old_hash.as_deref().unwrap_or("")
        )));
    }

    if let Some(exp) = &expected_hash {
        match &old_hash {
            None => {
                return Err(AkitError::new(
                    ExitCode::NotFound,
                    format!("file '{}' does not exist for --expected-hash {}", raw_path, exp),
                )
                .with_hint("omit --expected-hash (or use --if-not-exists) to create a new file"));
            }
            Some(cur) if cur != exp => {
                return Err(AkitError::new(
                    ExitCode::Conflict,
                    format!(
                        "hash mismatch for '{}': expected {}, current is {}",
                        raw_path, exp, cur
                    ),
                )
                .with_detail(format!("expected={}, current={}", exp, cur))
                .with_hint(format!("re-read with `akit read {}` or pass `--expected-hash {}`", raw_path, cur)));
            }
            _ => {}
        }
    }

    let new_bytes = read_all_stdin()?;
    let new_hash = file_hash(&new_bytes);
    let new_lines = std::str::from_utf8(&new_bytes)
        .map(|s| s.lines().count())
        .unwrap_or(0);

    if !dry_run {
        if let Some(parent) = abs.parent() {
            fs::create_dir_all(parent).map_err(|e| {
                AkitError::new(
                    ExitCode::General,
                    format!("failed to create parent dirs for '{}': {}", raw_path, e),
                )
            })?;
        }
        // Atomic write via sibling temp file + rename
        let file_name = abs
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "file".to_string());
        let tmp = abs.with_file_name(format!(".{}.akit.tmp.{}", file_name, process::id()));
        fs::write(&tmp, &new_bytes).map_err(|e| {
            AkitError::new(
                ExitCode::General,
                format!("failed to write temp file '{}': {}", tmp.display(), e),
            )
        })?;
        if let Err(e) = fs::rename(&tmp, &abs) {
            let _ = fs::remove_file(&tmp);
            return Err(AkitError::new(
                ExitCode::General,
                format!("atomic rename failed for '{}': {}", raw_path, e),
            ));
        }
    }

    let prev_json = match &old_hash {
        Some(h) => format!("\"{}\"", h),
        None => "null".to_string(),
    };

    Ok(format!(
        "{{\"ok\":true,\"cmd\":\"write\",\"path\":\"{}\",\"created\":{},\"dry_run\":{},\"bytes\":{},\"lines\":{},\"prev_hash\":{},\"hash\":\"{}\"}}",
        json_escape(&sandbox.display_rel(&abs)),
        !existed,
        dry_run,
        new_bytes.len(),
        new_lines,
        prev_json,
        new_hash
    ))
}
