# `akit` — AI-Native Coreutils Toolkit

`akit` is a fast, deterministic, JSON-only, sandbox-enforced minimal CLI suite (**9 commands**) designed specifically for AI coding agents.

Instead of wrapping human-oriented POSIX tools (which vary across BSD/GNU, dump unbounded output into context windows, and lack optimistic locking), `akit` provides a single small Rust binary built around AI agent ergonomics: **low token usage, fewer round-trips, hash-anchored edits, strict path sandboxing, and automatic rollback**.

---

## Why `akit`? (Measured Benchmarks)

Reproducible benchmark on the `akit` Rust codebase itself (~2,500 LOC) via `python3 bench/bench.py` (Apple Silicon macOS, release build, median of 5 runs; estimated tokens ≈ `bytes / 4`):

| Scenario | Traditional POSIX (est. tokens) | `akit` (est. tokens) | Token Delta | Turns | `akit` Latency |
|---|---:|---:|---:|---:|---:|
| 1. Repo structure discovery (`depth 3`) | 171 tok (681 B) | 196 tok (784 B) | +14.6% | 1 → 1 | **2.9 ms** |
| 2. Inspect 1 function in 670-line file | 13,297 tok (53,185 B) | 1,483 tok (5,931 B) | **-88.8%** | 1 → 2 | **10.9 ms** |
| 3. Multi-file targeted read (3 files) | 324 tok (1,296 B) | 487 tok (1,946 B) | +50.3%† | **3 → 1** | **2.3 ms** |
| 4. Codebase search (`AkitError`) | 4,456 tok (17,821 B) | 444 tok (1,776 B) | **-90.0%** | 1 → 1 | **2.7 ms** |
| 5. 2-spot edit + syntax check + context | 1,642 tok (6,566 B) | 112 tok (448 B) | **-93.2%** | **2 → 1** | **4.5 ms** |

> † On tiny 3-file reads, JSON framing adds ~160 output tokens, **but reduces agent turns from 3 → 1** (avoiding 2 full conversation-history re-sends). On large files, searches, and multi-spot edits, `akit` cuts output tokens by **88–93%** while completing in **2–11 ms** including `tree-sitter` syntax verification.

---

## Design Principles

- **Always JSON**: Every command returns a single valid JSON object on stdout — both successes (`{"ok":true,...}`) and errors (`{"ok":false,"code":"...","exit_code":...,"message":"...","hint":"..."}`).
- **Standardized Exit Codes**:
  - `0` `OK` | `1` `ERROR` | `2` `INVALID_ARGS` | `3` `NOT_FOUND` | `4` `CONFLICT` | `5` `BOUNDARY_VIOLATION` | `124` `TIMEOUT`
- **Strict Sandbox Root (`--root` / `AKIT_ROOT`)**: Canonicalizes symlinks and `..` to guarantee all file reads, writes, edits, and deletions stay inside the workspace (`rc=5` on escape).
- **Unified Short Hashes & Compact Lines**: 12-hex file hashes, 4-hex AST item hashes, 2-hex line hashes (`LINE:HH | text`), with `limit` / `truncated` / `omitted` caps everywhere.
- **Self-Describing**: `akit schema` outputs all 9 command schemas in one call; `akit skill` prints the embedded 1-page AI agent guide (`SKILL.md`).

---

## Commands (9-Command Core Set)

| Command | Purpose |
|---|---|
| `akit tree [paths...] [--depth N] [--glob PAT] [--with-stat] [--limit N]` | Deterministic sorted listing (excludes `.git`/`target`/`node_modules` by default) |
| `akit read <path[:start-end]>... [--limit N] [--max-bytes N]` | Batch 1-indexed reader with 12-hex hash & binary refusal |
| `akit search <pattern> [paths...] [--glob PAT] [--context N] [--limit N]` | Structured 1-indexed line/col search with bounded results |
| `akit write <path> --stdin [--expected-hash H] [--if-not-exists] [--dry-run]` | Atomic write with optimistic lock (`rc=4` + `current_hash` hint) |
| `akit ed <file> <outline\|show\|show-lines\|find\|check\|replace\|patch\|patch-lines\|replace-text\|insert-after\|delete\|tx\|undo\|redo\|history>` | Multi-language AST editor (**Rust, Python, TypeScript/TSX, JavaScript/JSX, Go, S-expr/Lisp/Scheme/Clojure/Tane**) + universal plain-text editor (`patch-lines`, `replace-text`) with `:HH`/`+OFF:HH` anchors, atomic `tx`, `--expected-hash`, `--verify` auto-rollback, and persistent undo/redo |
| `akit diff (<file_a> <file_b> \| <file> --rev <N>) [--context N]` | Structured hunk diff between files or against `akit ed` history |
| `akit fs <mkdir\|mv\|cp\|rm> <paths...> [--recursive] [--overwrite] [--dry-run]` | Sandbox-enforced file operations (refuses root deletion) |
| `akit run [--cwd DIR] [--timeout-ms N] [--max-output-bytes N] -- <cmd>` | Command runner with separated `stdout`/`stderr`, byte caps, and timeout (`rc=124`) |
| `akit env [--which <tool>...]` | OS, arch, sandbox root, cwd, and external CLI availability |

---

## Installation

### Homebrew (macOS & Linux)
```bash
brew install moli-green/tap/akit
```

### From Source (Cargo)
```bash
cargo install --git https://github.com/moli-green/akit
```

### Verify Installation
```bash
akit env --which cargo git
akit schema
```

### Teaching Your AI Agent to Use `akit`
`akit` embeds its own 1-page skill guide (`SKILL.md`). Print or install it directly from the binary:

```bash
# View embedded skill guide
akit skill

# Install as a global Antigravity skill (available in all projects)
mkdir -p ~/.gemini/config/skills/akit
akit skill > ~/.gemini/config/skills/akit/SKILL.md
```

---

## Testing & Benchmarking

```bash
cargo test
python3 bench/bench.py
```

## License
MIT — see [LICENSE](./LICENSE).
