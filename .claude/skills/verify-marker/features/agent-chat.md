# Agent chat

The `Agent` tab talks to the user's own Claude Code, Codex or OpenCode. The agent works on the open file, its edits show live, and the whole turn is one undo step.

## Sub-features

- `agent-pick` picks a model: Claude Code, Codex or OpenCode, search, `Show more`, reasoning level.
- `agent-turn` sends a prompt and shows replies, tool rows and screenshots.
- `agent-undo` undoes a whole turn with one Ctrl+Z.
- `agent-errors` shows why a turn failed.

## How to get to it (user POV)

- `Agent` tab at the top of the left panel.
- The model button under the message box, or Ctrl+1 to Ctrl+9 while the picker is open.

## Driving it with verify

Preconditions:

- `$v doctor` says `ok:`.
- `claude --version` or `codex --version` works and is signed in. A turn spends the user's plan, so use the cheapest model and one short prompt.

- **Open.** Click `Agent`. The empty chat shows suggestions.
- **Pick.** Click the model button; the picker lists what each CLI offers. Type part of a name, press Enter. The button shows the choice.
- **Turn.** `$v shot agent-before`, click the message box, `$v type "Make the blue dot red"`, `$v key Return`. Tool rows appear, then a reply and `Designed for Ns`.
- **Check.** `$v saved | jq '.nodes.dot.styles.background'` changed.
- **Undo.** Click the canvas, `$v key ctrl+z` once. The colour is back.

## Gotchas

- Without spending anything: point `MARKER_CODEX` at a stand-in script (see `a_codex_turn_runs_and_resumes` in `src/app/tests.rs`) before `$v launch`.
- The model list comes from the CLI and takes a second the first time.
- A Codex account that has run out of usage fails with its own message. That is `agent-errors` working.
