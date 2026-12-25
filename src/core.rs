use std::env;
use std::fs;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ExitCode {
    Ok = 0,
    General = 1,
    InvalidArgs = 2,
    NotFound = 3,
    Conflict = 4,
    BoundaryViolation = 5,
    Timeout = 124,
}

impl ExitCode {
    pub fn as_i32(self) -> i32 {
        self as i32
    }

    pub fn code_str(self) -> &'static str {
        match self {
            ExitCode::Ok => "OK",
            ExitCode::General => "ERROR",
            ExitCode::InvalidArgs => "INVALID_ARGS",
            ExitCode::NotFound => "NOT_FOUND",
            ExitCode::Conflict => "CONFLICT",
            ExitCode::BoundaryViolation => "BOUNDARY_VIOLATION",
            ExitCode::Timeout => "TIMEOUT",
        }
    }
}

#[derive(Debug, Clone)]
pub struct AkitError {
    pub exit: ExitCode,
    pub message: String,
    pub detail: Option<String>,
    pub hint: Option<String>,
}

impl AkitError {
    pub fn new(exit: ExitCode, message: impl Into<String>) -> Self {
        Self {
            exit,
            message: message.into(),
            detail: None,
            hint: None,
        }
    }

    pub fn with_detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    pub fn with_hint(mut self, hint: impl Into<String>) -> Self {
        self.hint = Some(hint.into());
        self
    }

    pub fn to_json(&self) -> String {
        let mut s = format!(
            "{{\"ok\":false,\"code\":\"{}\",\"exit_code\":{},\"message\":\"{}\"",
            self.exit.code_str(),
            self.exit.as_i32(),
            json_escape(&self.message)
        );
        if let Some(d) = &self.detail {
            s.push_str(&format!(",\"detail\":\"{}\"", json_escape(d)));
        }
        if let Some(h) = &self.hint {
            s.push_str(&format!(",\"hint\":\"{}\"", json_escape(h)));
        }
        s.push('}');
        s
    }
}

pub fn json_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

pub fn fnv1a64(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= *b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// 12-hex-char content hash for files (optimistic lock).
pub fn file_hash(bytes: &[u8]) -> String {
    let h1 = fnv1a64(bytes);
    let len_bytes = (bytes.len() as u64).to_le_bytes();
    let mut h2 = h1 ^ 0x9e37_79b9_7f4a_7c15;
    for b in len_bytes {
        h2 ^= b as u64;
        h2 = h2.wrapping_mul(0x0000_0100_0000_01b3);
    }
    let mixed = h1 ^ (h2.rotate_left(17));
    format!("{:012x}", mixed & 0xffff_ffff_ffff)
}

/// 4-hex-char hash for AST items (compatible with aed).
pub fn short_hash(text: &str) -> String {
    let h = fnv1a64(text.as_bytes());
    format!("{:04x}", (h ^ (h >> 32)) & 0xffff)
}

/// 2-hex-char hash for individual lines (compatible with aed).
pub fn line_hash(line: &str) -> String {
    let h = fnv1a64(line.as_bytes());
    format!("{:02x}", (h ^ (h >> 32)) & 0xff)
}

pub fn full_hash64(text: &str) -> String {
    format!("{:016x}", fnv1a64(text.as_bytes()))
}

pub fn is_binary(bytes: &[u8]) -> bool {
    let sample = &bytes[..bytes.len().min(8192)];
    if sample.contains(&0) {
        return true;
    }
    std::str::from_utf8(bytes).is_err()
}

pub fn read_all_stdin() -> Result<Vec<u8>, AkitError> {
    let mut buf = Vec::new();
    io::stdin()
        .read_to_end(&mut buf)
        .map_err(|e| AkitError::new(ExitCode::General, format!("failed to read stdin: {}", e)))?;
    Ok(buf)
}

/// Enforces that all file/directory access stays inside the allowed workspace root.
#[derive(Debug, Clone)]
pub struct SandboxRoot {
    pub root: PathBuf,
}

impl SandboxRoot {
    pub fn from_opt(root_opt: Option<&str>) -> Result<Self, AkitError> {
        let raw_path = match root_opt {
            Some(r) => PathBuf::from(r),
            None => match env::var("AKIT_ROOT") {
                Ok(env_r) => PathBuf::from(env_r),
                Err(_) => env::current_dir().map_err(|e| {
                    AkitError::new(ExitCode::General, format!("failed to get cwd: {}", e))
                })?,
            },
        };
        let canon = fs::canonicalize(&raw_path).map_err(|e| {
            AkitError::new(
                ExitCode::InvalidArgs,
                format!("invalid root '{}': {}", raw_path.display(), e),
            )
        })?;
        Ok(Self { root: canon })
    }

    /// Resolve an existing path and verify it is inside `self.root` (following symlinks).
    pub fn resolve_existing(&self, raw: &str) -> Result<PathBuf, AkitError> {
        let p = self.to_abs(raw);
        let canon = fs::canonicalize(&p).map_err(|e| {
            if e.kind() == io::ErrorKind::NotFound {
                AkitError::new(ExitCode::NotFound, format!("path not found: '{}'", raw))
                    .with_hint("check path with `akit tree`")
            } else {
                AkitError::new(
                    ExitCode::General,
                    format!("cannot access '{}': {}", raw, e),
                )
            }
        })?;
        if !canon.starts_with(&self.root) {
            return Err(AkitError::new(
                ExitCode::BoundaryViolation,
                format!("path '{}' escapes allowed root", raw),
            )
            .with_detail(format!(
                "resolved='{}', root='{}'",
                canon.display(),
                self.root.display()
            ))
            .with_hint("use a path inside the workspace root or pass --root"));
        }
        Ok(canon)
    }

    /// Resolve a target path that may not exist yet (for `write`), verifying its deepest
    /// existing ancestor is inside `self.root` and no remaining component contains `..`.
    pub fn resolve_target(&self, raw: &str) -> Result<PathBuf, AkitError> {
        let p = self.to_abs(raw);
        if p.exists() {
            return self.resolve_existing(raw);
        }
        let mut ancestor = p.as_path();
        let mut tail: Vec<&std::ffi::OsStr> = Vec::new();
        while !ancestor.exists() {
            let name = ancestor.file_name().ok_or_else(|| {
                AkitError::new(
                    ExitCode::BoundaryViolation,
                    format!("path '{}' has no existing ancestor", raw),
                )
            })?;
            tail.push(name);
            ancestor = ancestor.parent().ok_or_else(|| {
                AkitError::new(
                    ExitCode::BoundaryViolation,
                    format!("path '{}' escapes filesystem root", raw),
                )
            })?;
        }
        let canon_ancestor = fs::canonicalize(ancestor).map_err(|e| {
            AkitError::new(
                ExitCode::General,
                format!("cannot resolve parent of '{}': {}", raw, e),
            )
        })?;
        if !canon_ancestor.starts_with(&self.root) {
            return Err(AkitError::new(
                ExitCode::BoundaryViolation,
                format!("path '{}' escapes allowed root", raw),
            )
            .with_detail(format!(
                "ancestor='{}', root='{}'",
                canon_ancestor.display(),
                self.root.display()
            )));
        }
        let mut final_path = canon_ancestor;
        for part in tail.into_iter().rev() {
            if part == ".." {
                return Err(AkitError::new(
                    ExitCode::BoundaryViolation,
                    format!("path '{}' contains '..' in non-existent tail", raw),
                ));
            }
            final_path.push(part);
        }
        if !final_path.starts_with(&self.root) {
            return Err(AkitError::new(
                ExitCode::BoundaryViolation,
                format!("path '{}' escapes allowed root", raw),
            ));
        }
        Ok(final_path)
    }

    pub fn display_rel(&self, abs: &Path) -> String {
        abs.strip_prefix(&self.root)
            .map(|p| {
                let s = p.to_string_lossy().to_string();
                if s.is_empty() {
                    ".".to_string()
                } else {
                    s
                }
            })
            .unwrap_or_else(|_| abs.to_string_lossy().to_string())
    }

    fn to_abs(&self, raw: &str) -> PathBuf {
        let p = Path::new(raw);
        let joined = if p.is_absolute() {
            p.to_path_buf()
        } else {
            self.root.join(p)
        };
        // Lexical normalize to keep `.` tidy before canonicalize.
        let mut out = PathBuf::new();
        for comp in joined.components() {
            match comp {
                Component::CurDir => {}
                other => out.push(other),
            }
        }
        out
    }
}

/// Simple glob matcher supporting `*`, `**`, and `?`.
pub fn glob_match(pattern: &str, text: &str) -> bool {
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    glob_match_rec(&p, &t)
}

fn glob_match_rec(p: &[char], t: &[char]) -> bool {
    if p.is_empty() {
        return t.is_empty();
    }
    if p.len() >= 2 && p[0] == '*' && p[1] == '*' {
        // `**` matches anything including `/`
        let mut rest = &p[2..];
        if !rest.is_empty() && rest[0] == '/' {
            rest = &rest[1..];
        }
        for i in 0..=t.len() {
            if glob_match_rec(rest, &t[i..]) {
                return true;
            }
        }
        return false;
    }
    if p[0] == '*' {
        // `*` matches anything except `/`
        for i in 0..=t.len() {
            if i > 0 && t[i - 1] == '/' {
                break;
            }
            if glob_match_rec(&p[1..], &t[i..]) {
                return true;
            }
        }
        return false;
    }
    if t.is_empty() {
        return false;
    }
    if p[0] == '?' || p[0] == t[0] {
        return glob_match_rec(&p[1..], &t[1..]);
    }
    false
}
