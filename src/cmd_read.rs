use std::fs;

use crate::core::{
    file_hash, is_binary, json_escape, line_hash, AkitError, ExitCode, SandboxRoot,
};

struct ReadSpec {
    path: String,
    start: Option<usize>,
    end: Option<usize>,
}

fn parse_read_spec(raw: &str) -> Result<ReadSpec, AkitError> {
    // Support `path`, `path:start-end`, or `path:start`
    if let Some((p, range_str)) = raw.rsplit_once(':') {
        if !p.is_empty() && !range_str.is_empty() && range_str.chars().all(|c| c.is_ascii_digit() || c == '-') {
            if let Some((s_str, e_str)) = range_str.split_once('-') {
                let start = if s_str.is_empty() {
                    Some(1)
                } else {
                    Some(s_str.parse::<usize>().map_err(|_| {
                        AkitError::new(ExitCode::InvalidArgs, format!("invalid start line in '{}'", raw))
                    })?)
                };
                let end = if e_str.is_empty() {
                    None
                } else {
                    Some(e_str.parse::<usize>().map_err(|_| {
                        AkitError::new(ExitCode::InvalidArgs, format!("invalid end line in '{}'", raw))
                    })?)
                };
                return Ok(ReadSpec {
                    path: p.to_string(),
                    start,
                    end,
                });
            } else {
                let line = range_str.parse::<usize>().map_err(|_| {
                    AkitError::new(ExitCode::InvalidArgs, format!("invalid line number in '{}'", raw))
                })?;
                return Ok(ReadSpec {
                    path: p.to_string(),
                    start: Some(line),
                    end: Some(line),
                });
            }
        }
    }
    Ok(ReadSpec {
        path: raw.to_string(),
        start: None,
        end: None,
    })
}

pub fn run(args: &[String], sandbox: &SandboxRoot) -> Result<String, AkitError> {
    let mut specs: Vec<ReadSpec> = Vec::new();
    let mut limit: usize = 200;
    let mut max_bytes: usize = 65536;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--limit" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| {
                    AkitError::new(ExitCode::InvalidArgs, "--limit requires an integer")
                })?;
                limit = v.parse::<usize>().map_err(|_| {
                    AkitError::new(ExitCode::InvalidArgs, format!("invalid --limit '{}'", v))
                })?;
            }
            "--max-bytes" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| {
                    AkitError::new(ExitCode::InvalidArgs, "--max-bytes requires an integer")
                })?;
                max_bytes = v.parse::<usize>().map_err(|_| {
                    AkitError::new(ExitCode::InvalidArgs, format!("invalid --max-bytes '{}'", v))
                })?;
            }
            flag if flag.starts_with("--") => {
                return Err(AkitError::new(
                    ExitCode::InvalidArgs,
                    format!("unknown flag '{}' for read", flag),
                )
                .with_hint("run `akit read --schema` to see valid options"));
            }
            raw => specs.push(parse_read_spec(raw)?),
        }
        i += 1;
    }

    if specs.is_empty() {
        return Err(
            AkitError::new(ExitCode::InvalidArgs, "read requires at least one <path[:start-end]>")
                .with_hint("example: `akit read src/main.rs:1-40 Cargo.toml`"),
        );
    }

    let mut files_json: Vec<String> = Vec::new();
    let mut any_truncated = false;

    for spec in &specs {
        let abs = sandbox.resolve_existing(&spec.path)?;
        if abs.is_dir() {
            return Err(AkitError::new(
                ExitCode::InvalidArgs,
                format!("'{}' is a directory, not a file", spec.path),
            )
            .with_hint("use `akit tree` to list directory contents"));
        }
        let bytes = fs::read(&abs).map_err(|e| {
            AkitError::new(ExitCode::General, format!("failed to read '{}': {}", spec.path, e))
        })?;
        if is_binary(&bytes) {
            return Err(AkitError::new(
                ExitCode::InvalidArgs,
                format!("'{}' appears to be a binary file (read refuses binary)", spec.path),
            )
            .with_detail(format!("size={} bytes, hash={}", bytes.len(), file_hash(&bytes))));
        }

        let text = String::from_utf8(bytes).map_err(|_| {
            AkitError::new(ExitCode::InvalidArgs, format!("'{}' is not valid UTF-8", spec.path))
        })?;
        let fhash = file_hash(text.as_bytes());
        let all_lines: Vec<&str> = text.lines().collect();
        let total_lines = all_lines.len();

        let start = spec.start.unwrap_or(1).max(1);
        let req_end = spec.end.unwrap_or(total_lines).min(total_lines);

        let mut out_lines: Vec<String> = Vec::new();
        let mut used_bytes: usize = 0;
        let mut actual_end = start.saturating_sub(1);
        let mut truncated = false;

        if start <= req_end && total_lines > 0 {
            for ln in start..=req_end {
                if out_lines.len() >= limit {
                    truncated = true;
                    break;
                }
                let raw_line = all_lines[ln - 1];
                let formatted = format!("{}:{} | {}", ln, line_hash(raw_line), raw_line);
                if !out_lines.is_empty() && used_bytes + formatted.len() > max_bytes {
                    truncated = true;
                    break;
                }
                used_bytes += formatted.len();
                out_lines.push(format!("\"{}\"", json_escape(&formatted)));
                actual_end = ln;
            }
        }
        let omitted = if req_end >= actual_end {
            req_end - actual_end
        } else {
            0
        };
        if truncated {
            any_truncated = true;
        }

        files_json.push(format!(
            "{{\"path\":\"{}\",\"hash\":\"{}\",\"size\":{},\"total_lines\":{},\"start_line\":{},\"end_line\":{},\"truncated\":{},\"omitted\":{},\"lines\":[{}]}}",
            json_escape(&sandbox.display_rel(&abs)),
            fhash,
            text.len(),
            total_lines,
            if total_lines == 0 { 0 } else { start },
            actual_end,
            truncated,
            omitted,
            out_lines.join(",")
        ));
    }

    Ok(format!(
        "{{\"ok\":true,\"cmd\":\"read\",\"count\":{},\"limit\":{},\"truncated\":{},\"files\":[{}]}}",
        files_json.len(),
        limit,
        any_truncated,
        files_json.join(",")
    ))
}
