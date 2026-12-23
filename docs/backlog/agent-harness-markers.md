# Confirm the harness markers gatr reads

2026-12-07

`identity::agent` and `identity::session` confirm only Claude Code's
`CLAUDECODE` and `CLAUDE_CODE_SESSION_ID`. `GEMINI_CLI` (agent `gemini`),
`OPENCODE` (agent `opencode`) and `GEMINI_SESSION_ID` are best-effort, taken
from reports of what those harnesses export, and no Codex marker is known.

To confirm, read each harness's source for the variables it exports to child
commands. Until then a wrong guess only mislabels `status` output.
