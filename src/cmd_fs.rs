use std::fs;
use std::path::Path;

use crate::core::{json_escape, AkitError, ExitCode, SandboxRoot};

fn copy_dir_recursive(src: &Path, dst: &Path) -> Result<usize, AkitError> {
    fs::create_dir_all(dst).map_err(|e| {
        AkitError::new(
            ExitCode::General,
            format!("failed to create dir '{}': {}", dst.display(), e),
        )
    })?;
    let mut count = 0usize;
    let rd = fs::read_dir(src).map_err(|e| {
        AkitError::new(
            ExitCode::General,
            format!("failed to read dir '{}': {}", src.display(), e),
        )
    })?;
    for entry in rd {
        let entry = entry.map_err(|e| AkitError::new(ExitCode::General, e.to_string()))?;
        let p = entry.path();
        let target = dst.join(entry.file_name());
        if p.is_dir() {
            count += copy_dir_recursive(&p, &target)?;
        } else {
            fs::copy(&p, &target).map_err(|e| {
                AkitError::new(
                    ExitCode::General,
                    format!("failed to copy '{}': {}", p.display(), e),
                )
            })?;
            count += 1;
        }
    }
    Ok(count)
}

pub fn run(args: &[String], sandbox: &SandboxRoot) -> Result<String, AkitError> {
    let Some((sub, rest)) = args.split_first() else {
        return Err(
            AkitError::new(ExitCode::InvalidArgs, "fs requires a subcommand: mkdir|mv|cp|rm")
                .with_hint("run `akit fs --schema` to see usage"),
        );
    };

    let mut recursive = false;
    let mut overwrite = false;
    let mut dry_run = false;
    let mut pos: Vec<String> = Vec::new();

    for a in rest {
        match a.as_str() {
            "--recursive" | "-r" => recursive = true,
            "--overwrite" => overwrite = true,
            "--dry-run" => dry_run = true,
            flag if flag.starts_with("--") => {
                return Err(AkitError::new(
                    ExitCode::InvalidArgs,
                    format!("unknown flag '{}' for fs {}", flag, sub),
                ));
            }
            p => pos.push(p.to_string()),
        }
    }

    match sub.as_str() {
        "mkdir" => {
            if pos.is_empty() {
                return Err(AkitError::new(
                    ExitCode::InvalidArgs,
                    "fs mkdir requires at least one <path>",
                ));
            }
            let mut created: Vec<String> = Vec::new();
            for raw in &pos {
                let abs = sandbox.resolve_target(raw)?;
                if !dry_run {
                    fs::create_dir_all(&abs).map_err(|e| {
                        AkitError::new(
                            ExitCode::General,
                            format!("mkdir '{}' failed: {}", raw, e),
                        )
                    })?;
                }
                created.push(format!("\"{}\"", json_escape(&sandbox.display_rel(&abs))));
            }
            Ok(format!(
                "{{\"ok\":true,\"cmd\":\"fs\",\"op\":\"mkdir\",\"dry_run\":{},\"paths\":[{}]}}",
                dry_run,
                created.join(",")
            ))
        }
        "mv" => {
            if pos.len() != 2 {
                return Err(AkitError::new(
                    ExitCode::InvalidArgs,
                    "fs mv requires <src> <dst>",
                ));
            }
            let src = sandbox.resolve_existing(&pos[0])?;
            if src == sandbox.root {
                return Err(AkitError::new(
                    ExitCode::BoundaryViolation,
                    "cannot move sandbox root itself",
                ));
            }
            let dst = sandbox.resolve_target(&pos[1])?;
            if dst.exists() && !overwrite {
                return Err(AkitError::new(
                    ExitCode::Conflict,
                    format!("destination '{}' already exists", pos[1]),
                )
                .with_hint("pass --overwrite to replace existing destination"));
            }
            if !dry_run {
                if let Some(parent) = dst.parent() {
                    fs::create_dir_all(parent).map_err(|e| {
                        AkitError::new(ExitCode::General, format!("failed to create parent: {}", e))
                    })?;
                }
                fs::rename(&src, &dst).map_err(|e| {
                    AkitError::new(
                        ExitCode::General,
                        format!("mv '{}' -> '{}' failed: {}", pos[0], pos[1], e),
                    )
                })?;
            }
            Ok(format!(
                "{{\"ok\":true,\"cmd\":\"fs\",\"op\":\"mv\",\"dry_run\":{},\"src\":\"{}\",\"dst\":\"{}\"}}",
                dry_run,
                json_escape(&sandbox.display_rel(&src)),
                json_escape(&sandbox.display_rel(&dst))
            ))
        }
        "cp" => {
            if pos.len() != 2 {
                return Err(AkitError::new(
                    ExitCode::InvalidArgs,
                    "fs cp requires <src> <dst>",
                ));
            }
            let src = sandbox.resolve_existing(&pos[0])?;
            let dst = sandbox.resolve_target(&pos[1])?;
            if src.is_dir() && !recursive {
                return Err(AkitError::new(
                    ExitCode::InvalidArgs,
                    format!("'{}' is a directory; pass --recursive to copy", pos[0]),
                ));
            }
            if dst.exists() && !overwrite {
                return Err(AkitError::new(
                    ExitCode::Conflict,
                    format!("destination '{}' already exists", pos[1]),
                )
                .with_hint("pass --overwrite to replace existing destination"));
            }
            let mut files_copied = 1usize;
            if !dry_run {
                if src.is_dir() {
                    files_copied = copy_dir_recursive(&src, &dst)?;
                } else {
                    if let Some(parent) = dst.parent() {
                        fs::create_dir_all(parent).map_err(|e| {
                            AkitError::new(
                                ExitCode::General,
                                format!("failed to create parent: {}", e),
                            )
                        })?;
                    }
                    fs::copy(&src, &dst).map_err(|e| {
                        AkitError::new(
                            ExitCode::General,
                            format!("cp '{}' -> '{}' failed: {}", pos[0], pos[1], e),
                        )
                    })?;
                }
            }
            Ok(format!(
                "{{\"ok\":true,\"cmd\":\"fs\",\"op\":\"cp\",\"dry_run\":{},\"src\":\"{}\",\"dst\":\"{}\",\"files\":{}}}",
                dry_run,
                json_escape(&sandbox.display_rel(&src)),
                json_escape(&sandbox.display_rel(&dst)),
                files_copied
            ))
        }
        "rm" => {
            if pos.is_empty() {
                return Err(AkitError::new(
                    ExitCode::InvalidArgs,
                    "fs rm requires at least one <path>",
                ));
            }
            let mut removed: Vec<String> = Vec::new();
            for raw in &pos {
                let abs = sandbox.resolve_existing(raw)?;
                if abs == sandbox.root {
                    return Err(AkitError::new(
                        ExitCode::BoundaryViolation,
                        "refusing to delete sandbox root itself",
                    ));
                }
                if abs.is_dir() && !recursive {
                    return Err(AkitError::new(
                        ExitCode::InvalidArgs,
                        format!("'{}' is a directory; pass --recursive to remove", raw),
                    )
                    .with_hint("use `--recursive --dry-run` first to preview"));
                }
                if !dry_run {
                    if abs.is_dir() {
                        fs::remove_dir_all(&abs).map_err(|e| {
                            AkitError::new(
                                ExitCode::General,
                                format!("rm -r '{}' failed: {}", raw, e),
                            )
                        })?;
                    } else {
                        fs::remove_file(&abs).map_err(|e| {
                            AkitError::new(
                                ExitCode::General,
                                format!("rm '{}' failed: {}", raw, e),
                            )
                        })?;
                    }
                }
                removed.push(format!("\"{}\"", json_escape(&sandbox.display_rel(&abs))));
            }
            Ok(format!(
                "{{\"ok\":true,\"cmd\":\"fs\",\"op\":\"rm\",\"dry_run\":{},\"removed\":[{}]}}",
                dry_run,
                removed.join(",")
            ))
        }
        other => Err(AkitError::new(
            ExitCode::InvalidArgs,
            format!("unknown fs subcommand '{}'", other),
        )
        .with_hint("valid subcommands: mkdir, mv, cp, rm")),
    }
}
