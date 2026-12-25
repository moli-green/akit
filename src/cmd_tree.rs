use std::fs;
use std::path::Path;

use crate::core::{
    file_hash, glob_match, is_binary, json_escape, AkitError, ExitCode, SandboxRoot,
};

const DEFAULT_EXCLUDES: &[&str] = &[".git", "target", "node_modules", ".DS_Store"];

struct TreeEntry {
    path: String,
    kind: &'static str,
    size: Option<u64>,
    lines: Option<usize>,
    hash: Option<String>,
    binary: Option<bool>,
}

pub fn run(args: &[String], sandbox: &SandboxRoot) -> Result<String, AkitError> {
    let mut paths: Vec<String> = Vec::new();
    let mut max_depth: Option<usize> = None;
    let mut glob_pat: Option<String> = None;
    let mut excludes: Vec<String> = Vec::new();
    let mut use_default_excludes = true;
    let mut with_stat = false;
    let mut limit: usize = 200;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--depth" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| {
                    AkitError::new(ExitCode::InvalidArgs, "--depth requires an integer")
                })?;
                max_depth = Some(v.parse::<usize>().map_err(|_| {
                    AkitError::new(ExitCode::InvalidArgs, format!("invalid --depth '{}'", v))
                })?);
            }
            "--glob" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| {
                    AkitError::new(ExitCode::InvalidArgs, "--glob requires a pattern")
                })?;
                glob_pat = Some(v.clone());
            }
            "--exclude" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| {
                    AkitError::new(ExitCode::InvalidArgs, "--exclude requires a pattern")
                })?;
                excludes.push(v.clone());
            }
            "--no-default-exclude" => use_default_excludes = false,
            "--with-stat" => with_stat = true,
            "--limit" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| {
                    AkitError::new(ExitCode::InvalidArgs, "--limit requires an integer")
                })?;
                limit = v.parse::<usize>().map_err(|_| {
                    AkitError::new(ExitCode::InvalidArgs, format!("invalid --limit '{}'", v))
                })?;
            }
            flag if flag.starts_with("--") => {
                return Err(AkitError::new(
                    ExitCode::InvalidArgs,
                    format!("unknown flag '{}' for tree", flag),
                )
                .with_hint("run `akit tree --schema` to see valid options"));
            }
            p => paths.push(p.to_string()),
        }
        i += 1;
    }

    if paths.is_empty() {
        paths.push(".".to_string());
    }

    let mut entries: Vec<TreeEntry> = Vec::new();
    let mut total_seen: usize = 0;

    for raw in &paths {
        let abs = sandbox.resolve_existing(raw)?;
        walk(
            &abs,
            0,
            max_depth,
            glob_pat.as_deref(),
            &excludes,
            use_default_excludes,
            with_stat,
            limit,
            sandbox,
            &mut entries,
            &mut total_seen,
        )?;
    }

    let truncated = total_seen > entries.len();
    let omitted = total_seen.saturating_sub(entries.len());

    let items_json: Vec<String> = entries
        .iter()
        .map(|e| {
            let mut s = format!(
                "{{\"path\":\"{}\",\"kind\":\"{}\"",
                json_escape(&e.path),
                e.kind
            );
            if let Some(sz) = e.size {
                s.push_str(&format!(",\"size\":{}", sz));
            }
            if let Some(ln) = e.lines {
                s.push_str(&format!(",\"lines\":{}", ln));
            }
            if let Some(h) = &e.hash {
                s.push_str(&format!(",\"hash\":\"{}\"", h));
            }
            if let Some(b) = e.binary {
                s.push_str(&format!(",\"binary\":{}", b));
            }
            s.push('}');
            s
        })
        .collect();

    Ok(format!(
        "{{\"ok\":true,\"cmd\":\"tree\",\"root\":\"{}\",\"count\":{},\"limit\":{},\"truncated\":{},\"omitted\":{},\"entries\":[{}]}}",
        json_escape(&sandbox.root.to_string_lossy()),
        entries.len(),
        limit,
        truncated,
        omitted,
        items_json.join(",")
    ))
}

#[allow(clippy::too_many_arguments)]
fn walk(
    dir: &Path,
    depth: usize,
    max_depth: Option<usize>,
    glob_pat: Option<&str>,
    excludes: &[String],
    use_default_excludes: bool,
    with_stat: bool,
    limit: usize,
    sandbox: &SandboxRoot,
    entries: &mut Vec<TreeEntry>,
    total_seen: &mut usize,
) -> Result<(), AkitError> {
    if dir.is_file() {
        record_entry(dir, "file", glob_pat, with_stat, limit, sandbox, entries, total_seen);
        return Ok(());
    }
    if let Some(md) = max_depth {
        if depth > md {
            return Ok(());
        }
    }
    let read_dir = match fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(_) => return Ok(()),
    };
    let mut children: Vec<std::path::PathBuf> = read_dir
        .filter_map(|e| e.ok().map(|de| de.path()))
        .collect();
    children.sort();

    for child in children {
        let name = child
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let rel = sandbox.display_rel(&child);
        if use_default_excludes && DEFAULT_EXCLUDES.contains(&name.as_str()) {
            continue;
        }
        if excludes
            .iter()
            .any(|ex| glob_match(ex, &name) || glob_match(ex, &rel))
        {
            continue;
        }
        // Skip symlinks that escape sandbox root
        let Ok(canon) = fs::canonicalize(&child) else {
            continue;
        };
        if !canon.starts_with(&sandbox.root) {
            continue;
        }

        if canon.is_dir() {
            if glob_pat.is_none() {
                record_entry(
                    &canon,
                    "dir",
                    None,
                    false,
                    limit,
                    sandbox,
                    entries,
                    total_seen,
                );
            }
            if max_depth.map(|md| depth + 1 <= md).unwrap_or(true) {
                walk(
                    &canon,
                    depth + 1,
                    max_depth,
                    glob_pat,
                    excludes,
                    use_default_excludes,
                    with_stat,
                    limit,
                    sandbox,
                    entries,
                    total_seen,
                )?;
            }
        } else if canon.is_file() {
            record_entry(
                &canon,
                "file",
                glob_pat,
                with_stat,
                limit,
                sandbox,
                entries,
                total_seen,
            );
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn record_entry(
    path: &Path,
    kind: &'static str,
    glob_pat: Option<&str>,
    with_stat: bool,
    limit: usize,
    sandbox: &SandboxRoot,
    entries: &mut Vec<TreeEntry>,
    total_seen: &mut usize,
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
    *total_seen += 1;
    if entries.len() >= limit {
        return;
    }

    let mut entry = TreeEntry {
        path: rel,
        kind,
        size: None,
        lines: None,
        hash: None,
        binary: None,
    };
    if with_stat && kind == "file" {
        if let Ok(bytes) = fs::read(path) {
            entry.size = Some(bytes.len() as u64);
            entry.hash = Some(file_hash(&bytes));
            let bin = is_binary(&bytes);
            entry.binary = Some(bin);
            if !bin {
                if let Ok(s) = std::str::from_utf8(&bytes) {
                    entry.lines = Some(s.lines().count());
                }
            }
        }
    }
    entries.push(entry);
}
