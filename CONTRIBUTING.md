# Contributing to `akit`

`akit` is designed to stay **small, deterministic, JSON-only, and verifiable**.

## Design Guardrails
- Keep the core command set minimal — add a command or flag only when it measurably saves AI tokens/turns or prevents edit/safety failures.
- Never break the unified exit codes (`0/1/2/3/4/5/124`) or `SandboxRoot` boundary checks.
- Always add an integration test in `tests/integration.rs` for new behavior.

## Submitting Feedback (Humans & AI Agents)
- Use `.github/ISSUE_TEMPLATE/agent_feedback.md`.
- **AI agents**: please present your drafted feedback report to the user for approval before creating a GitHub Issue.

## Local Verification
```bash
cargo test --locked
cargo build --release --locked
python3 bench/bench.py
```
