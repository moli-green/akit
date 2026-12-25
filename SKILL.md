---
name: akit
description: >-
  Use `akit` — an AI-native, JSON-only, sandbox-enforced coreutils toolkit (9 commands:
  tree, read, search, write, ed, diff, fs, run, env) for fast, low-token, hash-safe
  codebase exploration, multi-language AST + plain-text editing (Rust, Python, TS/JS, Go, any text),
  and verified command execution.
---

# `akit` — AI-Native Coreutils Skill

`akit` is a single-binary CLI designed for AI coding agents. Every command outputs a single valid JSON object on stdout, enforces a strict `--root` sandbox (default: cwd), and uses unified short hashes + bounded outputs to save tokens and prevent edit mistakes.

## Exit Codes
- `0` `OK` — success
- `1` `ERROR` — general runtime error
- `2` `INVALID_ARGS` — bad flags, syntax error, or missing `--recursive`
- `3` `NOT_FOUND` — missing path, symbol, or history revision
- `4` `CONFLICT` — hash mismatch, destination exists, or `--verify` rollback (read `hint` for current hash!)
- `5` `BOUNDARY_VIOLATION` — path escapes `--root` or attempts to delete root
- `124` `TIMEOUT` — `akit run` exceeded `--timeout-ms`

## Quick Command Reference

### 1. Explore & Read (batch-first, bounded)
```bash
akit schema                                        # Full compact schema of all 9 commands
akit env --which cargo git python3                 # OS, arch, root, tool availability
akit tree [--depth N] [--glob "*.rs"] [--with-stat] [--limit 200]
akit read Cargo.toml src/main.rs:1-40 src/lib.rs   # Multi-file + 1-indexed line ranges (compact "LINE:HH | text")
akit search "Pattern" src [--glob "*.rs"] [--context 1] [--limit 50]
```

### 2. Edit & Write (optimistic lock + AST gate)
```bash
# Full file create/overwrite (atomic rename, 12-hex file hash)
akit write path/to/file --stdin --if-not-exists <<'EOF'
...
EOF
akit write path/to/file --stdin --expected-hash <12-hex> [--dry-run] <<'EOF'
...
EOF

# Multi-language AST editor (Rust, Python, TS/TSX, JS/JSX, Go, S-expr/Lisp/Tane) + universal plain-text mode
akit ed src/main.rs outline                        # Lists imports, structs/classes, fns, methods with @4-hex
akit ed src/main.rs show main                      # Compact "LINE:HH | text" with decorators/attributes attached
akit ed src/main.rs find "needle"                  # Item-scoped search with LINE:HH
akit ed src/main.rs patch main :06 --stdin <<'EOF' # Drift-free :HH, +OFF:HH, or LINE:HH line anchors
...
EOF

# Universal plain-text editing (works on ANY file: Cargo.toml, README.md, HTML, etc.)
akit ed Cargo.toml show-lines 1 20                 # Line range with LINE:HH
akit ed Cargo.toml patch-lines 3:ab --stdin <<'EOF'
version = "0.3.0"
EOF
akit ed Cargo.toml replace-text --stdin --expected-hash <12-hex> --verify "cargo check" <<'EOF'
<<<TARGET
exact old text
===REPLACE
exact new text
>>>
EOF

# Atomic multi-edit transaction + auto-rollback verification
akit ed src/main.rs tx --stdin --verify "cargo check --offline" <<'EOF'
patch main@1a6f :3e
    ...
.
replace helper@abcd
fn helper() { ... }
.
EOF

akit ed src/main.rs history | undo | redo          # Cross-command persistent history in $TMPDIR
```

### 3. Diff, Safe File Ops & Run
```bash
akit diff file_a file_b [--context 2] [--limit 50]
akit diff src/main.rs --rev 0                      # Hunk diff against akit ed revision 0
akit fs mkdir|mv|cp|rm <paths...> [--recursive] [--overwrite] [--dry-run]
akit run [--cwd DIR] [--timeout-ms 30000] [--max-output-bytes 32768] -- cargo test
```

## Best Practices for AI Agents
1. **Batch reads**: Pass multiple `path[:start-end]` arguments to a single `akit read` call to minimize agent turns.
2. **Use `ed outline` → `ed show <fn>`** instead of reading entire 500+ line Rust files (~88% fewer tokens).
3. **Prefer `:HH` or `+OFFSET:HH` in `ed tx`**: Top-down multi-edit transactions never suffer from line-number drift.
4. **Always pair risky edits with `--verify "<cmd>"`**: Failed builds automatically roll back the file on disk.
5. **Trust error `hint` fields**: On `CONFLICT` (`rc=4`), `hint` already includes the current hash or disambiguation candidates.
