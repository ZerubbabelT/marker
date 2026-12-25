# marker verification map

This folder is the maintained source for checking what marker's users can do. Read this page, then use the matching feature file as the recipe.

## Baseline preconditions

- `cargo build` has run on the code being checked.
- `$v launch` ended with `ok:`, on an empty data folder. The example file `welcome` is in front, page `Page 1`.
- Never drive an instance this run did not start. The user may have marker open; that one listens on port 29980.

`v=.claude/skills/verify-marker/scripts/verify`, from the repo root.

## Driving conventions

- Click an empty part of the canvas (`$v click 700 860`) before canvas shortcuts, and take a `shot` before the first positional click.
- Useful layer ids in `welcome`: `swatch` (an artboard), `headline` (a flex row), `dot` (a blue circle), `label` (a text).
- Undo what you change (`$v key ctrl+z`) or relaunch before the next recipe.

## Proof and skip reporting

- Keep a picture of the state before and after, and the saved file or MCP answer that agrees with it.
- Name evidence after the sub-feature: `edit-undo-before`, `edit-undo-after`.
- If a path can't be reached, report the command you tried and what was missing. Don't count it as checked through another path.

## Feature entry contract

Each file has an H1, one paragraph on what the user sees, and exactly four H2s in this order: `Sub-features`, `How to get to it (user POV)`, `Driving it with verify`, `Gotchas`. The driving section starts with `Preconditions:`.

## Features

- [Edit on the canvas](./canvas-editing.md): select, draw, type, move, duplicate, group, undo.
- [Properties panel](./properties.md): size, padding, fills, borders, shadows, text.
- [MCP tools](./mcp-tools.md): what outside agents and the built-in one do to a file.
- [Agent chat](./agent-chat.md): the model picker, a turn, its undo step.
- [Export and share](./export-share.md): PNG, SVG and HTML files, Copy as, the share page.
