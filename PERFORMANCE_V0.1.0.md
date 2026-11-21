# v0.1.0 performance investigation

## Reproduction

Investigated the `screenrecording-2026-11-21_14-40-05.mp4` recording and source at tag `v0.1.0` (`2ed5d92e8679cca26cb2cd8a9b4582b033a7938c`).

The recording is 37.22 seconds at 60 fps (1916x1070). It shows Marker interacting with a large mobile-style design: moving/resizing/layering a UI mockup while the right-side properties and layers panels remain visible.

Clip frame-cadence sampling found similar p95 update gaps in both applications:

- Paper: p95 3 frames, maximum 26 frames
- Marker: p95 4 frames, maximum 33 frames

This recording alone cannot prove the main-thread source of the lag. The code and benchmark below identify the likely source.

## Finding: drag and resize rebuild the entire layout

The direct hot path is:

1. `drag_update()` changes `left`, `top`, `width`, or `height` and increments `tab.rev` on every pointer move:
   - `src/app/canvas.rs:477`
   - `src/app/canvas.rs:578`
   - `src/app/canvas.rs:864`
2. `ensure_layout()` treats `rev` as the layout cache key, so one pointer move invalidates the layout:
   - `src/editor/tab.rs:411`
3. `canvas_element()` calls `ensure_layout()` before recording a frame:
   - `src/app/canvas.rs:121`
4. `ensure_layout()` calls `canvas::layout_page()` for the whole current page:
   - `src/editor/tab.rs:413`
   - `src/canvas.rs:1160`

`layout_page()` rebuilds a Taffy tree for every page root and then traverses every visible node. Text nodes are also shaped as part of layout:

- `src/canvas.rs:1168`
- `src/canvas.rs:1189`
- `src/canvas.rs:1240`

The full layout then happens before the canvas record path paints the page again at `src/app/canvas.rs:882`.

## Benchmark

Measured the release build of v0.1.0 on the existing welcome fixture, adding representative text nodes to scale node count. Each result is the mean of 20 runs.

| Nodes | Full layout | Canvas shape recording |
|---:|---:|---:|
| 22 | 1.780 ms | 0.359 ms |
| 47 | 3.927 ms | 0.872 ms |
| 72 | 6.954 ms | 1.612 ms |
| 122 | 12.850 ms | 2.571 ms |
| 222 | 24.426 ms | 4.578 ms |

At 222 nodes, layout alone can consume 24.4 ms per move. Layout plus shape recording is about 29 ms, leaving no 60 Hz headroom. This is CPU work on the UI path: moving the pointer once can rebuild and reshape the whole page.

## Additional UI cost found

Marker has a custom cursor implementation that generates a 64 px source cursor and Xcursor variants at nominal sizes 24, 32, 48, and 64 px:

- `src/app/cursor.rs:9`
- `src/app/cursor.rs:14`
- `src/app/cursor.rs:31`
- `src/app/cursor.rs:54`

The cursor is only 64 px source data; its apparent size is also controlled by Wayland/Xcursor nominal-size selection. This does not explain the drag lag, but it can explain the cursor appearing larger than smaller design-tool cursors. It should be tested at nominal 24/32 px independently of canvas performance.

## Ranked recommendations

1. **Do not invalidate the full layout for `Move`/`Resize` transforms.** Update only the moved geometry initially, then relayout the affected subtree or defer one layout pass to a bounded frame budget.
2. **Cache text layout.** `galley()` currently calls cosmic-text layout each time. Layout and paint can use the same cached result for unchanged text, wrapping, scale, font, and opacity.
3. **Separate interaction state from document revision.** Drag preview state should not increment the persisted document revision or cache key until pointer release.
4. **Profile the live recording fixture.** Add a timing loop around `ensure_layout()`, `record_canvas()`, and `Painter.paint()` with frame timestamps. This is necessary to quantify the exact cost on the 100+ node document used in the recording.
