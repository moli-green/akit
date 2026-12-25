mod cmd_ed;

mod cmd_diff;
mod cmd_env;
mod cmd_fs;
mod cmd_read;
mod cmd_run;
mod cmd_search;
mod cmd_tree;
mod cmd_write;
mod core;

mod ed_lang;

use std::env;
use std::process;

use crate::core::{AkitError, ExitCode, SandboxRoot};

fn schema_for(cmd: Option<&str>) -> Result<String, AkitError> {
    let entries: &[(&str, &str)] = &[
        (
            "tree",
            r#"{"cmd":"tree","usage":"akit tree [paths...] [--depth N] [--glob PAT] [--exclude PAT] [--no-default-exclude] [--with-stat] [--limit N]","notes":"Deterministic sorted listing inside sandbox root. Excludes .git/target/node_modules by default."}"#,
        ),
        (
            "read",
            r#"{"cmd":"read","usage":"akit read <path[:start-end]>... [--limit N] [--max-bytes N]","notes":"1-indexed batch reader with 12-hex file hash and compact 'LINE:HH | text' lines. Refuses binary files."}"#,
        ),
        (
            "search",
            r#"{"cmd":"search","usage":"akit search <pattern> [paths...] [--glob PAT] [--context N] [--limit N] [--ignore-case]","notes":"1-indexed line/col structured search with compact context lines and limit/truncated."}"#,
        ),
        (
            "write",
            r#"{"cmd":"write","usage":"akit write <path> --stdin [--expected-hash H] [--if-not-exists] [--dry-run]","notes":"Atomic write via sibling temp file + rename. Returns CONFLICT (exit 4) with current_hash on mismatch."}"#,
        ),
        (
            "run",
            r#"{"cmd":"run","usage":"akit run [--cwd DIR] [--timeout-ms N] [--max-output-bytes N] [--env K=V]... (-- <cmd> [args...] | --shell <cmd>)","notes":"Executes command with separated stdout/stderr, byte caps, and timeout (exit 124)."}"#,
        ),
        (
            "ed",
            r#"{"cmd":"ed","usage":"akit ed <file> <outline|show|show-lines|find|check|replace|patch|patch-lines|replace-text|insert-after|delete|tx|undo|redo|history> [...] [--stdin] [--expected-hash H] [--verify <cmd>]","notes":"Multi-language tree-sitter AST editor (Rust, Python, TS/TSX, JS/JSX, Go) + universal plain-text editor (patch-lines, replace-text) with atomic tx, --verify rollback, and persistent undo/redo."}"#,
        ),
        (
            "diff",
            r#"{"cmd":"diff","usage":"akit diff (<file_a> <file_b> | <file> --rev <N>) [--context N] [--limit N]","notes":"Structured hunk diff with 1-indexed lines and hashes; supports diffing against akit ed history revisions."}"#,
        ),
        (
            "fs",
            r#"{"cmd":"fs","usage":"akit fs <mkdir|mv|cp|rm> <paths...> [--recursive] [--overwrite] [--dry-run]","notes":"Sandbox-enforced file operations. Recursive deletion requires --recursive and refuses deleting sandbox root."}"#,
        ),
        (
            "env",
            r#"{"cmd":"env","usage":"akit env [--which <tool>...]","notes":"Reports os, arch, sandbox root, cwd, and availability/paths of requested CLI tools."}"#,
        ),
    ];

    if let Some(name) = cmd {
        for (k, v) in entries {
            if *k == name {
                return Ok(format!("{{\"ok\":true,\"schema\":{}}}", v));
            }
        }
        return Err(AkitError::new(
            ExitCode::InvalidArgs,
            format!("unknown command '{}' for --schema", name),
        )
        .with_hint("valid commands: tree, read, search, write, run, ed, diff, fs, env"));
    }

    let list: Vec<&str> = entries.iter().map(|(_, v)| *v).collect();
    Ok(format!(
        "{{\"ok\":true,\"name\":\"akit\",\"version\":\"0.3.1\",\"exit_codes\":{{\"0\":\"OK\",\"1\":\"ERROR\",\"2\":\"INVALID_ARGS\",\"3\":\"NOT_FOUND\",\"4\":\"CONFLICT\",\"5\":\"BOUNDARY_VIOLATION\",\"124\":\"TIMEOUT\"}},\"global_flags\":[\"--root <dir>\",\"--schema\"],\"commands\":[{}]}}",
        list.join(",")
    ))
}

fn main() {
    let raw: Vec<String> = env::args().skip(1).collect();
    let mut root_opt: Option<String> = None;
    let mut rest: Vec<String> = Vec::new();

    // Parse global --root before subcommand
    let mut i = 0;
    while i < raw.len() {
        if rest.is_empty() && raw[i] == "--root" {
            i += 1;
            if let Some(r) = raw.get(i) {
                root_opt = Some(r.clone());
            } else {
                let err = AkitError::new(ExitCode::InvalidArgs, "--root requires a directory");
                println!("{}", err.to_json());
                process::exit(err.exit.as_i32());
            }
        } else if rest.is_empty() && raw[i].starts_with("--root=") {
            root_opt = Some(raw[i].trim_start_matches("--root=").to_string());
        } else {
            rest.push(raw[i].clone());
        }
        i += 1;
    }

    if rest.first().map(|s| s.as_str()) == Some("skill") {
        print!("{}", include_str!("../SKILL.md"));
        return;
    }

    if rest.is_empty() || rest[0] == "schema" || rest[0] == "--schema" || rest[0] == "--help" {
        let target = if rest.len() >= 2 {
            Some(rest[1].as_str())
        } else {
            None
        };
        match schema_for(target) {
            Ok(json) => {
                println!("{}", json);
                return;
            }
            Err(e) => {
                println!("{}", e.to_json());
                process::exit(e.exit.as_i32());
            }
        }
    }

    let cmd = rest[0].as_str();
    let sub_args = &rest[1..];

    if sub_args.iter().any(|a| a == "--schema") {
        match schema_for(Some(cmd)) {
            Ok(json) => {
                println!("{}", json);
                return;
            }
            Err(e) => {
                println!("{}", e.to_json());
                process::exit(e.exit.as_i32());
            }
        }
    }

    let sandbox = match SandboxRoot::from_opt(root_opt.as_deref()) {
        Ok(s) => s,
        Err(e) => {
            println!("{}", e.to_json());
            process::exit(e.exit.as_i32());
        }
    };

    let result = match cmd {
        "tree" => cmd_tree::run(sub_args, &sandbox),
        "read" => cmd_read::run(sub_args, &sandbox),
        "search" => cmd_search::run(sub_args, &sandbox),
        "write" => cmd_write::run(sub_args, &sandbox),
        "run" => cmd_run::run(sub_args, &sandbox),
        "ed" => cmd_ed::run(sub_args, &sandbox),
        "diff" => cmd_diff::run(sub_args, &sandbox),
        "fs" => cmd_fs::run(sub_args, &sandbox),
        "env" => cmd_env::run(sub_args, &sandbox),
        other => Err(AkitError::new(
            ExitCode::InvalidArgs,
            format!("unknown command '{}'", other),
        )
        .with_hint("run `akit schema` to list all commands")),
    };

    match result {
        Ok(json) => println!("{}", json),
        Err(e) => {
            println!("{}", e.to_json());
            process::exit(e.exit.as_i32());
        }
    }
}
