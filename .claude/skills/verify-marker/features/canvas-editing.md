# Edit on the canvas

The canvas is where layers are selected, drawn, typed into, moved, copied and grouped. Every change saves at once and can be undone.

## Sub-features

- `edit-select` selects by click, Shift+click, Ctrl+A, and with Enter / Escape to go in and out.
- `edit-text` writes and edits text in place, and keeps it when the tab or app closes mid-typing.
- `edit-move` nudges and duplicates every selected layer.
- `edit-group` groups and ungroups without moving anything, hidden layers included.
- `edit-comment` leaves a comment and gets the shortcuts back afterwards.
- `edit-undo` steps back and forward.

## How to get to it (user POV)

- Tool rail on the left edge of the canvas, or its keys: V, H, F, R, T, P, C.
- Right-click on the canvas for the same commands as the shortcuts.
- The layer tree in the `Design` tab selects, renames, hides and locks.

## Driving it with verify

Preconditions:

- `$v doctor` says `ok:`.
- `welcome` is in front.
- `$v click 700 860` put the focus on the canvas.

- **Select.** `$v key ctrl+a`, then `$v mcp get_selection` lists every artboard.
- **Nudge all.** Note `left` for two artboards from `$v saved`, press `$v key Right`. Both are 1 higher.
- **Duplicate all.** `$v key ctrl+d`. The copies sit to the right of the originals and are the new selection.
- **Undo.** `$v key ctrl+z ctrl+z`. `$v saved` has the first values back.
- **Type.** `$v key Escape t`, `$v click 700 860`, `$v type "Kept"`, then `$v click` the tab's × without pressing anything else. `$v saved | jq '.nodes[] | select(.textValue=="Kept")'` finds it.
- **Comment.** `$v key c`, click an artboard, `$v key Escape`, then `$v key v`. The rail shows the Select tool, so shortcuts work again.
- **Proof.** `$v shot` before and after each step, plus the `$v saved` values.

## Gotchas

- Shortcuts do nothing until the canvas has the focus; a panel field keeps it after typing.
- While text is edited in place, letters go into the text. Escape ends it.
- The same edit repeated within a second joins the last undo step.
- Closing the window or quitting must save typed text too. `$v stop` deletes the data folder, so read `$v saved` before it.
