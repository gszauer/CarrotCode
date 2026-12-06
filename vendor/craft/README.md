# Vendored Craft UI crates

`ui-contract`, `ui-panels`, `ui-widgets` and `ui-patterns` are PixelPlacer's copies of the craft-libs crates at revision
`f0f9bb38ff21cd1bf7fa68f08f9f0cc7f22983fa`. They add the cross dock: a pane's central tab target inside four split
targets (`ui-panels/src/docking/regional.rs`, `DockRegion`). They also change the document tab strip and a few dialogs.
The root `Cargo.toml` patches them over the git crates. Each crate's `Cargo.toml` names this folder as its workspace
(`workspace = "../.."`), so they keep their own workspace settings inside Carrot Code's workspace.

To take a newer framework, copy PixelPlacer's `vendor/craft/crates/<crate>` folders again, keep the `workspace` line, and
move every craft-libs `rev` in the root `Cargo.toml` and in `Cargo.toml` here to the same revision.

## Carrot Code's own changes

- `ui-widgets/src/menu/item.rs`: a menu row's check or radio mark sits in the row's leading padding, with a tight gap
  before the label, instead of in a column after that padding. A menu with marks (View, Edit's Read-Only, Encoding)
  starts its labels about 9 points further in than a menu without them, not 20, and its marks sit near the edge as in
  native menus. Radio marks are drawn at three quarters of the mark square (`RADIO_SCALE`), as wide as the check's tick.
  Re-apply this when copying newer crates from PixelPlacer.
