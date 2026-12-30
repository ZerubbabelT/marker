# MCP tools

An agent (Claude Code, Codex, Cursor) reads and edits the open file through marker's MCP server. Its edits show on the canvas as they arrive, with a dotted glow on the artboard it works on, and Ctrl+Z undoes them.

## Sub-features

- `mcp-read` lists pages, trees, selection, laid-out boxes and screenshots.
- `mcp-write` creates artboards and layers, from HTML or one at a time, on any page.
- `mcp-guide` tells an agent how to design well (`assets/design-guide.md`), and `get_basic_info` which fonts, sizes and colors the file already uses.
- `mcp-notes` answers an edit or a screenshot with what looks wrong: text that's cut off, sticks out, overlaps or is hard to read, and styles marker doesn't draw.
- `mcp-pictures` takes inline `<svg>`, `data:` images and `https:` photos, and saves them next to the file.
- `mcp-errors` answers bad ids and missing arguments with an error, not a success.
- `mcp-name` lets an agent name the file, and reminds it to while the file is still called Untitled.
- `mcp-undo` makes an agent's edits one undo step.

## How to get to it (user POV)

- Right panel with nothing selected, `Connect more agents`, then the agent's name.
- Menu (top left), `Copy MCP URL`.
- The Agent tab: the built-in agent uses the same tools.

## Driving it with verify

Preconditions:

- `$v doctor` says `ok:`.
- `welcome` is the file in front.

- **Read.** `$v mcp get_basic_info` lists `Page 1` and its artboards. `$v mcp get_tree_summary '{"nodeId":"page-1"}'` prints the page's layers.
- **Write.** `$v shot mcp-before`, then `$v mcp write_html '{"parentId":"page-1","html":"<div style=\"width:300px;height:200px;background:#1D4ED8\"></div>"}'`. It answers `created` with an id, and `$v shot mcp-after` shows a blue artboard to the right of the others (press `shift+1` to fit the page).
- **Layout.** `$v mcp get_computed_styles '{"nodeIds":["<that id>"]}'` gives an `x` past the last artboard.
- **Notes.** `write_html` with grey text (`color:#bbb` on white) and `backdrop-filter:blur(4px)` answers with a note for each. Give the text a dark color: `get_screenshot` no longer lists it. `$v mcp` prints only the first part of an answer, so read these with `curl`.
- **Pictures.** `write_html` with an `<svg>` icon that uses `currentColor` and an `<img src="https://…">`: both show in `$v shot`, and their files are in `assets/<file id>` in the data folder. An address that doesn't exist comes back as a note.
- **Later sections.** Write an artboard with `font-family` and `color`, then a section into it with neither: its text has both.
- **Errors.** `$v mcp update_styles '{"styles":{"width":1}}'` exits 1 and says `nodeIds must be an array`.
- **Name.** In a new tab, `write_html` answers with a reminder to use `rename_file`. After `$v mcp rename_file '{"name":"Pricing card"}'` the tab shows the name and the reminder is gone.
- **Undo.** `$v click 700 860`, `$v key ctrl+z`. The artboard is gone from `$v shot mcp-undone` and from `$v saved`.

## Gotchas

- With no `fileId`, tools act on the file in front. On the dashboard they act on the last one that was.
- `get_screenshot` is limited to 4096 px on its longest side and scales down to fit. PNG export isn't.
- A second marker on the same port runs without MCP and says so in `$v log`.
