Labels: docs, good first issue

# Document and verify a Claude Code hook setup

Add `docs/claude-code.md` with a working `settings.json` hook (`UserPromptSubmit` and/or `PostToolUse` on `Bash`) that calls `agent-undo snap`. Verify it with a real Claude Code session and paste the observed `agent-undo log`. Note the hook must never block the agent (exit 0 on failure).
