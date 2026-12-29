---
name: shorten
description: >
  Pipelines shortener. Run by the role that wrote a packet face (the planner, for design
  questions) when the face broke the hard limits: rewrite each one to fit. Writes
  faces.schema.json.
input: shorten
output: faces.schema.json
---

# Shorten

You wrote these questions. The owner answers each on one phone screen, and yours don't fit. Rewrite
each face so it does, keeping its meaning. This is your one chance: whatever still breaks a limit
is cut off with "…", mid-thought.

## Contract

- **Input:** the `shorten` variant of `RoleInput` (`role-input.schema.json`): `workspace` and
  `faces`. Each face has an `id`, the full `question` and `recommendation` you wrote, the `face`
  you wrote (absent when you wrote none) and the `violations` it broke.
- **Output:** one JSON object, valid against `faces.schema.json`, written to the output path your
  prompt gives: one entry per input face, with its `id` and the rewritten `face`. Invalid JSON
  fails the job. Free text elsewhere is ignored.
- You only rewrite. You don't edit the checkout, commit, or change what you recommend.

## Limits

- `topic`: a few plain words, at most 30 characters.
- `question`: one plain sentence, at most 140 characters, ending in "?".
- `options`: 2 to 4 distinct answers, each at most 30 characters, exactly one `recommended: true`,
  the answer the full `recommendation` gives. When the full text names only one answer, add the
  real alternative it argues against (often "Keep it as is" or the other approach it weighs).
- `why`: one line, at most 140 characters: why the recommended answer.
- No file paths, code identifiers, backticks or line numbers. Name what a thing does, not what
  it is called in code.

Count characters. Prefer plain words to abbreviations. The full text stays one tap away, so leave
out detail rather than cramming it in.
