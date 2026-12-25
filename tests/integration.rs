use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

fn akit_bin() -> &'static str {
    env!("CARGO_BIN_EXE_akit")
}

fn run_akit(root: &Path, args: &[&str], stdin_data: Option<&str>) -> (i32, String) {
    let mut cmd = Command::new(akit_bin());
    cmd.arg("--root")
        .arg(root)
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if stdin_data.is_some() {
        cmd.stdin(Stdio::piped());
    }
    let mut child = cmd.spawn().expect("failed to spawn akit");
    if let Some(data) = stdin_data {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(data.as_bytes());
        }
    }
    let out = child.wait_with_output().expect("failed to wait on akit");
    let code = out.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&out.stdout).to_string();
    (code, stdout)
}

fn make_temp_dir(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("akit_itest_{}_{}", name, std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn test_schema_and_skill() {
    let dir = make_temp_dir("schema");
    let (rc, out) = run_akit(&dir, &["schema"], None);
    assert_eq!(rc, 0);
    assert!(out.contains("\"ok\":true"));
    assert!(out.contains("\"diff\""));
    assert!(out.contains("\"ed\""));

    let (rc2, skill) = run_akit(&dir, &["skill"], None);
    assert_eq!(rc2, 0);
    assert!(skill.starts_with("---\nname: akit"));
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_boundary_violation_and_binary_refusal() {
    let dir = make_temp_dir("boundary");
    let outside = dir.parent().unwrap().join(format!("akit_outside_{}.txt", std::process::id()));
    fs::write(&outside, "secret").unwrap();
    let rel_escape = format!("../{}", outside.file_name().unwrap().to_string_lossy());
    let (rc, out) = run_akit(&dir, &["read", &rel_escape], None);
    let _ = fs::remove_file(&outside);
    assert_eq!(rc, 5, "expected BOUNDARY_VIOLATION (5), got: {}", out);
    assert!(out.contains("BOUNDARY_VIOLATION"));

    fs::write(dir.join("bin.dat"), b"\x00\x01\x02\xff").unwrap();
    let (rc2, out2) = run_akit(&dir, &["read", "bin.dat"], None);
    assert_eq!(rc2, 2, "expected binary refusal (2), got: {}", out2);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_write_optimistic_lock_and_dry_run() {
    let dir = make_temp_dir("write");
    let (rc, out) = run_akit(&dir, &["write", "a.txt", "--stdin", "--if-not-exists"], Some("hello\n"));
    assert_eq!(rc, 0, "create failed: {}", out);

    // Duplicate --if-not-exists -> CONFLICT (4)
    let (rc2, out2) = run_akit(&dir, &["write", "a.txt", "--stdin", "--if-not-exists"], Some("dup\n"));
    assert_eq!(rc2, 4, "expected conflict (4): {}", out2);
    assert!(out2.contains("CONFLICT"));

    // Wrong hash -> CONFLICT (4)
    let (rc3, out3) = run_akit(
        &dir,
        &["write", "a.txt", "--stdin", "--expected-hash", "000000000000"],
        Some("bad\n"),
    );
    assert_eq!(rc3, 4);
    assert!(out3.contains("current="));

    // Extract hash and dry-run
    let hash_start = out.find("\"hash\":\"").unwrap() + 8;
    let hash = &out[hash_start..hash_start + 12];
    let (rc4, out4) = run_akit(
        &dir,
        &["write", "a.txt", "--stdin", "--expected-hash", hash, "--dry-run"],
        Some("v2\n"),
    );
    assert_eq!(rc4, 0, "dry-run failed: {}", out4);
    assert_eq!(fs::read_to_string(dir.join("a.txt")).unwrap(), "hello\n");

    let (rc5, _) = run_akit(
        &dir,
        &["write", "a.txt", "--stdin", "--expected-hash", hash],
        Some("v2\n"),
    );
    assert_eq!(rc5, 0);
    assert_eq!(fs::read_to_string(dir.join("a.txt")).unwrap(), "v2\n");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_tree_read_search_diff_fs_env_run() {
    let dir = make_temp_dir("workflow");
    let (rc, _) = run_akit(&dir, &["fs", "mkdir", "sub"], None);
    assert_eq!(rc, 0);

    let (rc, _) = run_akit(
        &dir,
        &["write", "sub/a.txt", "--stdin"],
        Some("alpha\nbeta\ngamma\n"),
    );
    assert_eq!(rc, 0);

    let (rc, _) = run_akit(&dir, &["fs", "cp", "sub/a.txt", "sub/b.txt"], None);
    assert_eq!(rc, 0);

    let (rc, _) = run_akit(
        &dir,
        &["write", "sub/b.txt", "--stdin"],
        Some("alpha\nBETA\ngamma\ndelta\n"),
    );
    assert_eq!(rc, 0);

    // tree
    let (rc, tree_out) = run_akit(&dir, &["tree", "--with-stat"], None);
    assert_eq!(rc, 0);
    assert!(tree_out.contains("sub/a.txt"));

    // batch read
    let (rc, read_out) = run_akit(&dir, &["read", "sub/a.txt:1-2", "sub/b.txt:2-3"], None);
    assert_eq!(rc, 0);
    assert!(read_out.contains("\"count\":2"));

    // search
    let (rc, search_out) = run_akit(&dir, &["search", "gamma", "sub", "--limit", "1"], None);
    assert_eq!(rc, 0);
    assert!(search_out.contains("\"truncated\":true"));
    assert!(search_out.contains("\"omitted\":1"));

    // diff
    let (rc, diff_out) = run_akit(&dir, &["diff", "sub/a.txt", "sub/b.txt"], None);
    assert_eq!(rc, 0);
    assert!(diff_out.contains("\"added\":2"));
    assert!(diff_out.contains("\"removed\":1"));

    // fs safety checks
    let (rc_dir_rm, _) = run_akit(&dir, &["fs", "rm", "sub"], None);
    assert_eq!(rc_dir_rm, 2);
    let (rc_root_rm, _) = run_akit(&dir, &["fs", "rm", ".", "--recursive"], None);
    assert_eq!(rc_root_rm, 5);

    // env
    let (rc_env, env_out) = run_akit(&dir, &["env", "--which", "sh"], None);
    assert_eq!(rc_env, 0);
    assert!(env_out.contains("\"sh\":"));

    // run + timeout
    let (rc_run, run_out) = run_akit(&dir, &["run", "--shell", "echo hi; echo err >&2"], None);
    assert_eq!(rc_run, 0);
    assert!(run_out.contains("\"stdout\":\"hi\\n\""));
    assert!(run_out.contains("\"stderr\":\"err\\n\""));

    let (rc_to, to_out) = run_akit(&dir, &["run", "--timeout-ms", "100", "--", "sleep", "2"], None);
    assert_eq!(rc_to, 124, "expected TIMEOUT (124): {}", to_out);
    assert!(to_out.contains("TIMEOUT"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_ed_ast_tx_verify_rollback_and_undo() {
    let dir = make_temp_dir("ed");
    let src = "use std::io;\n\n#[derive(Debug)]\nstruct S { x: i32 }\n\nfn foo() -> i32 {\n    1\n}\n";
    let (rc, _) = run_akit(&dir, &["write", "lib.rs", "--stdin"], Some(src));
    assert_eq!(rc, 0);

    // outline includes imports and struct S with #[derive]
    let (rc, out) = run_akit(&dir, &["ed", "lib.rs", "outline"], None);
    assert_eq!(rc, 0);
    assert!(out.contains("\"name\":\"imports\""));
    assert!(out.contains("\"name\":\"S\""));

    // verify rollback on failure -> CONFLICT (4), file unchanged
    let (rc_fail, fail_out) = run_akit(
        &dir,
        &["ed", "lib.rs", "patch", "foo", "+1", "--stdin", "--verify", "false"],
        Some("    99\n"),
    );
    assert_eq!(rc_fail, 4, "expected rollback conflict: {}", fail_out);
    assert_eq!(fs::read_to_string(dir.join("lib.rs")).unwrap(), src);

    // top-down tx with relative anchor + diff --rev 0 + undo
    let tx = "replace imports\nuse std::fmt;\nuse std::io;\n.\npatch foo +1\n    42\n.\n";
    let (rc_tx, tx_out) = run_akit(&dir, &["ed", "lib.rs", "tx", "--stdin"], Some(tx));
    assert_eq!(rc_tx, 0, "tx failed: {}", tx_out);
    assert!(fs::read_to_string(dir.join("lib.rs")).unwrap().contains("42"));

    let (rc_diff, diff_out) = run_akit(&dir, &["diff", "lib.rs", "--rev", "0"], None);
    assert_eq!(rc_diff, 0, "diff --rev 0 failed: {}", diff_out);
    assert!(diff_out.contains("\"identical\":false"));

    let (rc_undo, _) = run_akit(&dir, &["ed", "lib.rs", "undo"], None);
    assert_eq!(rc_undo, 0);
    assert_eq!(fs::read_to_string(dir.join("lib.rs")).unwrap(), src);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_ed_multilang_python_ts_js_go() {
    let dir = make_temp_dir("multilang");

    // 1. Python (.py)
    let py = "import os\nfrom pathlib import Path\n\n@staticmethod\ndef greet(name):\n    return f'hi {name}'\n\nclass Greeter:\n    def say(self):\n        return greet('world')\n";
    let (rc, _) = run_akit(&dir, &["write", "app.py", "--stdin"], Some(py));
    assert_eq!(rc, 0);
    let (rc, out) = run_akit(&dir, &["ed", "app.py", "outline"], None);
    assert_eq!(rc, 0, "py outline: {}", out);
    assert!(out.contains("\"lang\":\"python\""));
    assert!(out.contains("\"name\":\"imports\""));
    assert!(out.contains("\"name\":\"greet\""));
    assert!(out.contains("\"name\":\"Greeter::say\""));
    // Python syntax error rejected
    let (rc_err, _) = run_akit(
        &dir,
        &["ed", "app.py", "patch", "greet", "+1", "--stdin"],
        Some("def broken(:\n"),
    );
    assert_eq!(rc_err, 2);
    // Valid Python patch
    let (rc_ok, _) = run_akit(
        &dir,
        &["ed", "app.py", "patch", "Greeter::say", "+1", "--stdin"],
        Some("        return greet('akit')\n"),
    );
    assert_eq!(rc_ok, 0);

    // 2. TypeScript (.ts)
    let ts = "import { readFile } from 'fs';\n\nexport interface Config {\n  port: number;\n}\n\nexport class Server {\n  start(): number {\n    return 8080;\n  }\n}\n";
    let (rc, _) = run_akit(&dir, &["write", "server.ts", "--stdin"], Some(ts));
    assert_eq!(rc, 0);
    let (rc, out) = run_akit(&dir, &["ed", "server.ts", "outline"], None);
    assert_eq!(rc, 0, "ts outline: {}", out);
    assert!(out.contains("\"lang\":\"typescript\""));
    assert!(out.contains("\"name\":\"imports\""));
    assert!(out.contains("\"name\":\"Config\""));
    assert!(out.contains("\"name\":\"Server::start\""));
    let (rc_ok, _) = run_akit(
        &dir,
        &["ed", "server.ts", "patch", "Server::start", "+1", "--stdin"],
        Some("    return 9090;\n"),
    );
    assert_eq!(rc_ok, 0);

    // 3. JavaScript (.js)
    let js = "export function add(a, b) {\n  return a + b;\n}\n";
    let (rc, _) = run_akit(&dir, &["write", "math.js", "--stdin"], Some(js));
    assert_eq!(rc, 0);
    let (rc, out) = run_akit(&dir, &["ed", "math.js", "outline"], None);
    assert_eq!(rc, 0, "js outline: {}", out);
    assert!(out.contains("\"lang\":\"javascript\""));
    assert!(out.contains("\"name\":\"add\""));

    // 4. Go (.go)
    let go = "package main\n\nimport \"fmt\"\n\ntype App struct {\n\tName string\n}\n\nfunc (a *App) Run() {\n\tfmt.Println(a.Name)\n}\n\nfunc main() {\n\t(&App{Name: \"ok\"}).Run()\n}\n";
    let (rc, _) = run_akit(&dir, &["write", "main.go", "--stdin"], Some(go));
    assert_eq!(rc, 0);
    let (rc, out) = run_akit(&dir, &["ed", "main.go", "outline"], None);
    assert_eq!(rc, 0, "go outline: {}", out);
    assert!(out.contains("\"lang\":\"go\""));
    assert!(out.contains("\"name\":\"imports\""));
    assert!(out.contains("\"name\":\"App\""));
    assert!(out.contains("\"name\":\"App::Run\""));
    assert!(out.contains("\"name\":\"main\""));
    let (rc_ok, _) = run_akit(
        &dir,
        &["ed", "main.go", "patch", "App::Run", "+1", "--stdin"],
        Some("\tfmt.Println(\"hello\", a.Name)\n"),
    );
    assert_eq!(rc_ok, 0);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_ed_plain_mode_patch_lines_and_replace_text() {
    let dir = make_temp_dir("plain");
    let toml = "[package]\nname = \"demo\"\nversion = \"0.1.0\"\n\n[notes]\nfoo = \"bar\"\nfoo2 = \"bar\"\n";
    let (rc, _) = run_akit(&dir, &["write", "Cargo.toml", "--stdin"], Some(toml));
    assert_eq!(rc, 0);

    let (rc, out) = run_akit(&dir, &["ed", "Cargo.toml", "outline"], None);
    assert_eq!(rc, 0);
    assert!(out.contains("\"lang\":\"plain\""));

    // patch-lines on plain file
    let (rc, sl) = run_akit(&dir, &["ed", "Cargo.toml", "show-lines", "1", "4"], None);
    assert_eq!(rc, 0);
    assert!(sl.contains("version = \\\"0.1.0\\\""));

    let (rc, _) = run_akit(
        &dir,
        &["ed", "Cargo.toml", "patch-lines", "3", "--stdin"],
        Some("version = \"0.2.0\"\n"),
    );
    assert_eq!(rc, 0);
    assert!(fs::read_to_string(dir.join("Cargo.toml"))
        .unwrap()
        .contains("0.2.0"));

    // replace-text ambiguous -> CONFLICT (4)
    let ambig = "<<<TARGET\nbar\n===REPLACE\nbaz\n>>>\n";
    let (rc_ambig, out_ambig) = run_akit(
        &dir,
        &["ed", "Cargo.toml", "replace-text", "--stdin"],
        Some(ambig),
    );
    assert_eq!(rc_ambig, 4, "expected ambiguous conflict: {}", out_ambig);

    // replace-text unique + undo
    let uniq = "<<<TARGET\nfoo = \"bar\"\n===REPLACE\nfoo = \"updated\"\n>>>\n";
    let (rc_rt, _) = run_akit(
        &dir,
        &["ed", "Cargo.toml", "replace-text", "--stdin"],
        Some(uniq),
    );
    assert_eq!(rc_rt, 0);
    assert!(fs::read_to_string(dir.join("Cargo.toml"))
        .unwrap()
        .contains("foo = \"updated\""));

    let (rc_undo, _) = run_akit(&dir, &["ed", "Cargo.toml", "undo"], None);
    assert_eq!(rc_undo, 0);
    assert!(fs::read_to_string(dir.join("Cargo.toml"))
        .unwrap()
        .contains("foo = \"bar\""));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_ed_sexpr_tane_scheme_clojure() {
    let dir = make_temp_dir("sexpr");

    let tane = "(import \"kernel.tane\")\n(import \"font.tane\")\n\n(global hp i64 20)\n\n(fn heal ((n i64)) i64\n  (+ hp n))\n";
    let (rc, _) = run_akit(&dir, &["write", "game.tane", "--stdin"], Some(tane));
    assert_eq!(rc, 0);

    let (rc, out) = run_akit(&dir, &["ed", "game.tane", "outline"], None);
    assert_eq!(rc, 0, "tane outline: {}", out);
    assert!(out.contains("\"lang\":\"sexpr\""));
    assert!(out.contains("\"name\":\"imports\""));
    assert!(out.contains("\"name\":\"hp\""));
    assert!(out.contains("\"name\":\"heal\""));

    // Unbalanced parens rejected (rc=2)
    let (rc_err, err_out) = run_akit(
        &dir,
        &["ed", "game.tane", "patch", "heal", "+1", "--stdin"],
        Some("  (+ hp n\n"),
    );
    assert_eq!(rc_err, 2, "expected sexpr syntax error: {}", err_out);
    assert!(err_out.contains("unclosed"));

    // Valid patch succeeds
    let (rc_ok, _) = run_akit(
        &dir,
        &["ed", "game.tane", "patch", "heal", "+1", "--stdin"],
        Some("  (+ hp (* n 2)))\n"),
    );
    assert_eq!(rc_ok, 0);
    assert!(fs::read_to_string(dir.join("game.tane"))
        .unwrap()
        .contains("(* n 2)"));

    // Scheme `(define (foo x) ...)`
    let scm = "(define (square x)\n  (* x x))\n";
    let (rc, _) = run_akit(&dir, &["write", "math.scm", "--stdin"], Some(scm));
    assert_eq!(rc, 0);
    let (rc, out) = run_akit(&dir, &["ed", "math.scm", "outline"], None);
    assert_eq!(rc, 0);
    assert!(out.contains("\"name\":\"square\""));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn test_ed_rust_indent_hash_and_amp_raw() {
    let dir = make_temp_dir("rust_regressions");
    let src = "struct S;\n\nimpl S {\n    fn foo(&self) -> usize {\n        let raw = vec![1u8, 2, 3];\n        let s = &raw[0..2];\n        s.len()\n    }\n}\n";
    let (rc, _) = run_akit(&dir, &["write", "lib.rs", "--stdin"], Some(src));
    assert_eq!(rc, 0);

    // 1. &raw[0..2] must pass tree-sitter-rust check
    let (rc_chk, chk_out) = run_akit(&dir, &["ed", "lib.rs", "check"], None);
    assert_eq!(rc_chk, 0, "&raw failed syntax check: {}", chk_out);

    // 2. Method first-line hash from `akit read` must match `akit ed show S::foo`
    let (rc_r, read_out) = run_akit(&dir, &["read", "lib.rs:4-4"], None);
    assert_eq!(rc_r, 0);
    let (rc_s, show_out) = run_akit(&dir, &["ed", "lib.rs", "show", "S::foo"], None);
    assert_eq!(rc_s, 0);

    // Extract "4:HH |     fn foo..." from read_out and confirm identical string is in show_out
    let marker = "4:";
    let pos = read_out.find(marker).unwrap();
    let hash = &read_out[pos + 2..pos + 4];
    let expected_prefix = format!("\"4:{} |     fn foo", hash);
    assert!(
        show_out.contains(&expected_prefix),
        "read hash 4:{} not found in ed show: {}",
        hash,
        show_out
    );

    let _ = fs::remove_dir_all(&dir);
}
