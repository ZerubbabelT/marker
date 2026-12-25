# Export and share

A layer can be saved as a PNG, SVG or HTML file, or copied as HTML, CSS, React or JSON. Share publishes the file as a read-only web page.

## Sub-features

- `export-png`, `export-svg`, `export-html` write a file to the export folder.
- `export-copy` puts HTML, CSS, React + Tailwind or JSON on the clipboard.
- `share-page` publishes, updates and stops a public link.

## How to get to it (user POV)

- Select a layer, right panel, `Export` at the bottom: format, then `Export <name>`.
- Right-click a layer, `Copy as`.
- The share button at the top right.

## Driving it with verify

Preconditions:

- `$v doctor` says `ok:`.
- One layer is selected.

- **Export.** Scroll the right panel to `Export` (`$v scroll 1350 600 40`), choose a format, click `Export …`. The panel answers `Saved <path>`.
- **Check the file.** Open the PNG. Render the SVG or HTML with `chromium --headless --screenshot=<png> file://<path>` and compare it with a `$v shot` of the canvas: rotation, Pen paths, shadows and clipping must match.
- **Agents' version.** `$v mcp get_screenshot '{"nodeId":"swatch","scale":2}' export` uses the same code as PNG export.
- **Copy as.** Right-click, `Copy as`, `CSS`. `DISPLAY=<from doctor> xclip -o -selection clipboard` (needs `xclip`) prints one `property: value;` per line with plain quotes.

## Gotchas

- `launch` points exports at the evidence folder (`MARKER_EXPORT_DIR`). A normal marker writes to `~/Downloads`.
- Never press `Share` in a check: it publishes to the real public site. The page draws its artboards with the SVG export code, so check that.
- PNG export stops at 64 megapixels and scales down to fit.
