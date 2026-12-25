use std::env;
use std::path::PathBuf;

use crate::core::{json_escape, AkitError, ExitCode, SandboxRoot};

fn find_in_path(tool: &str) -> Option<PathBuf> {
    let path_var = env::var_os("PATH")?;
    for dir in env::split_paths(&path_var) {
        let cand = dir.join(tool);
        if cand.is_file() {
            return Some(cand);
        }
    }
    None
}

pub fn run(args: &[String], sandbox: &SandboxRoot) -> Result<String, AkitError> {
    let mut tools: Vec<String> = Vec::new();
    let mut reading_which = false;

    for a in args {
        if a == "--which" {
            reading_which = true;
        } else if a.starts_with("--") {
            return Err(AkitError::new(
                ExitCode::InvalidArgs,
                format!("unknown flag '{}' for env", a),
            )
            .with_hint("run `akit env --schema` to see valid options"));
        } else if reading_which {
            tools.push(a.clone());
        } else {
            tools.push(a.clone());
        }
    }

    let cwd = env::current_dir()
        .map(|p| p.to_string_lossy().to_string())
        .unwrap_or_default();

    let tools_json: Vec<String> = tools
        .iter()
        .map(|t| match find_in_path(t) {
            Some(p) => format!("\"{}\":\"{}\"", json_escape(t), json_escape(&p.to_string_lossy())),
            None => format!("\"{}\":null", json_escape(t)),
        })
        .collect();

    Ok(format!(
        "{{\"ok\":true,\"cmd\":\"env\",\"version\":\"0.3.1\",\"os\":\"{}\",\"arch\":\"{}\",\"root\":\"{}\",\"cwd\":\"{}\",\"tools\":{{{}}}}}",
        env::consts::OS,
        env::consts::ARCH,
        json_escape(&sandbox.root.to_string_lossy()),
        json_escape(&cwd),
        tools_json.join(",")
    ))
}
