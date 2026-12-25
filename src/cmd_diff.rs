use std::env;
use std::fs;
use std::path::Path;

use crate::core::{
    file_hash, full_hash64, is_binary, json_escape, line_hash, AkitError, ExitCode, SandboxRoot,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Op {
    Eq(usize, usize),
    Del(usize),
    Add(usize),
}

struct Hunk {
    old_start: usize,
    old_count: usize,
    new_start: usize,
    new_count: usize,
    lines: Vec<String>,
}

fn compute_ops(old: &[&str], new: &[&str]) -> Vec<Op> {
    // Trim common prefix and suffix to keep DP tiny and fast.
    let mut prefix = 0usize;
    while prefix < old.len() && prefix < new.len() && old[prefix] == new[prefix] {
        prefix += 1;
    }
    let mut suffix = 0usize;
    while suffix + prefix < old.len()
        && suffix + prefix < new.len()
        && old[old.len() - 1 - suffix] == new[new.len() - 1 - suffix]
    {
        suffix += 1;
    }

    let a = &old[prefix..old.len() - suffix];
    let b = &new[prefix..new.len() - suffix];
    let n = a.len();
    let m = b.len();

    let mut ops = Vec::with_capacity(old.len() + new.len());
    for i in 0..prefix {
        ops.push(Op::Eq(i, i));
    }

    if n * m <= 2_000_000 {
        let mut dp = vec![0u32; (n + 1) * (m + 1)];
        let w = m + 1;
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                if a[i] == b[j] {
                    dp[i * w + j] = dp[(i + 1) * w + (j + 1)] + 1;
                } else {
                    let down = dp[(i + 1) * w + j];
                    let right = dp[i * w + (j + 1)];
                    dp[i * w + j] = down.max(right);
                }
            }
        }
        let (mut i, mut j) = (0usize, 0usize);
        while i < n && j < m {
            if a[i] == b[j] {
                ops.push(Op::Eq(prefix + i, prefix + j));
                i += 1;
                j += 1;
            } else if dp[(i + 1) * w + j] >= dp[i * w + (j + 1)] {
                ops.push(Op::Del(prefix + i));
                i += 1;
            } else {
                ops.push(Op::Add(prefix + j));
                j += 1;
            }
        }
        while i < n {
            ops.push(Op::Del(prefix + i));
            i += 1;
        }
        while j < m {
            ops.push(Op::Add(prefix + j));
            j += 1;
        }
    } else {
        // Fallback for very large changed regions: replace middle block.
        for i in 0..n {
            ops.push(Op::Del(prefix + i));
        }
        for j in 0..m {
            ops.push(Op::Add(prefix + j));
        }
    }

    for k in 0..suffix {
        ops.push(Op::Eq(old.len() - suffix + k, new.len() - suffix + k));
    }
    ops
}

fn build_hunks(old: &[&str], new: &[&str], ops: &[Op], ctx: usize) -> Vec<Hunk> {
    let mut change_indices = Vec::new();
    for (idx, op) in ops.iter().enumerate() {
        if !matches!(op, Op::Eq(_, _)) {
            change_indices.push(idx);
        }
    }
    if change_indices.is_empty() {
        return Vec::new();
    }

    // Group nearby changes into ranges with `ctx` context ops.
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    for ci in change_indices {
        let s = ci.saturating_sub(ctx);
        let e = (ci + ctx).min(ops.len() - 1);
        if let Some(last) = ranges.last_mut() {
            if s <= last.1 + 1 {
                last.1 = last.1.max(e);
                continue;
            }
        }
        ranges.push((s, e));
    }

    let mut hunks = Vec::new();
    for (s, e) in ranges {
        let mut old_start: Option<usize> = None;
        let mut new_start: Option<usize> = None;
        let mut old_count = 0usize;
        let mut new_count = 0usize;
        let mut lines = Vec::new();

        for op in &ops[s..=e] {
            match *op {
                Op::Eq(oi, ni) => {
                    if old_start.is_none() {
                        old_start = Some(oi + 1);
                    }
                    if new_start.is_none() {
                        new_start = Some(ni + 1);
                    }
                    old_count += 1;
                    new_count += 1;
                    lines.push(format!("  {}:{} | {}", ni + 1, line_hash(new[ni]), new[ni]));
                }
                Op::Del(oi) => {
                    if old_start.is_none() {
                        old_start = Some(oi + 1);
                    }
                    old_count += 1;
                    lines.push(format!("- {}:{} | {}", oi + 1, line_hash(old[oi]), old[oi]));
                }
                Op::Add(ni) => {
                    if new_start.is_none() {
                        new_start = Some(ni + 1);
                    }
                    new_count += 1;
                    lines.push(format!("+ {}:{} | {}", ni + 1, line_hash(new[ni]), new[ni]));
                }
            }
        }
        hunks.push(Hunk {
            old_start: old_start.unwrap_or(1),
            old_count,
            new_start: new_start.unwrap_or(1),
            new_count,
            lines,
        });
    }
    hunks
}

fn read_text_file(path: &Path, label: &str) -> Result<String, AkitError> {
    let bytes = fs::read(path).map_err(|e| {
        AkitError::new(ExitCode::NotFound, format!("cannot read '{}': {}", label, e))
    })?;
    if is_binary(&bytes) {
        return Err(AkitError::new(
            ExitCode::InvalidArgs,
            format!("'{}' is binary (diff refuses binary files)", label),
        ));
    }
    String::from_utf8(bytes)
        .map_err(|_| AkitError::new(ExitCode::InvalidArgs, format!("'{}' is not UTF-8", label)))
}

pub fn run(args: &[String], sandbox: &SandboxRoot) -> Result<String, AkitError> {
    let mut pos: Vec<String> = Vec::new();
    let mut rev_opt: Option<usize> = None;
    let mut context: usize = 2;
    let mut limit: usize = 50;

    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--rev" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| {
                    AkitError::new(ExitCode::InvalidArgs, "--rev requires a revision number")
                })?;
                rev_opt = Some(v.parse::<usize>().map_err(|_| {
                    AkitError::new(ExitCode::InvalidArgs, format!("invalid --rev '{}'", v))
                })?);
            }
            "--context" | "-C" => {
                i += 1;
                let v = args.get(i).ok_or_else(|| {
                    AkitError::new(ExitCode::InvalidArgs, "--context requires an integer")
                })?;
                context = v.parse::<usize>().map_err(|_| {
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
            flag if flag.starts_with("--") => {
                return Err(AkitError::new(
                    ExitCode::InvalidArgs,
                    format!("unknown flag '{}' for diff", flag),
                )
                .with_hint("run `akit diff --schema` to see valid options"));
            }
            p => pos.push(p.to_string()),
        }
        i += 1;
    }

    let (old_label, new_label, old_text, new_text) = if let Some(rev) = rev_opt {
        if pos.len() != 1 {
            return Err(AkitError::new(
                ExitCode::InvalidArgs,
                "diff --rev <N> requires exactly one <file>",
            ));
        }
        let abs = sandbox.resolve_existing(&pos[0])?;
        let rel = sandbox.display_rel(&abs);
        let hist_dir = env::temp_dir()
            .join("akit-ed-history")
            .join(full_hash64(&abs.to_string_lossy()));
        let rev_path = hist_dir.join(format!("rev_{}.txt", rev));
        let old_txt = read_text_file(&rev_path, &format!("{}@rev_{}", rel, rev))
            .map_err(|_| {
                AkitError::new(
                    ExitCode::NotFound,
                    format!("no recorded ed history rev_{} for '{}'", rev, rel),
                )
                .with_hint(format!("check history with `akit ed {} history`", rel))
            })?;
        let new_txt = read_text_file(&abs, &rel)?;
        (format!("{}@rev_{}", rel, rev), rel, old_txt, new_txt)
    } else {
        if pos.len() != 2 {
            return Err(AkitError::new(
                ExitCode::InvalidArgs,
                "diff requires <file_a> <file_b> or <file> --rev <N>",
            )
            .with_hint("example: `akit diff a.rs b.rs` or `akit diff src/main.rs --rev 0`"));
        }
        let abs_a = sandbox.resolve_existing(&pos[0])?;
        let abs_b = sandbox.resolve_existing(&pos[1])?;
        let rel_a = sandbox.display_rel(&abs_a);
        let rel_b = sandbox.display_rel(&abs_b);
        let txt_a = read_text_file(&abs_a, &rel_a)?;
        let txt_b = read_text_file(&abs_b, &rel_b)?;
        (rel_a, rel_b, txt_a, txt_b)
    };

    let old_hash = file_hash(old_text.as_bytes());
    let new_hash = file_hash(new_text.as_bytes());
    let old_lines: Vec<&str> = old_text.lines().collect();
    let new_lines: Vec<&str> = new_text.lines().collect();

    let ops = compute_ops(&old_lines, &new_lines);
    let added = ops.iter().filter(|o| matches!(o, Op::Add(_))).count();
    let removed = ops.iter().filter(|o| matches!(o, Op::Del(_))).count();
    let all_hunks = build_hunks(&old_lines, &new_lines, &ops, context);
    let total_hunks = all_hunks.len();
    let kept = all_hunks.into_iter().take(limit).collect::<Vec<_>>();
    let truncated = total_hunks > kept.len();
    let omitted = total_hunks.saturating_sub(kept.len());

    let hunks_json: Vec<String> = kept
        .iter()
        .map(|h| {
            let lns: Vec<String> = h
                .lines
                .iter()
                .map(|l| format!("\"{}\"", json_escape(l)))
                .collect();
            format!(
                "{{\"old_start\":{},\"old_count\":{},\"new_start\":{},\"new_count\":{},\"lines\":[{}]}}",
                h.old_start,
                h.old_count,
                h.new_start,
                h.new_count,
                lns.join(",")
            )
        })
        .collect();

    Ok(format!(
        "{{\"ok\":true,\"cmd\":\"diff\",\"old\":\"{}\",\"new\":\"{}\",\"old_hash\":\"{}\",\"new_hash\":\"{}\",\"identical\":{},\"added\":{},\"removed\":{},\"hunk_count\":{},\"limit\":{},\"truncated\":{},\"omitted\":{},\"hunks\":[{}]}}",
        json_escape(&old_label),
        json_escape(&new_label),
        old_hash,
        new_hash,
        old_text == new_text,
        added,
        removed,
        kept.len(),
        limit,
        truncated,
        omitted,
        hunks_json.join(",")
    ))
}
