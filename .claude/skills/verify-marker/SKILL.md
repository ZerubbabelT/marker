---
name: verify-marker
description: Launch and drive the real marker desktop app (Rust + GPUI) in a hidden X display with its own files and port, and capture proof. Use after changing the canvas, panels, agent tab, MCP tools, exports or share page, when asked to run, screenshot or verify marker, or before calling a change done.
---

# Verify marker

marker is a desktop design tool with a built-in MCP server. A person touches the window; an agent touches MCP. This skill starts a private copy of the app that shares nothing with the one the user has open, drives both sides, and keeps the proof.

Everything goes through one script, run from the repo root:

```bash
v=.claude/skills/verify-marker/scripts/verify
```

It needs `Xvfb`, `xdotool`, `import` (ImageMagick), `jq`, `curl` and `ss`.

## Launch

```bash
cargo build                 # debug build; a cold one takes several minutes and about 3 GB of target/
$v launch                   # or: $v launch <binary> <port>
```

It starts a hidden display, then marker with an empty data folder, port 39980 and 100% app zoom, waits for the server line and the window, and runs the doctor. It ends with `ok: pid … on :N`. An empty data folder opens the example file, id `welcome`.

- Start with your own files: `VERIFY_SEED=<folder of <id>.json files> $v launch`.
- A second copy at the same time: give it its own folder and port, `VERIFY_RUN=/tmp/second $v launch '' 39981`, and the same `VERIFY_RUN` on every later command.
- Compare with a released version: `$v launch <downloaded marker binary>`.

## Doctor

```bash
$v doctor
```

Read-only. Checks that the process is the binary you launched and newer than `src/`, that it owns the port, that its window exists, and that MCP answers. Run it first when anything looks off.

## Drive

| Command | Does |
| --- | --- |
| `$v key ctrl+z` | press keys (xdotool names), `key t` for the Text tool |
| `$v type "Hello"` | type text where the focus is |
| `$v click X Y [2]` | click, or double-click |
| `$v drag X1 Y1 X2 Y2` | press, move, release |
| `$v scroll X Y [steps] [4]` | scroll down there, or up with `4` |
| `$v mcp <tool> '<json>'` | call an MCP tool, as an outside agent does |
| `$v saved [file id]` | the file as saved on disk |
| `$v log` | what the app printed |

GPUI draws everything itself, so there are no selectors. Prefer keyboard shortcuts and MCP over clicks. When you do click, take a `shot` first and read the position from it; the window is 1480x920 at the top left of the display. Click the canvas once before using canvas shortcuts. Every command waits until the app goes idle, so no sleeps are needed.

MCP tools: `$v mcp get_basic_info`, `get_tree_summary`, `get_selection`, `get_computed_styles`, `write_html`, `update_styles` and the rest of `src/mcp.rs`. They act on the file in front unless you pass `fileId`.

## Evidence

```bash
$v shot after-undo                                        # the window
$v mcp get_screenshot '{"nodeId":"swatch"}' swatch        # one layer, drawn by the export code
```

Pictures go to `target/verify-evidence/` (git ignores it; change it with `VERIFY_EVIDENCE`). For a proof:

- Use the path a person uses: the shortcut, the menu, the panel field. MCP is the user path only for agent features.
- Capture the state before, the action and the state after, then open the pictures and look at them.
- Check the side effect too: `$v saved` for anything that edits the file, the file on disk for an export.
- The canvas (GPUI) and `get_screenshot` (resvg) are two different drawing programs. A drawing change needs a `shot` and a `get_screenshot`.
- `cargo test` passing isn't proof. Its windows are fake and draw nothing.

## Cleanup

```bash
$v stop
```

Stops only the two processes `launch` started, after checking they are still the same programs, and deletes the private data folder. Evidence stays. Run it after failed attempts too.

## Helpers

`scripts/verify` is the only one. Run it with no arguments for its commands.

## Features

Read [features/README.md](features/README.md), then the file for what you changed.
