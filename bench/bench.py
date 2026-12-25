#!/usr/bin/env python3
"""
Reproducible benchmark comparing `akit` vs traditional POSIX shell workflows
on the `akit` Rust codebase itself.

Measures:
  - Output bytes & estimated tokens (~chars / 4)
  - Command round-trips (agent turns)
  - Wall-clock latency (median of N runs, ms)
"""

import json
import os
import shutil
import statistics
import subprocess
import tempfile
import time
from pathlib import Path

REPO = Path(__file__).resolve().parent.parent
AKIT = str(REPO / "target" / "release" / "akit")
RUNS = 5


def est_tokens(text: str) -> int:
    # Standard rough rule-of-thumb for English/code: ~4 chars per token
    return max(1, (len(text) + 3) // 4)


def run_cmd(cmd, cwd=None, stdin_data=None):
    t0 = time.perf_counter()
    p = subprocess.run(
        cmd,
        cwd=cwd or str(REPO),
        input=stdin_data,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        text=True,
    )
    dt_ms = (time.perf_counter() - t0) * 1000.0
    return p.returncode, p.stdout, p.stderr, dt_ms


def bench_median(fn, runs=RUNS):
    times = []
    last_out = ""
    for _ in range(runs):
        out, dt = fn()
        last_out = out
        times.append(dt)
    return last_out, statistics.median(times)


def main():
    if not Path(AKIT).exists():
        raise SystemExit(f"akit binary not found at {AKIT}; run cargo build --release first")

    results = []

    # ------------------------------------------------------------------
    # Scenario 1: Repo discovery (target/ excluded by default in akit)
    # ------------------------------------------------------------------
    def posix_find():
        _, out, _, dt = run_cmd(["find", ".", "-maxdepth", "3"])
        return out, dt

    def akit_tree():
        _, out, _, dt = run_cmd([AKIT, "--root", str(REPO), "tree", "--depth", "3"])
        return out, dt

    p_out, p_ms = bench_median(posix_find)
    a_out, a_ms = bench_median(akit_tree)
    results.append({
        "scenario": "1. Repo structure discovery",
        "posix_cmd": "find . -maxdepth 3",
        "akit_cmd": "akit tree --depth 3",
        "posix_bytes": len(p_out.encode()),
        "akit_bytes": len(a_out.encode()),
        "posix_tok": est_tokens(p_out),
        "akit_tok": est_tokens(a_out),
        "posix_turns": 1,
        "akit_turns": 1,
        "posix_ms": round(p_ms, 2),
        "akit_ms": round(a_ms, 2),
    })

    # ------------------------------------------------------------------
    # Scenario 2: Inspect a single function in a large file (cmd_ed.rs)
    # ------------------------------------------------------------------
    def posix_read_full():
        _, out, _, dt = run_cmd(["nl", "-ba", "src/cmd_ed.rs"])
        return out, dt

    def akit_outline_show():
        _, o1, _, t1 = run_cmd([AKIT, "--root", str(REPO), "ed", "src/cmd_ed.rs", "outline"])
        _, o2, _, t2 = run_cmd([AKIT, "--root", str(REPO), "ed", "src/cmd_ed.rs", "show", "parse_line_anchor"])
        return o1 + o2, t1 + t2

    p_out, p_ms = bench_median(posix_read_full)
    a_out, a_ms = bench_median(akit_outline_show)
    results.append({
        "scenario": "2. Inspect 1 function in 670-line file",
        "posix_cmd": "nl -ba src/cmd_ed.rs",
        "akit_cmd": "akit ed outline + show parse_line_anchor",
        "posix_bytes": len(p_out.encode()),
        "akit_bytes": len(a_out.encode()),
        "posix_tok": est_tokens(p_out),
        "akit_tok": est_tokens(a_out),
        "posix_turns": 1,
        "akit_turns": 2,
        "posix_ms": round(p_ms, 2),
        "akit_ms": round(a_ms, 2),
    })

    # ------------------------------------------------------------------
    # Scenario 3: Multi-file targeted read (3 files)
    # ------------------------------------------------------------------
    def posix_multi_read():
        _, o1, _, t1 = run_cmd(["nl", "-ba", "Cargo.toml"])
        _, o2, _, t2 = run_cmd(["sh", "-c", "nl -ba src/main.rs | sed -n '1,20p'"])
        _, o3, _, t3 = run_cmd(["sh", "-c", "nl -ba src/core.rs | sed -n '1,20p'"])
        return o1 + o2 + o3, t1 + t2 + t3

    def akit_multi_read():
        _, out, _, dt = run_cmd([
            AKIT, "--root", str(REPO), "read",
            "Cargo.toml", "src/main.rs:1-20", "src/core.rs:1-20",
        ])
        return out, dt

    p_out, p_ms = bench_median(posix_multi_read)
    a_out, a_ms = bench_median(akit_multi_read)
    results.append({
        "scenario": "3. Multi-file targeted read (3 files)",
        "posix_cmd": "3x nl/sed commands",
        "akit_cmd": "akit read Cargo.toml src/main.rs:1-20 src/core.rs:1-20",
        "posix_bytes": len(p_out.encode()),
        "akit_bytes": len(a_out.encode()),
        "posix_tok": est_tokens(p_out),
        "akit_tok": est_tokens(a_out),
        "posix_turns": 3,
        "akit_turns": 1,
        "posix_ms": round(p_ms, 2),
        "akit_ms": round(a_ms, 2),
    })

    # ------------------------------------------------------------------
    # Scenario 4: Codebase search (bounded vs unbounded)
    # ------------------------------------------------------------------
    def posix_grep():
        _, out, _, dt = run_cmd(["grep", "-rn", "AkitError", "src"])
        return out, dt

    def akit_search():
        _, out, _, dt = run_cmd([
            AKIT, "--root", str(REPO), "search", "AkitError", "src", "--limit", "10",
        ])
        return out, dt

    p_out, p_ms = bench_median(posix_grep)
    a_out, a_ms = bench_median(akit_search)
    results.append({
        "scenario": "4. Codebase search ('AkitError')",
        "posix_cmd": "grep -rn AkitError src",
        "akit_cmd": "akit search AkitError src --limit 10",
        "posix_bytes": len(p_out.encode()),
        "akit_bytes": len(a_out.encode()),
        "posix_tok": est_tokens(p_out),
        "akit_tok": est_tokens(a_out),
        "posix_turns": 1,
        "akit_turns": 1,
        "posix_ms": round(p_ms, 2),
        "akit_ms": round(a_ms, 2),
    })

    # ------------------------------------------------------------------
    # Scenario 5: Multi-edit atomic transaction (2 patches + verify check)
    # ------------------------------------------------------------------
    tmp = Path(tempfile.mkdtemp(prefix="akit_bench_"))
    try:
        shutil.copy(REPO / "src" / "main.rs", tmp / "main.rs")
        # Grab current line hashes for two lines in main.rs
        _, show_out, _, _ = run_cmd([AKIT, "--root", str(tmp), "ed", "main.rs", "show", "main"])
        show_json = json.loads(show_out)
        # Find the "tree" and "env" dispatch lines
        h_tree = next(l.split()[0].split(":")[1] for l in show_json["lines"] if '"tree" =>' in l)
        h_env = next(l.split()[0].split(":")[1] for l in show_json["lines"] if '"env" =>' in l)

        tx_script = (
            f"patch main :{h_tree}\n"
            f'        "tree" => cmd_tree::run(sub_args, &sandbox), // bench\n'
            f".\n"
            f"patch main :{h_env}\n"
            f'        "env" => cmd_env::run(sub_args, &sandbox), // bench\n'
            f".\n"
        )

        def akit_tx_edit():
            shutil.copy(REPO / "src" / "main.rs", tmp / "main.rs")
            _, out, _, dt = run_cmd(
                [AKIT, "--root", str(tmp), "ed", "main.rs", "tx", "--stdin"],
                stdin_data=tx_script,
            )
            return out, dt

        def posix_rewrite_and_verify():
            shutil.copy(REPO / "src" / "main.rs", tmp / "main.rs")
            t0 = time.perf_counter()
            src = (tmp / "main.rs").read_text()
            src2 = src.replace(
                '"tree" => cmd_tree::run(sub_args, &sandbox),',
                '"tree" => cmd_tree::run(sub_args, &sandbox), // bench',
            ).replace(
                '"env" => cmd_env::run(sub_args, &sandbox),',
                '"env" => cmd_env::run(sub_args, &sandbox), // bench',
            )
            (tmp / "main.rs").write_text(src2)
            # In a naive workflow, agent outputs full file (~6.5KB) + re-reads to confirm
            dt = (time.perf_counter() - t0) * 1000.0
            return src2, dt

        p_out, p_ms = bench_median(posix_rewrite_and_verify)
        a_out, a_ms = bench_median(akit_tx_edit)
        results.append({
            "scenario": "5. 2-spot edit + syntax check + context",
            "posix_cmd": "full-file rewrite + re-read",
            "akit_cmd": "akit ed tx (2x :HASH patch + tree-sitter)",
            "posix_bytes": len(p_out.encode()),
            "akit_bytes": len(a_out.encode()),
            "posix_tok": est_tokens(p_out),
            "akit_tok": est_tokens(a_out),
            "posix_turns": 2,
            "akit_turns": 1,
            "posix_ms": round(p_ms, 2),
            "akit_ms": round(a_ms, 2),
        })
    finally:
        shutil.rmtree(tmp, ignore_errors=True)

    # Print Markdown table
    print("| Scenario | Traditional (est. tokens) | `akit` (est. tokens) | Token Reduction | Turns | `akit` Latency |")
    print("|---|---:|---:|---:|---:|---:|")
    for r in results:
        red = (1.0 - r["akit_tok"] / max(1, r["posix_tok"])) * 100.0
        sign = f"-{red:.1f}%" if red >= 0 else f"+{-red:.1f}%"
        turns = f'{r["posix_turns"]} -> {r["akit_turns"]}'
        print(
            f'| {r["scenario"]} | {r["posix_tok"]:,} tok ({r["posix_bytes"]:,} B) '
            f'| {r["akit_tok"]:,} tok ({r["akit_bytes"]:,} B) | **{sign}** | {turns} | {r["akit_ms"]:.1f} ms |'
        )


if __name__ == "__main__":
    main()
