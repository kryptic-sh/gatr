# Confirm the harness markers gatr reads

2026-12-07

`identity::agent` and `identity::session` confirm only Claude Code's
`CLAUDECODE` and `CLAUDE_CODE_SESSION_ID`. `GEMINI_CLI` (agent `gemini`),
`OPENCODE` (agent `opencode`) and `GEMINI_SESSION_ID` are best-effort, taken
from reports of what those harnesses export, and no Codex marker is known.

To confirm, read each harness's source for the variables it exports to child
commands. Until then a wrong agent marker only mislabels `status` output, but a
missing session id also changes whose turn it is: such jobs take turns by
repository (`rank::FairnessKey`), so two sessions of that harness in one
repository count as one.
