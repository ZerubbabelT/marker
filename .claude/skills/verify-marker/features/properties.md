# Properties panel

With a layer selected, the right panel shows and edits its position, size, flex or grid layout, fill, border, shadow, text and export settings.

## Sub-features

- `prop-size` changes position and size.
- `prop-padding` changes one axis of padding and leaves the other sides alone.
- `prop-grid` turns a frame into a grid (third button of the ↓ → control), sets its columns, rows and gap (`8 24` is rows, then columns), and how many columns and rows a layer in it covers.
- `prop-fill` edits a colour, gradient or image, and keeps the layers under it.
- `prop-border` and `prop-shadow` keep dashed lines, inner shadows and second shadows when one value changes.
- `prop-text` sets size, weight, line height (`1.5`, or `24px`) and spacing.

## How to get to it (user POV)

- Select a layer on the canvas or in the `Design` tab. The panel on the right follows it.
- Click a value, type, press Enter or click elsewhere.

## Driving it with verify

Preconditions:

- `$v doctor` says `ok:`.
- One layer is selected: click its row in the layer tree. `$v mcp get_selection` names it.

- **Prepare a value.** `$v mcp update_styles '{"nodeIds":["swatch"],"styles":{"boxShadow":"0px 8px 20px 0px rgba(0, 0, 0, 0.3), inset 0px 0px 10px 0px #FF0000"}}'`, then select `swatch`.
- **Edit it.** `$v shot prop-before`, double-click the `X` field in the Shadow section, `$v type 12`, `$v key Return`.
- **Check.** `$v saved | jq -r '.nodes.swatch.styles.boxShadow'` starts with `12px 8px 20px 0px rgba(0, 0, 0, 0.3)` and still ends with the `inset` layer.
- **Proof.** `$v shot prop-after` shows both shadows on the artboard.

## Gotchas

- Double-click a field to select what's in it; a single click only puts the caret there.
- The panel scrolls. Shadow and Export are below the fold for text layers.
- GPUI can't blend, so the Blending menu changes only HTML exports.
