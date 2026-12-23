# Three BiDi marks reach the terminal

2026-12-07

`state::sanitize`, the same set as hudr's, strips the BiDi embeddings, overrides
and isolates from what a record holds, but keeps the marks U+200E, U+200F and
U+061C. They change the direction of neutral characters near them but cannot
reverse a run of text.

Options:

- Keep them.
- Strip them too, in `is_disallowed_control`.

Recommendation: keep them, as they belong in right-to-left text and cannot
reverse a run. A recommendation, not an answer.
