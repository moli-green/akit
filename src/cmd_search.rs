use std::fs;
use std::path::Path;

use crate::core::{glob_match, is_binary, json_escape, line_hash, AkitError, ExitCode, SandboxRoot};

const DEFAULT_EXCLUDES: &[&str] = &[".git", "target", "node_modules", ".DS_Store"];

struct SearchHit {
    path: String,
    line: usize,
    col: usize,
    hash: String,
    text: String,
    context: Vec<String>,
}

pub fn run(args: &[String], sandbox: &SandboxRoot) -> Result<String, AkitError> {
    let mut pattern: Option<String> = None;
    let mut paths: Vec<String> = Vec::new();
    let mut glob_pat: Option<String> = None;
    let mut context_lines: usize = 0;
    let mut limit: usize = 50;
    let mut ignore_case = false;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--glob" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| {
                    AkitError::new(ExitCode::InvalidArgs, "--glob requires a pattern")
                })?;
                glob_pat = Some(v.clone());
            }
            "--context" | "-C" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| {
                    AkitError::new(ExitCode::InvalidArgs, "--context requires an integer")
                })?;
                context_lines = v.parse::<usize>().map_err(|_| {
                    AkitError::new(ExitCode::InvalidArgs, format!("invalid --context '{}'", v))
                })?;
            }
            "--limit" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| {
                    AkitError::new(ExitCode::InvalidArgs, "--limit requires an integer")
                })?;
                limit = v.parse::<usize>().map_err(|_| {
                    AkitError::new(ExitCode::InvalidArgs, format!("invalid --limit '{}'", v))
                })?;
            }
            "--ignore-case" | "-i" => ignore_case = true,
            flag if flag.starts_with("--") => {
                return Err(AkitError::new(
                    ExitCode::InvalidArgs,
                    format!("unknown flag '{}' for search", flag),
                )
                .with_hint("run `akit search --schema` to see valid options"));
            }
            arg => {
                if pattern.is_none() {
                    pattern = Some(arg.to_string());
                } else {
                    paths.push(arg.to_string());
                }
            }
        }
        i += 1;
    }

    let Some(pat) = pattern else {
        return Err(AkitError::new(
            ExitCode::InvalidArgs,
            "search requires <pattern> [paths...]",
        )
        .with_hint("example: `akit search SandboxRoot src --context 1`"));
    };
    if pat.is_empty() {
        return Err(AkitError::new(
            ExitCode::InvalidArgs,
            "search pattern cannot be empty",
        ));
    }

    if paths.is_empty() {
        paths.push(".".to_string());
    }

    let needle = if ignore_case {
        pat.to_lowercase()
    } else {
        pat.clone()
    };

    let mut hits: Vec<SearchHit> = Vec::new();
    let mut total_matches: usize = 0;

    for raw in &paths {
        let abs = sandbox.resolve_existing(raw)?;
        walk_search(
            &abs,
            &needle,
            ignore_case,
            glob_pat.as_deref(),
            context_lines,
            limit,
            sandbox,
            &mut hits,
            &mut total_matches,
        );
    }

    let truncated = total_matches > hits.len();
    let omitted = total_matches.saturating_sub(hits.len());

    let hits_json: Vec<String> = hits
        .iter()
        .map(|h| {
            let ctx_json: Vec<String> = h
                .context
                .iter()
                .map(|c| format!("\"{}\"", json_escape(c)))
                .collect();
            format!(
                "{{\"path\":\"{}\",\"line\":{},\"col\":{},\"hash\":\"{}\",\"text\":\"{}\",\"context\":[{}]}}",
                json_escape(&h.path),
                h.line,
                h.col,
                h.hash,
                json_escape(&h.text),
                ctx_json.join(",")
            )
        })
        .collect();

    Ok(format!(
        "{{\"ok\":true,\"cmd\":\"search\",\"query\":\"{}\",\"count\":{},\"limit\":{},\"truncated\":{},\"omitted\":{},\"matches\":[{}]}}",
        json_escape(&pat),
        hits.len(),
        limit,
        truncated,
        omitted,
        hits_json.join(",")
    ))
}

#[allow(clippy::too_many_arguments)]
fn walk_search(
    path: &Path,
    needle: &str,
    ignore_case: bool,
    glob_pat: Option<&str>,
    context_lines: usize,
    limit: usize,
    sandbox: &SandboxRoot,
    hits: &mut Vec<SearchHit>,
    total_matches: &mut usize,
) {
    if path.is_file() {
        search_file(
            path,
            needle,
            ignore_case,
            glob_pat,
            context_lines,
            limit,
            sandbox,
            hits,
            total_matches,
        );
        return;
    }
    let Ok(rd) = fs::read_dir(path) else {
        return;
    };
    let mut children: Vec<std::path::PathBuf> =
        rd.filter_map(|e| e.ok().map(|de| de.path())).collect();
    children.sort();
    for child in children {
        let name = child
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if DEFAULT_EXCLUDES.contains(&name.as_str()) {
            continue;
        }
        let Ok(canon) = fs::canonicalize(&child) else {
            continue;
        };
        if !canon.starts_with(&sandbox.root) {
            continue;
        }
        if canon.is_dir() {
            walk_search(
                &canon,
                needle,
                ignore_case,
                glob_pat,
                context_lines,
                limit,
                sandbox,
                hits,
                total_matches,
            );
        } else if canon.is_file() {
            search_file(
                &canon,
                needle,
                ignore_case,
                glob_pat,
                context_lines,
                limit,
                sandbox,
                hits,
                total_matches,
            );
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn search_file(
    path: &Path,
    needle: &str,
    ignore_case: bool,
    glob_pat: Option<&str>,
    context_lines: usize,
    limit: usize,
    sandbox: &SandboxRoot,
    hits: &mut Vec<SearchHit>,
    total_matches: &mut usize,
) {
    let rel = sandbox.display_rel(path);
    if let Some(pat) = glob_pat {
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if !glob_match(pat, &rel) && !glob_match(pat, &name) {
            return;
        }
    }
    let Ok(bytes) = fs::read(path) else {
        return;
    };
    if is_binary(&bytes) {
        return;
    }
    let Ok(text) = std::str::from_utf8(&bytes) else {
        return;
    };
    let lines: Vec<&str> = text.lines().collect();
    for (idx, line) in lines.iter().enumerate() {
        let pos_opt = if ignore_case {
            line.to_lowercase().find(needle)
        } else {
            line.find(needle)
        };
        if let Some(byte_pos) = pos_opt {
            *total_matches += 1;
            if hits.len() >= limit {
                continue;
            }
            let col = if ignore_case {
                byte_pos + 1
            } else {
                line[..byte_pos].chars().count() + 1
            };
            let mut ctx = Vec::new();
            if context_lines > 0 {
                let from = idx.saturating_sub(context_lines);
                let to = (idx + context_lines).min(lines.len() - 1);
                for ci in from..=to {
                    ctx.push(format!("{}:{} | {}", ci + 1, line_hash(lines[ci]), lines[ci]));
                }
            }
            hits.push(SearchHit {
                path: rel.clone(),
                line: idx + 1,
                col,
                hash: line_hash(line),
                text: (*line).to_string(),
                context: ctx,
            });
        }
    }
}
