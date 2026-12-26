# The README does not say that some agents need GATR_SESSION

2026-12-26

"The queue is fair" in `README.md` says that sessions take turns, and its rules
to paste do not mention `GATR_SESSION`. `src/identity.rs` knows the sessions of
Claude Code and Gemini CLI only: the jobs of any other agent take turns by
repository, so two Codex sessions in one repository count as one.
`docs/sizes-and-priority.md` and the website say so.

Add a sentence to the README, and one to the rules for the agents that need it.
See also [the harness markers](agent-harness-markers.md).
