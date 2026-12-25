use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::core::{
    file_hash, full_hash64, json_escape, line_hash, read_all_stdin, short_hash, AkitError,
    ExitCode, SandboxRoot,
};
use crate::ed_lang::{check_syntax, extract_items, ItemSpan, Lang};

enum LineAnchor<'a> {
    Absolute(usize, Option<&'a str>),
    Relative(usize, Option<&'a str>),
    HashOnly(&'a str),
}

fn parse_line_anchor(s: &str) -> Result<LineAnchor<'_>, AkitError> {
    if let Some(h) = s.strip_prefix(':') {
        if h.is_empty() {
            return Err(AkitError::new(
                ExitCode::InvalidArgs,
                "empty hash-only line anchor ':'",
            ));
        }
        return Ok(LineAnchor::HashOnly(h));
    }
    if let Some(rest) = s.strip_prefix('+') {
        if let Some((off_s, h)) = rest.split_once(':') {
            let off = off_s.parse::<usize>().map_err(|_| {
                AkitError::new(
                    ExitCode::InvalidArgs,
                    format!("invalid relative line anchor '{}'", s),
                )
            })?;
            return Ok(LineAnchor::Relative(off, Some(h)));
        } else {
            let off = rest.parse::<usize>().map_err(|_| {
                AkitError::new(
                    ExitCode::InvalidArgs,
                    format!("invalid relative line anchor '{}'", s),
                )
            })?;
            return Ok(LineAnchor::Relative(off, None));
        }
    }
    if let Some((l, h)) = s.split_once(':') {
        let line = l.parse::<usize>().map_err(|_| {
            AkitError::new(ExitCode::InvalidArgs, format!("invalid line anchor '{}'", s))
        })?;
        Ok(LineAnchor::Absolute(line, Some(h)))
    } else {
        let line = s.parse::<usize>().map_err(|_| {
            AkitError::new(ExitCode::InvalidArgs, format!("invalid line number '{}'", s))
        })?;
        Ok(LineAnchor::Absolute(line, None))
    }
}

fn resolve_line_anchor(
    anchor: &LineAnchor<'_>,
    f: &ItemSpan,
    lines: &[&str],
) -> Result<usize, AkitError> {
    match anchor {
        LineAnchor::Absolute(line, hash_opt) => {
            if *line < f.start_line || *line > f.end_line {
                return Err(AkitError::new(
                    ExitCode::InvalidArgs,
                    format!(
                        "line L{} is outside {} (L{}..{})",
                        line, f.name, f.start_line, f.end_line
                    ),
                )
                .with_hint("use +offset:hash or :hash for drift-free anchors"));
            }
            let rel = *line - f.start_line;
            if let Some(expected) = hash_opt {
                let actual = line_hash(lines[rel]);
                if actual != *expected {
                    return Err(AkitError::new(
                        ExitCode::Conflict,
                        format!(
                            "line {} hash mismatch: expected {}, actual {}",
                            line, expected, actual
                        ),
                    )
                    .with_detail(lines[rel].trim().to_string())
                    .with_hint(format!("use {}:{} or re-show {}", line, actual, f.name)));
                }
            }
            Ok(rel)
        }
        LineAnchor::Relative(off, hash_opt) => {
            if *off >= lines.len() {
                return Err(AkitError::new(
                    ExitCode::InvalidArgs,
                    format!(
                        "relative line +{} is outside {} ({} lines)",
                        off,
                        f.name,
                        lines.len()
                    ),
                ));
            }
            if let Some(expected) = hash_opt {
                let actual = line_hash(lines[*off]);
                if actual != *expected {
                    return Err(AkitError::new(
                        ExitCode::Conflict,
                        format!(
                            "line +{} (L{}) hash mismatch: expected {}, actual {}",
                            off,
                            f.start_line + off,
                            expected,
                            actual
                        ),
                    )
                    .with_detail(lines[*off].trim().to_string())
                    .with_hint(format!("use +{}:{}", off, actual)));
                }
            }
            Ok(*off)
        }
        LineAnchor::HashOnly(expected) => {
            let matches: Vec<usize> = lines
                .iter()
                .enumerate()
                .filter(|(_, l)| line_hash(l) == *expected)
                .map(|(i, _)| i)
                .collect();
            match matches.len() {
                0 => Err(AkitError::new(
                    ExitCode::NotFound,
                    format!(
                        "no line with hash ':{}' in {} (L{}..{})",
                        expected, f.name, f.start_line, f.end_line
                    ),
                )),
                1 => Ok(matches[0]),
                _ => {
                    let lns: Vec<String> = matches
                        .iter()
                        .map(|i| format!("L{}/+{}", f.start_line + i, i))
                        .collect();
                    Err(AkitError::new(
                        ExitCode::Conflict,
                        format!("line hash ':{}' is ambiguous in {}", expected, f.name),
                    )
                    .with_detail(format!("matches: {}", lns.join(", ")))
                    .with_hint("disambiguate with +offset:hash or line:hash"))
                }
            }
        }
    }
}

fn parse_replace_text_block(body: &str) -> Result<(String, String), AkitError> {
    let mut mode = 0u8; // 0=before, 1=target, 2=replace, 3=done
    let mut target_lines: Vec<&str> = Vec::new();
    let mut replace_lines: Vec<&str> = Vec::new();
    for line in body.lines() {
        if mode == 0 && line == "<<<TARGET" {
            mode = 1;
        } else if mode == 1 && line == "===REPLACE" {
            mode = 2;
        } else if mode == 2 && line == ">>>" {
            mode = 3;
            break;
        } else if mode == 1 {
            target_lines.push(line);
        } else if mode == 2 {
            replace_lines.push(line);
        }
    }
    if mode != 3 {
        return Err(AkitError::new(
            ExitCode::InvalidArgs,
            "invalid replace-text format",
        )
        .with_hint("expected:\n<<<TARGET\nold\n===REPLACE\nnew\n>>>"));
    }
    let target = target_lines.join("\n");
    if target.is_empty() {
        return Err(AkitError::new(
            ExitCode::InvalidArgs,
            "replace-text TARGET cannot be empty",
        ));
    }
    Ok((target, replace_lines.join("\n")))
}

fn history_dir_for(path: &Path) -> PathBuf {
    let id = full_hash64(&path.to_string_lossy());
    env::temp_dir().join("akit-ed-history").join(id)
}

struct HistoryMeta {
    cursor: usize,
    entries: Vec<String>,
}

fn load_history(dir: &Path) -> HistoryMeta {
    let Ok(meta_txt) = fs::read_to_string(dir.join("meta.txt")) else {
        return HistoryMeta {
            cursor: 0,
            entries: Vec::new(),
        };
    };
    let mut lines = meta_txt.lines();
    let cursor = lines
        .next()
        .and_then(|s| s.parse::<usize>().ok())
        .unwrap_or(0);
    let entries: Vec<String> = lines.map(|s| s.to_string()).collect();
    HistoryMeta { cursor, entries }
}

fn save_history_meta(dir: &Path, meta: &HistoryMeta) -> Result<(), AkitError> {
    fs::create_dir_all(dir).map_err(|e| {
        AkitError::new(
            ExitCode::General,
            format!("failed to create history dir: {}", e),
        )
    })?;
    let mut out = format!("{}\n", meta.cursor);
    for e in &meta.entries {
        out.push_str(e);
        out.push('\n');
    }
    fs::write(dir.join("meta.txt"), out)
        .map_err(|e| AkitError::new(ExitCode::General, format!("failed to save history: {}", e)))
}

fn record_history(path: &Path, prev: &str, next: &str, desc: &str) -> Result<usize, AkitError> {
    let dir = history_dir_for(path);
    fs::create_dir_all(&dir).map_err(|e| {
        AkitError::new(
            ExitCode::General,
            format!("failed to create history dir: {}", e),
        )
    })?;
    let mut meta = load_history(&dir);
    if meta.entries.is_empty() {
        fs::write(dir.join("rev_0.txt"), prev).map_err(|e| {
            AkitError::new(ExitCode::General, format!("failed to write rev_0: {}", e))
        })?;
        meta.entries.push("initial".to_string());
        meta.cursor = 0;
    } else {
        meta.entries.truncate(meta.cursor + 1);
    }
    let next_rev = meta.entries.len();
    fs::write(dir.join(format!("rev_{}.txt", next_rev)), next).map_err(|e| {
        AkitError::new(
            ExitCode::General,
            format!("failed to write rev_{}: {}", next_rev, e),
        )
    })?;
    meta.entries.push(desc.replace('\n', " "));
    meta.cursor = next_rev;
    save_history_meta(&dir, &meta)?;
    Ok(next_rev)
}

fn format_context_lines(src: &str, center_start: usize, center_end: usize) -> (Vec<String>, usize) {
    const MAX_CTX_LINES: usize = 14;
    const EDGE_LINES: usize = 6;
    let all: Vec<&str> = src.lines().collect();
    if all.is_empty() {
        return (Vec::new(), 0);
    }
    let from = center_start.saturating_sub(2).max(1);
    let to = (center_end + 2).min(all.len());
    if from > to {
        return (Vec::new(), 0);
    }
    let total = to - from + 1;
    let mut out = Vec::new();
    if total <= MAX_CTX_LINES {
        for ln in from..=to {
            let txt = all[ln - 1];
            out.push(format!("{}:{} | {}", ln, line_hash(txt), txt));
        }
        (out, 0)
    } else {
        for ln in from..(from + EDGE_LINES) {
            let txt = all[ln - 1];
            out.push(format!("{}:{} | {}", ln, line_hash(txt), txt));
        }
        for ln in (to + 1 - EDGE_LINES)..=to {
            let txt = all[ln - 1];
            out.push(format!("{}:{} | {}", ln, line_hash(txt), txt));
        }
        (out, total - EDGE_LINES * 2)
    }
}

struct Editor {
    abs_path: PathBuf,
    rel_path: String,
    lang: Lang,
    disk_content: String,
    content: String,
    rev: usize,
}

impl Editor {
    fn open(raw_path: &str, sandbox: &SandboxRoot) -> Result<Self, AkitError> {
        let abs_path = sandbox.resolve_existing(raw_path)?;
        let content = fs::read_to_string(&abs_path).map_err(|e| {
            AkitError::new(
                ExitCode::General,
                format!("could not read '{}': {}", raw_path, e),
            )
        })?;
        let rev = load_history(&history_dir_for(&abs_path)).cursor;
        let lang = Lang::from_path(&abs_path);
        Ok(Self {
            rel_path: sandbox.display_rel(&abs_path),
            abs_path,
            lang,
            disk_content: content.clone(),
            content,
            rev,
        })
    }

    fn items(&self) -> Vec<ItemSpan> {
        extract_items(self.lang, &self.content, &self.rel_path)
    }

    fn check_expected_hash(&self, expected: Option<&str>) -> Result<(), AkitError> {
        if let Some(exp) = expected {
            let cur = file_hash(self.disk_content.as_bytes());
            if cur != exp {
                return Err(AkitError::new(
                    ExitCode::Conflict,
                    format!(
                        "file_hash mismatch for '{}': expected {}, current is {}",
                        self.rel_path, exp, cur
                    ),
                )
                .with_detail(format!("expected={}, current={}", exp, cur))
                .with_hint(format!("pass `--expected-hash {}` or re-read file", cur)));
            }
        }
        Ok(())
    }

    fn resolve_target(&self, selector: &str) -> Result<ItemSpan, AkitError> {
        let items = self.items();
        if let Some(num) = selector.strip_prefix('#') {
            let idx = num.parse::<usize>().map_err(|_| {
                AkitError::new(
                    ExitCode::InvalidArgs,
                    format!("invalid item index '{}'", selector),
                )
            })?;
            return items.into_iter().nth(idx).ok_or_else(|| {
                AkitError::new(
                    ExitCode::NotFound,
                    format!("item index #{} out of range", idx),
                )
            });
        }
        if let Some(h) = selector.strip_prefix('@') {
            let matches: Vec<ItemSpan> = items.into_iter().filter(|f| f.hash == h).collect();
            return match matches.len() {
                0 => Err(AkitError::new(
                    ExitCode::Conflict,
                    format!("no item with hash '@{}'", h),
                )
                .with_hint("stale anchor? run `akit ed <file> outline`")),
                1 => Ok(matches[0].clone()),
                _ => Err(AkitError::new(
                    ExitCode::Conflict,
                    format!("hash '@{}' is ambiguous", h),
                )
                .with_hint("disambiguate with name@hash or #idx")),
            };
        }
        if let Some((name_part, hash_part)) = selector.split_once('@') {
            let matches: Vec<ItemSpan> = items
                .into_iter()
                .filter(|f| f.name == name_part)
                .collect();
            if matches.is_empty() {
                return Err(AkitError::new(
                    ExitCode::NotFound,
                    format!("no definition named '{}'", name_part),
                ));
            }
            for f in &matches {
                if f.hash == hash_part {
                    return Ok(f.clone());
                }
            }
            return Err(AkitError::new(
                ExitCode::Conflict,
                format!(
                    "hash mismatch for '{}': expected @{}, current is @{}",
                    name_part, hash_part, matches[0].hash
                ),
            )
            .with_detail(format!("L{}..{}", matches[0].start_line, matches[0].end_line))
            .with_hint(format!("use {}@{}", name_part, matches[0].hash)));
        }
        let matches: Vec<ItemSpan> = items.into_iter().filter(|f| f.name == selector).collect();
        match matches.len() {
            0 => Err(AkitError::new(
                ExitCode::NotFound,
                format!("no definition named '{}'", selector),
            )),
            1 => Ok(matches[0].clone()),
            _ => {
                let cands: Vec<String> = matches
                    .iter()
                    .map(|m| format!("{}@{} ({})", m.name, m.hash, m.kind))
                    .collect();
                Err(AkitError::new(
                    ExitCode::Conflict,
                    format!("multiple definitions named '{}'", selector),
                )
                .with_detail(cands.join(", "))
                .with_hint("disambiguate with name@hash or #idx"))
            }
        }
    }

    fn cmd_outline(&self) -> String {
        let items = self.items();
        let line_count = self.content.lines().count();
        let out: Vec<String> = items
            .iter()
            .map(|f| {
                format!(
                    "{{\"idx\":{},\"hash\":\"{}\",\"start_line\":{},\"end_line\":{},\"kind\":\"{}\",\"name\":\"{}\"}}",
                    f.idx,
                    f.hash,
                    f.start_line,
                    f.end_line,
                    json_escape(&f.kind),
                    json_escape(&f.name)
                )
            })
            .collect();
        format!(
            "{{\"ok\":true,\"cmd\":\"ed\",\"op\":\"outline\",\"path\":\"{}\",\"file_hash\":\"{}\",\"lang\":\"{}\",\"lines\":{},\"rev\":{},\"items\":[{}]}}",
            json_escape(&self.rel_path),
            file_hash(self.content.as_bytes()),
            self.lang.as_str(),
            line_count,
            self.rev,
            out.join(",")
        )
    }

    fn cmd_show(&self, selector: &str) -> Result<String, AkitError> {
        let f = self.resolve_target(selector)?;
        let text = &self.content[f.start_byte..f.end_byte];
        let lines: Vec<String> = text
            .lines()
            .enumerate()
            .map(|(off, l)| {
                let s = format!("{}:{} | {}", f.start_line + off, line_hash(l), l);
                format!("\"{}\"", json_escape(&s))
            })
            .collect();
        Ok(format!(
            "{{\"ok\":true,\"cmd\":\"ed\",\"op\":\"show\",\"path\":\"{}\",\"lang\":\"{}\",\"idx\":{},\"kind\":\"{}\",\"name\":\"{}\",\"hash\":\"{}\",\"start_line\":{},\"end_line\":{},\"lines\":[{}]}}",
            json_escape(&self.rel_path),
            self.lang.as_str(),
            f.idx,
            json_escape(&f.kind),
            json_escape(&f.name),
            f.hash,
            f.start_line,
            f.end_line,
            lines.join(",")
        ))
    }

    fn cmd_show_lines(&self, start: usize, end: usize) -> Result<String, AkitError> {
        let all: Vec<&str> = self.content.lines().collect();
        let total = all.len();
        if start == 0 || start > end {
            return Err(AkitError::new(
                ExitCode::InvalidArgs,
                format!("invalid 1-indexed line range {}..{}", start, end),
            ));
        }
        let actual_end = end.min(total);
        let mut lines = Vec::new();
        if start <= actual_end {
            for ln in start..=actual_end {
                let s = format!("{}:{} | {}", ln, line_hash(all[ln - 1]), all[ln - 1]);
                lines.push(format!("\"{}\"", json_escape(&s)));
            }
        }
        Ok(format!(
            "{{\"ok\":true,\"cmd\":\"ed\",\"op\":\"show-lines\",\"path\":\"{}\",\"file_hash\":\"{}\",\"lang\":\"{}\",\"total_lines\":{},\"start_line\":{},\"end_line\":{},\"lines\":[{}]}}",
            json_escape(&self.rel_path),
            file_hash(self.content.as_bytes()),
            self.lang.as_str(),
            total,
            start,
            actual_end,
            lines.join(",")
        ))
    }

    fn cmd_find(&self, needle: &str) -> String {
        let items = self.items();
        let mut hits = Vec::new();
        for f in &items {
            if f.kind == "impl" || f.kind == "class" {
                continue;
            }
            let text = &self.content[f.start_byte..f.end_byte];
            if text.contains(needle) {
                let matched: Vec<String> = text
                    .lines()
                    .enumerate()
                    .filter(|(_, l)| l.contains(needle))
                    .map(|(off, l)| {
                        let s = format!("{}:{} | {}", f.start_line + off, line_hash(l), l.trim());
                        format!("\"{}\"", json_escape(&s))
                    })
                    .collect();
                hits.push(format!(
                    "{{\"idx\":{},\"hash\":\"{}\",\"kind\":\"{}\",\"name\":\"{}\",\"matches\":[{}]}}",
                    f.idx,
                    f.hash,
                    json_escape(&f.kind),
                    json_escape(&f.name),
                    matched.join(",")
                ));
            }
        }
        format!(
            "{{\"ok\":true,\"cmd\":\"ed\",\"op\":\"find\",\"path\":\"{}\",\"lang\":\"{}\",\"query\":\"{}\",\"count\":{},\"items\":[{}]}}",
            json_escape(&self.rel_path),
            self.lang.as_str(),
            json_escape(needle),
            hits.len(),
            hits.join(",")
        )
    }

    fn apply_edit(&mut self, new_content: String) -> Result<(), AkitError> {
        check_syntax(self.lang, &new_content)?;
        self.content = new_content;
        Ok(())
    }

    fn cmd_replace(
        &mut self,
        selector: &str,
        new_code: &str,
    ) -> Result<(String, (usize, usize)), AkitError> {
        let f = self.resolve_target(selector)?;
        let trimmed = new_code.trim_end_matches('\n');
        let mut next = String::with_capacity(self.content.len() + trimmed.len());
        next.push_str(&self.content[..f.start_byte]);
        next.push_str(trimmed);
        next.push_str(&self.content[f.end_byte..]);
        let new_hash = short_hash(trimmed);
        self.apply_edit(next)?;
        let end_line = f.start_line + trimmed.lines().count().saturating_sub(1);
        Ok((
            format!("replace {} [{} -> {}]", f.name, f.hash, new_hash),
            (f.start_line, end_line),
        ))
    }

    fn cmd_patch(
        &mut self,
        selector: &str,
        start_anchor: &str,
        end_anchor: Option<&str>,
        replacement: &str,
    ) -> Result<(String, (usize, usize)), AkitError> {
        let f = self.resolve_target(selector)?;
        let item_text = &self.content[f.start_byte..f.end_byte];
        let lines: Vec<&str> = item_text.lines().collect();

        let s_anc = parse_line_anchor(start_anchor)?;
        let rel_start = resolve_line_anchor(&s_anc, &f, &lines)?;
        let rel_end = match end_anchor {
            Some(ea) => {
                let e_anc = parse_line_anchor(ea)?;
                resolve_line_anchor(&e_anc, &f, &lines)?
            }
            None => rel_start,
        };
        if rel_start > rel_end {
            return Err(AkitError::new(
                ExitCode::InvalidArgs,
                format!(
                    "invalid line range L{}..{} in {}",
                    f.start_line + rel_start,
                    f.start_line + rel_end,
                    f.name
                ),
            ));
        }

        let s_line = f.start_line + rel_start;
        let e_line = f.start_line + rel_end;

        let mut patched_lines: Vec<String> = Vec::new();
        for l in &lines[..rel_start] {
            patched_lines.push((*l).to_string());
        }
        let rep_trimmed = replacement.trim_end_matches('\n');
        let added_count: usize = if rep_trimmed.is_empty() {
            0
        } else {
            let mut c = 0;
            for l in rep_trimmed.lines() {
                patched_lines.push(l.to_string());
                c += 1;
            }
            c
        };
        for l in &lines[rel_end + 1..] {
            patched_lines.push((*l).to_string());
        }
        let new_item = patched_lines.join("\n");

        let mut next = String::with_capacity(self.content.len() + new_item.len());
        next.push_str(&self.content[..f.start_byte]);
        next.push_str(&new_item);
        next.push_str(&self.content[f.end_byte..]);
        let new_hash = short_hash(&new_item);
        self.apply_edit(next)?;
        let end_line = s_line + added_count.saturating_sub(1);
        Ok((
            format!(
                "patch {} L{}..{} [{} -> {}]",
                f.name, s_line, e_line, f.hash, new_hash
            ),
            (s_line, end_line),
        ))
    }

    /// Universal file-wide line patch (works on any file, AST or Plain).
    fn cmd_patch_lines(
        &mut self,
        start_anchor: &str,
        end_anchor: Option<&str>,
        replacement: &str,
    ) -> Result<(String, (usize, usize)), AkitError> {
        let lines: Vec<&str> = self.content.lines().collect();
        let total = lines.len();
        if total == 0 {
            return Err(AkitError::new(
                ExitCode::InvalidArgs,
                "cannot patch-lines on empty file; use `akit write`",
            ));
        }
        let whole = ItemSpan {
            idx: 0,
            kind: "file".to_string(),
            name: self.rel_path.clone(),
            start_byte: 0,
            end_byte: self.content.len(),
            start_line: 1,
            end_line: total,
            hash: short_hash(&self.content),
        };
        let s_anc = parse_line_anchor(start_anchor)?;
        let rel_start = resolve_line_anchor(&s_anc, &whole, &lines)?;
        let rel_end = match end_anchor {
            Some(ea) => {
                let e_anc = parse_line_anchor(ea)?;
                resolve_line_anchor(&e_anc, &whole, &lines)?
            }
            None => rel_start,
        };
        if rel_start > rel_end {
            return Err(AkitError::new(
                ExitCode::InvalidArgs,
                format!("invalid line range L{}..{}", rel_start + 1, rel_end + 1),
            ));
        }

        let trailing_nl = self.content.ends_with('\n');
        let mut out: Vec<String> = Vec::new();
        for l in &lines[..rel_start] {
            out.push((*l).to_string());
        }
        let rep_trimmed = replacement.trim_end_matches('\n');
        let added_count: usize = if rep_trimmed.is_empty() {
            0
        } else {
            let mut c = 0;
            for l in rep_trimmed.lines() {
                out.push(l.to_string());
                c += 1;
            }
            c
        };
        for l in &lines[rel_end + 1..] {
            out.push((*l).to_string());
        }
        let mut next = out.join("\n");
        if trailing_nl {
            next.push('\n');
        }
        self.apply_edit(next)?;
        let s_line = rel_start + 1;
        let e_line = rel_end + 1;
        let new_end = s_line + added_count.saturating_sub(1);
        Ok((
            format!("patch-lines L{}..{}", s_line, e_line),
            (s_line, new_end),
        ))
    }

    /// Exact-match text replacement (like `edit_file`, plus AST gate + verify + undo).
    fn cmd_replace_text(&mut self, body: &str) -> Result<(String, (usize, usize)), AkitError> {
        let (target, replacement) = parse_replace_text_block(body)?;
        let matches: Vec<usize> = self.content.match_indices(&target).map(|(i, _)| i).collect();
        match matches.len() {
            0 => Err(AkitError::new(
                ExitCode::NotFound,
                format!("replace-text TARGET not found in '{}'", self.rel_path),
            )
            .with_hint("check exact whitespace/lines with `akit read`")),
            1 => {
                let pos = matches[0];
                let start_line = self.content[..pos].bytes().filter(|&b| b == b'\n').count() + 1;
                let mut next = String::with_capacity(
                    self.content.len() + replacement.len().saturating_sub(target.len()),
                );
                next.push_str(&self.content[..pos]);
                next.push_str(&replacement);
                next.push_str(&self.content[pos + target.len()..]);
                self.apply_edit(next)?;
                let end_line = start_line + replacement.lines().count().saturating_sub(1);
                Ok((
                    format!("replace-text L{}..{}", start_line, end_line),
                    (start_line, end_line),
                ))
            }
            n => {
                let lns: Vec<String> = matches
                    .iter()
                    .map(|&p| {
                        format!(
                            "L{}",
                            self.content[..p].bytes().filter(|&b| b == b'\n').count() + 1
                        )
                    })
                    .collect();
                Err(AkitError::new(
                    ExitCode::Conflict,
                    format!(
                        "replace-text TARGET matched {} occurrences in '{}'",
                        n, self.rel_path
                    ),
                )
                .with_detail(format!("lines: {}", lns.join(", ")))
                .with_hint("include surrounding context lines or use `patch-lines <L:H>`"))
            }
        }
    }

    fn cmd_insert_after(
        &mut self,
        selector: &str,
        new_code: &str,
    ) -> Result<(String, (usize, usize)), AkitError> {
        let f = self.resolve_target(selector)?;
        let trimmed = new_code.trim_end_matches('\n');
        let mut next = String::with_capacity(self.content.len() + trimmed.len() + 4);
        next.push_str(&self.content[..f.end_byte]);
        next.push_str("\n\n");
        next.push_str(trimmed);
        next.push_str(&self.content[f.end_byte..]);
        let new_hash = short_hash(trimmed);
        self.apply_edit(next)?;
        let start_line = f.end_line + 2;
        let end_line = start_line + trimmed.lines().count().saturating_sub(1);
        Ok((
            format!("insert-after {} [new={}]", f.name, new_hash),
            (start_line, end_line),
        ))
    }

    fn cmd_delete(&mut self, selector: &str) -> Result<(String, (usize, usize)), AkitError> {
        let f = self.resolve_target(selector)?;
        let mut end = f.end_byte;
        let bytes = self.content.as_bytes();
        while end < bytes.len() && (bytes[end] == b'\n' || bytes[end] == b'\r') {
            end += 1;
            if end < bytes.len() && bytes[end - 1] == b'\n' && bytes[end] != b'\n' {
                break;
            }
        }
        let mut next = String::with_capacity(self.content.len());
        next.push_str(&self.content[..f.start_byte]);
        next.push_str(&self.content[end..]);
        self.apply_edit(next)?;
        Ok((
            format!("delete {} [{}]", f.name, f.hash),
            (f.start_line, f.start_line),
        ))
    }

    fn cmd_tx(&mut self, script: &str) -> Result<(String, Option<(usize, usize)>), AkitError> {
        let lines: Vec<&str> = script.lines().collect();
        let mut i = 0usize;
        let mut ops = 0usize;
        let mut last_range: Option<(usize, usize)> = None;

        while i < lines.len() {
            let trimmed = lines[i].trim();
            i += 1;
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }
            let mut parts = trimmed.splitn(2, char::is_whitespace);
            let op = parts.next().unwrap_or("");
            let rest = parts.next().unwrap_or("").trim();

            let collect_block = |idx: &mut usize| -> String {
                let mut buf = String::new();
                while *idx < lines.len() {
                    if lines[*idx].trim() == "." {
                        *idx += 1;
                        break;
                    }
                    buf.push_str(lines[*idx]);
                    buf.push('\n');
                    *idx += 1;
                }
                buf
            };

            match op {
                "replace" | "r" => {
                    let body = collect_block(&mut i);
                    let (_, range) = self.cmd_replace(rest, &body)?;
                    last_range = Some(range);
                    ops += 1;
                }
                "patch" | "p" => {
                    let body = collect_block(&mut i);
                    let p_args: Vec<&str> = rest.split_whitespace().collect();
                    if p_args.len() < 2 || p_args.len() > 3 {
                        return Err(AkitError::new(
                            ExitCode::InvalidArgs,
                            "tx patch syntax: patch <sel> <anchor> [end_anchor]",
                        ));
                    }
                    let (_, range) =
                        self.cmd_patch(p_args[0], p_args[1], p_args.get(2).copied(), &body)?;
                    last_range = Some(range);
                    ops += 1;
                }
                "patch-lines" | "pl" => {
                    let body = collect_block(&mut i);
                    let p_args: Vec<&str> = rest.split_whitespace().collect();
                    if p_args.is_empty() || p_args.len() > 2 {
                        return Err(AkitError::new(
                            ExitCode::InvalidArgs,
                            "tx patch-lines syntax: patch-lines <L1:H1> [L2:H2]",
                        ));
                    }
                    let (_, range) =
                        self.cmd_patch_lines(p_args[0], p_args.get(1).copied(), &body)?;
                    last_range = Some(range);
                    ops += 1;
                }
                "insert-after" | "ia" => {
                    let body = collect_block(&mut i);
                    let (_, range) = self.cmd_insert_after(rest, &body)?;
                    last_range = Some(range);
                    ops += 1;
                }
                "delete" | "d" => {
                    let (_, range) = self.cmd_delete(rest)?;
                    last_range = Some(range);
                    ops += 1;
                }
                other => {
                    return Err(AkitError::new(
                        ExitCode::InvalidArgs,
                        format!("unknown tx op '{}'", other),
                    ))
                }
            }
        }
        if ops == 0 {
            return Err(AkitError::new(
                ExitCode::InvalidArgs,
                "tx script contained no operations",
            ));
        }
        Ok((format!("tx ({} ops)", ops), last_range))
    }

    fn cmd_commit(
        &mut self,
        desc: &str,
        verify_cmd: Option<&str>,
        ctx_range: Option<(usize, usize)>,
        sandbox: &SandboxRoot,
    ) -> Result<String, AkitError> {
        check_syntax(self.lang, &self.content)?;
        fs::write(&self.abs_path, &self.content).map_err(|e| {
            AkitError::new(
                ExitCode::General,
                format!("failed to write '{}': {}", self.rel_path, e),
            )
        })?;

        if let Some(cmd) = verify_cmd {
            let output = Command::new("sh")
                .arg("-c")
                .arg(cmd)
                .current_dir(&sandbox.root)
                .output()
                .map_err(|e| {
                    AkitError::new(
                        ExitCode::General,
                        format!("failed to run verify command: {}", e),
                    )
                })?;
            if !output.status.success() {
                let _ = fs::write(&self.abs_path, &self.disk_content);
                let stderr = String::from_utf8_lossy(&output.stderr);
                let stdout = String::from_utf8_lossy(&output.stdout);
                let detail = if !stderr.trim().is_empty() {
                    stderr.trim().to_string()
                } else {
                    stdout.trim().to_string()
                };
                return Err(AkitError::new(
                    ExitCode::Conflict,
                    format!("verify '{}' failed (rolled back)", cmd),
                )
                .with_detail(detail));
            }
        }

        let rev = record_history(&self.abs_path, &self.disk_content, &self.content, desc)?;
        self.disk_content = self.content.clone();
        let (ctx_lines, ctx_omitted) = ctx_range
            .map(|(s, e)| format_context_lines(&self.content, s, e))
            .unwrap_or_else(|| (Vec::new(), 0));
        let ctx_json: Vec<String> = ctx_lines
            .iter()
            .map(|s| format!("\"{}\"", json_escape(s)))
            .collect();

        Ok(format!(
            "{{\"ok\":true,\"cmd\":\"ed\",\"path\":\"{}\",\"lang\":\"{}\",\"file_hash\":\"{}\",\"rev\":{},\"action\":\"{}\",\"bytes\":{},\"items\":{},\"context_omitted\":{},\"context\":[{}]}}",
            json_escape(&self.rel_path),
            self.lang.as_str(),
            file_hash(self.content.as_bytes()),
            rev,
            json_escape(desc),
            self.content.len(),
            self.items().len(),
            ctx_omitted,
            ctx_json.join(",")
        ))
    }

    fn cmd_undo_disk(&mut self) -> Result<String, AkitError> {
        let dir = history_dir_for(&self.abs_path);
        let mut meta = load_history(&dir);
        if meta.cursor == 0 || meta.entries.is_empty() {
            return Err(AkitError::new(ExitCode::Conflict, "nothing to undo"));
        }
        let reverted = meta.entries[meta.cursor].clone();
        meta.cursor -= 1;
        let prev = fs::read_to_string(dir.join(format!("rev_{}.txt", meta.cursor))).map_err(
            |e| AkitError::new(ExitCode::General, format!("missing rev_{}: {}", meta.cursor, e)),
        )?;
        fs::write(&self.abs_path, &prev)
            .map_err(|e| AkitError::new(ExitCode::General, format!("failed to restore: {}", e)))?;
        save_history_meta(&dir, &meta)?;
        Ok(format!(
            "{{\"ok\":true,\"cmd\":\"ed\",\"op\":\"undo\",\"path\":\"{}\",\"file_hash\":\"{}\",\"rev\":{},\"reverted\":\"{}\"}}",
            json_escape(&self.rel_path),
            file_hash(prev.as_bytes()),
            meta.cursor,
            json_escape(&reverted)
        ))
    }

    fn cmd_redo_disk(&mut self) -> Result<String, AkitError> {
        let dir = history_dir_for(&self.abs_path);
        let mut meta = load_history(&dir);
        if meta.cursor + 1 >= meta.entries.len() {
            return Err(AkitError::new(ExitCode::Conflict, "nothing to redo"));
        }
        meta.cursor += 1;
        let applied = meta.entries[meta.cursor].clone();
        let next = fs::read_to_string(dir.join(format!("rev_{}.txt", meta.cursor))).map_err(
            |e| AkitError::new(ExitCode::General, format!("missing rev_{}: {}", meta.cursor, e)),
        )?;
        fs::write(&self.abs_path, &next)
            .map_err(|e| AkitError::new(ExitCode::General, format!("failed to restore: {}", e)))?;
        save_history_meta(&dir, &meta)?;
        Ok(format!(
            "{{\"ok\":true,\"cmd\":\"ed\",\"op\":\"redo\",\"path\":\"{}\",\"file_hash\":\"{}\",\"rev\":{},\"reapplied\":\"{}\"}}",
            json_escape(&self.rel_path),
            file_hash(next.as_bytes()),
            meta.cursor,
            json_escape(&applied)
        ))
    }

    fn cmd_history_disk(&self) -> String {
        let dir = history_dir_for(&self.abs_path);
        let meta = load_history(&dir);
        let items: Vec<String> = meta
            .entries
            .iter()
            .enumerate()
            .map(|(i, desc)| {
                format!(
                    "{{\"rev\":{},\"current\":{},\"desc\":\"{}\"}}",
                    i,
                    i == meta.cursor,
                    json_escape(desc)
                )
            })
            .collect();
        format!(
            "{{\"ok\":true,\"cmd\":\"ed\",\"op\":\"history\",\"path\":\"{}\",\"cursor\":{},\"history\":[{}]}}",
            json_escape(&self.rel_path),
            meta.cursor,
            items.join(",")
        )
    }
}

pub fn run(args: &[String], sandbox: &SandboxRoot) -> Result<String, AkitError> {
    let mut use_stdin = false;
    let mut verify_cmd: Option<String> = None;
    let mut expected_hash: Option<String> = None;
    let mut pos: Vec<String> = Vec::new();

    let mut i = 0;
    while i < args.len() {
        let a = &args[i];
        if a == "--stdin" {
            use_stdin = true;
        } else if a == "--verify" {
            i += 1;
            let v = args.get(i).ok_or_else(|| {
                AkitError::new(ExitCode::InvalidArgs, "--verify requires a command")
            })?;
            verify_cmd = Some(v.clone());
        } else if let Some(v) = a.strip_prefix("--verify=") {
            verify_cmd = Some(v.to_string());
        } else if a == "--expected-hash" {
            i += 1;
            let v = args.get(i).ok_or_else(|| {
                AkitError::new(ExitCode::InvalidArgs, "--expected-hash requires a 12-hex hash")
            })?;
            expected_hash = Some(v.clone());
        } else if a == "--json" {
            // always JSON in akit
        } else {
            pos.push(a.clone());
        }
        i += 1;
    }

    if pos.len() < 2 {
        return Err(
            AkitError::new(ExitCode::InvalidArgs, "ed requires <file> <op> [args...]")
                .with_hint("ops: outline|show|show-lines|find|check|replace|patch|patch-lines|replace-text|insert-after|delete|tx|undo|redo|history"),
        );
    }

    let mut ed = Editor::open(&pos[0], sandbox)?;
    let vcmd = verify_cmd.as_deref();
    let exp_h = expected_hash.as_deref();

    match pos[1].as_str() {
        "outline" | "o" => Ok(ed.cmd_outline()),
        "show" | "s" => {
            let sel = pos.get(2).ok_or_else(|| {
                AkitError::new(ExitCode::InvalidArgs, "ed show requires <selector>")
            })?;
            ed.cmd_show(sel)
        }
        "show-lines" | "sl" => {
            let s = pos
                .get(2)
                .and_then(|v| v.parse::<usize>().ok())
                .ok_or_else(|| {
                    AkitError::new(
                        ExitCode::InvalidArgs,
                        "ed show-lines requires <start> <end>",
                    )
                })?;
            let e = pos
                .get(3)
                .and_then(|v| v.parse::<usize>().ok())
                .unwrap_or(s);
            ed.cmd_show_lines(s, e)
        }
        "find" | "f" => {
            let q = pos.get(2).ok_or_else(|| {
                AkitError::new(ExitCode::InvalidArgs, "ed find requires <text>")
            })?;
            Ok(ed.cmd_find(q))
        }
        "check" => {
            check_syntax(ed.lang, &ed.content)?;
            Ok(format!(
                "{{\"ok\":true,\"cmd\":\"ed\",\"op\":\"check\",\"path\":\"{}\",\"lang\":\"{}\",\"items\":{}}}",
                json_escape(&ed.rel_path),
                ed.lang.as_str(),
                ed.items().len()
            ))
        }
        "replace" | "r" => {
            ed.check_expected_hash(exp_h)?;
            let sel = pos.get(2).ok_or_else(|| {
                AkitError::new(ExitCode::InvalidArgs, "ed replace requires <selector> --stdin")
            })?;
            if !use_stdin {
                return Err(AkitError::new(ExitCode::InvalidArgs, "ed replace requires --stdin"));
            }
            let body = String::from_utf8(read_all_stdin()?)
                .map_err(|_| AkitError::new(ExitCode::InvalidArgs, "stdin is not valid UTF-8"))?;
            let (desc, range) = ed.cmd_replace(sel, &body)?;
            ed.cmd_commit(&desc, vcmd, Some(range), sandbox)
        }
        "patch" | "p" => {
            ed.check_expected_hash(exp_h)?;
            let (Some(sel), Some(start_a)) = (pos.get(2), pos.get(3)) else {
                return Err(AkitError::new(
                    ExitCode::InvalidArgs,
                    "ed patch requires <sel> <anchor> [end_anchor] --stdin",
                ));
            };
            let end_a = pos.get(4).map(|s| s.as_str());
            if !use_stdin {
                return Err(AkitError::new(ExitCode::InvalidArgs, "ed patch requires --stdin"));
            }
            let body = String::from_utf8(read_all_stdin()?)
                .map_err(|_| AkitError::new(ExitCode::InvalidArgs, "stdin is not valid UTF-8"))?;
            let (desc, range) = ed.cmd_patch(sel, start_a, end_a, &body)?;
            ed.cmd_commit(&desc, vcmd, Some(range), sandbox)
        }
        "patch-lines" | "pl" => {
            ed.check_expected_hash(exp_h)?;
            let Some(start_a) = pos.get(2) else {
                return Err(AkitError::new(
                    ExitCode::InvalidArgs,
                    "ed patch-lines requires <L1:H1> [L2:H2] --stdin",
                ));
            };
            let end_a = pos.get(3).map(|s| s.as_str());
            if !use_stdin {
                return Err(AkitError::new(
                    ExitCode::InvalidArgs,
                    "ed patch-lines requires --stdin",
                ));
            }
            let body = String::from_utf8(read_all_stdin()?)
                .map_err(|_| AkitError::new(ExitCode::InvalidArgs, "stdin is not valid UTF-8"))?;
            let (desc, range) = ed.cmd_patch_lines(start_a, end_a, &body)?;
            ed.cmd_commit(&desc, vcmd, Some(range), sandbox)
        }
        "replace-text" | "rt" => {
            ed.check_expected_hash(exp_h)?;
            if !use_stdin {
                return Err(AkitError::new(
                    ExitCode::InvalidArgs,
                    "ed replace-text requires --stdin",
                ));
            }
            let body = String::from_utf8(read_all_stdin()?)
                .map_err(|_| AkitError::new(ExitCode::InvalidArgs, "stdin is not valid UTF-8"))?;
            let (desc, range) = ed.cmd_replace_text(&body)?;
            ed.cmd_commit(&desc, vcmd, Some(range), sandbox)
        }
        "insert-after" | "ia" => {
            ed.check_expected_hash(exp_h)?;
            let sel = pos.get(2).ok_or_else(|| {
                AkitError::new(
                    ExitCode::InvalidArgs,
                    "ed insert-after requires <sel> --stdin",
                )
            })?;
            if !use_stdin {
                return Err(AkitError::new(
                    ExitCode::InvalidArgs,
                    "ed insert-after requires --stdin",
                ));
            }
            let body = String::from_utf8(read_all_stdin()?)
                .map_err(|_| AkitError::new(ExitCode::InvalidArgs, "stdin is not valid UTF-8"))?;
            let (desc, range) = ed.cmd_insert_after(sel, &body)?;
            ed.cmd_commit(&desc, vcmd, Some(range), sandbox)
        }
        "delete" | "d" => {
            ed.check_expected_hash(exp_h)?;
            let sel = pos.get(2).ok_or_else(|| {
                AkitError::new(ExitCode::InvalidArgs, "ed delete requires <sel>")
            })?;
            let (desc, range) = ed.cmd_delete(sel)?;
            ed.cmd_commit(&desc, vcmd, Some(range), sandbox)
        }
        "tx" => {
            ed.check_expected_hash(exp_h)?;
            if !use_stdin {
                return Err(AkitError::new(ExitCode::InvalidArgs, "ed tx requires --stdin"));
            }
            let script = String::from_utf8(read_all_stdin()?)
                .map_err(|_| AkitError::new(ExitCode::InvalidArgs, "stdin is not valid UTF-8"))?;
            let (desc, range) = ed.cmd_tx(&script)?;
            ed.cmd_commit(&desc, vcmd, range, sandbox)
        }
        "undo" | "u" => ed.cmd_undo_disk(),
        "redo" => ed.cmd_redo_disk(),
        "history" | "h" => Ok(ed.cmd_history_disk()),
        other => Err(AkitError::new(
            ExitCode::InvalidArgs,
            format!("unknown ed operation '{}'", other),
        )
        .with_hint("run `akit ed --schema` to see valid operations")),
    }
}
