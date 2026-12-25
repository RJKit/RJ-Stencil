# Development

How to build, test and run StencilCraft on each supported platform.

## Build and test

```sh
cargo test                      # workspace tests
cargo run --release -p stencilcraft            # desktop app
cargo run --release -p stencilcraft-cli -- run --in examples/starter.stencilcraft --export out.svg
packaging/linux/install-flatpak.sh             # build and install as a user Flatpak (Linux)
```

Quality gates before every commit:

```sh
cargo xtask ci    # fmt --check, clippy -D warnings, tests, layering
```

The no-panic clippy lints are workspace-level (`unwrap_used`, `expect_used`, `panic`,
`unreachable`, `todo`, `unimplemented` are all `deny`); `clippy.toml` re-allows them in
tests. Shipped code returns `Result`/`Option` — see AGENTS.md › "Never crash".

## Localization

The optional shared translation data lives in [craft-i18n](https://github.com/storytold/craft-i18n).
Set `CRAFT_I18N_DIR` to an absolute path to its checkout when building. Without it, StencilCraft
continues to build and run in English. The Preferences language picker shows the available
app catalogs and missing translations fall back to English. Translations are contributed in the
shared catalog repository, not in application source files.

`cargo xtask i18n-report` runs the focused menu, tool and New Document pseudo-locale audit and
prints the missing catalog keys per embedded language. This is a starting inventory, not a
complete every-panel visual audit. Filenames and user-defined preset names are kept literal.

## Where the UI code lives

The desktop app is `apps/stencilcraft/src`. `main.rs` keeps the shell (`StencilApp`, dock,
canvas, menus); the Geometry, Operations and Profiles features live in their own modules.
From the first frame, `StencilApp::editor_shell` uses `craft_ui::shell::AppShell` to place the
title, options, status and tool rail around `DockArea`. Home uses `StartScreen`. New Document
uses the shared `TabStrip` and `TileGrid` with StencilCraft's machine filters, preset data
and cutting settings. Use craft-ui components for new controls and layout. Keep document
geometry, tool overlays and preview artwork in content painters or the canvas.

Use craft-ui menus and tooltips for canvas actions. Define shortcuts with
`craft_keymap::Chord` so menu hints and key handling agree. Canvas tools take one
`framework::CanvasInput` snapshot per pass. It combines the shared pointer frame
with the canvas response so a click on an overlay cannot start a drawing gesture.

Read activation from each Craft component's output. Reserve raw pointer
responses for canvas gestures that need the button, position or drag owner.
Use `craft_ui::runtime::cursor` for tool and drag cursors, `runtime::frame`
for in-frame repaints and `ClipboardHandle` for clipboard writes. Give workers
a `craft_host::Wake` from `framework::root_wake` before leaving the UI thread.
The workspace Clippy check enforces the method list in `clippy.toml`, including
stock controls, row layouts and direct runtime calls.

Use `ContentPainterCx::with_draw` for lines, handles, text and textures. The
renderer can pass batches of document paths and meshes through `data_shapes`
to avoid rebuilding them one primitive at a time.

The reasoning and what stays in `main.rs` are in
[`adr/0002-ui-module-structure.md`](adr/0002-ui-module-structure.md).

| Module | Responsibility |
| --- | --- |
| `main.rs` | shell, dock, canvas, menus, inspector, `StencilApp` |
| `rows.rs` | row keys, row sources, drag payloads |
| `operation_actions.rs` | operation actions applied to shapes and rows |
| `bulk.rs` | bulk operation creation and its confirmation, select-similar |
| `geometry_panel.rs` | Geometry panel |
| `operations_panel.rs` | Operations panel |
| `profiles_panel.rs` | Profiles panel |
| `operation_popovers.rs` | tag overflow, colour and settings popovers of operations |
| `profile_popovers.rs` | colour and settings popovers of profiles |
| `ui_e2e.rs` | kittest harness driving the real panels (test-only) |
| `specs.rs` | Gherkin runner for `apps/stencilcraft/specs/features` |

`operations.rs` (preset catalogue) is not `operations_panel.rs`; `profile.rs` and
`profile_root.rs` (settings paths) are not `profiles_panel.rs` or `profile_popovers.rs`.

Moves of UI code are checked by comparing the sorted test list and the Gherkin summary with
a baseline saved before the move.

### Running the Gherkin specs

```sh
cargo test -p stencilcraft --bin stencilcraft specs -- --nocapture
```

By default it reports `gherkin: 53 passed, 0 failed, 0 gaps open, 2 skipped`. The two
skipped scenarios are the Inspector `@gap` cases listed in
[`apps/stencilcraft/specs/GAPS.md`](../apps/stencilcraft/specs/GAPS.md); setting
`SPEC_INCLUDE_GAPS=1` opens those two gaps, which is not the default baseline.

### Running the end-to-end gate (real window on Weston)

```sh
cargo xtask e2e
```

Needs `weston` and a software Vulkan driver (Arch: `pacman -S weston vulkan-swrast`; Debian/Ubuntu:
`apt install weston mesa-vulkan-drivers`). It builds the app, starts a headless Weston in a private
runtime directory, opens each scenario's document in the real window and drives it with pointer and key
events through `--control`. A failure saves `target/e2e-artifacts/<scenario>.png`. A machine without
Weston fails the gate. Which tests belong here and which stay on `egui_kittest`: [ADR 0004](adr/0004-weston-end-to-end-gate.md).

To drive the app by hand on the same setup: start `weston --backend=headless --renderer=pixman
--no-config --socket=wl-e2e` with `XDG_RUNTIME_DIR` set to a private directory, then run the app with
that `XDG_RUNTIME_DIR`, `WAYLAND_DISPLAY=wl-e2e`, `WGPU_BACKEND=vulkan`, `VK_ICD_FILENAMES` set to a
lavapipe ICD that exists on your machine (`/usr/share/vulkan/icd.d/lvp_icd.json`,
`/usr/share/vulkan/icd.d/lvp_icd.x86_64.json` or `/etc/vulkan/icd.d/lvp_icd.json`), `DISPLAY` unset,
`STENCILCRAFT_CONFIG_DIR` and `XDG_CONFIG_HOME`/`XDG_DATA_HOME`/`XDG_STATE_HOME`/`XDG_CACHE_HOME`
under that private directory (`STENCILCRAFT_CONFIG_DIR` wins over `XDG_CONFIG_HOME`, so both must
point there), and `--control PORT` with `STENCILCRAFT_CONTROL_TOKEN` set to 64 hex digits. Send first
`{"id":0,"method":"auth","params":{"token":"<token>"}}`, then `{"method":"ui.state"}`,
`{"method":"ui.input","params":{"events":[...]}}`, `{"method":"ui.find","params":{"name":"…"}}` and
`{"method":"app.screenshot","params":{"path":"/tmp/shot.png"}}` lines.
Do not `pkill -f` a pattern that appears in your own command line: it kills your shell; use `pkill -x`.

## Toolchain

Rust 1.95 or later (edition 2024), installed through rustup. On Ubuntu, the distro's
`rustc`/`cargo` packages can be older than this minimum; make sure `~/.cargo/bin` is
before `/usr/bin` in `PATH`, so `cargo` and `rustc` use rustup's selected toolchain.
For example, install and select the current stable toolchain with `rustup toolchain
install stable` and `rustup default stable`.

Linux desktop builds need the system compiler, `pkg-config`, and D-Bus development
headers. On Ubuntu, install them with:

```sh
sudo apt install build-essential pkg-config libdbus-1-dev
```

Then build from the repository root with `cargo build --release -p stencilcraft`.
For a user Flatpak build and install, use `packaging/linux/install-flatpak.sh`.
No `cargo install` step is used: `craft-ui` and the other craft-libs are fetched by
Cargo from the revisions pinned in `Cargo.toml` and `Cargo.lock`.

## Documents

`.stencilcraft` files are JSON with a `"stencilcraft": {"name": "stencilcraft", "version": 2}` header.
Version 2 is the only supported native version; older and newer versions are rejected.
The shared [format schema](https://github.com/storytold/craft-libs/tree/main/crates/stencilcraft-format)
and [document model](https://github.com/storytold/craft-libs/tree/main/crates/stencilcraft-document)
own serialization and validation. See [starter.stencilcraft](../examples/starter.stencilcraft)
for an example. Shapes are stored once, while layers and production operations reference
their IDs through `members`; operation kind and tool settings belong to the operation,
not the shape. Write files with
the desktop app's Save, `stencilcraft-cli`, or by hand — a hand-written file is a fine test
input. Malformed files must yield a calm error message ("line 7: unknown layer kind"),
never a crash; `crates/doc/tests/` feeds junk into the loader and checks it never panics.

A shape in v2 may carry an optional `text` object. Its `path` is the laid-out
outline; `text` holds what it was laid out from, so the text stays editable:

```json
"text": {
  "text": "Hello", "font": {"family": "Source Sans 3", "style": "Bold", "file": "/fonts/x.ttf"},
  "size": 72, "x": 10, "y": 20, "alignment": "centre",
  "letter_spacing": 0, "line_spacing": 100, "kerning": true,
  "vertical": false, "weld": false,
  "flow": {"kind": "curve", "diameter_mm": 80},
  "letters": [{"index": 1, "dx_mm": 0.5, "dy_mm": 0, "rotate_deg": 10}],
  "transform": [1, 0, 0, 1, 0, 0]
}
```

Only `text`, `font.family`, `size`, `x` and `y` are required; the rest default as shown
(`style` `Regular`, `flow` straight, `transform` identity) and are left out when default.
`transform` holds turns and scales made to the shape since its last layout (plain moves fold
into `x, y`). `flow` may also be `{"kind": "on-path", "path": <a path, as a shape's `path`>, "start",
"offset_mm", "flip", "shape"}`. Field meanings are in `docs/mcp.md` › Text.

## Exports

- **SVG**: one `<g>` per layer, `data-kind` records cut/engrave, viewBox in millimetres.
- **DXF**: ASCII R2000 subset, `LWPOLYLINE` entities in modelspace, `$INSUNITS` = mm.
- **G-code**: `G21`/`G90` modality, one subpath at a time (`G0` travel, `G1` cut with a
  configured feed rate and power). Machine profiles with the same output shape come later.

## Kerf width

`kerf` offsets every closed contour in a shape by half the kerf width (outward for the
outer contour, inward for counters). Open contours (score/engrave) are left alone — their
tool compensation is a machine-side setting. Minimum supported kerf is 0 (identity, still
recomputes and round-trips so a kerf build is always present in tests).

## Platforms

- **macOS/Windows**: plain `cargo`, no system dependencies. Default macOS desktop builds
  include Bluetooth LE through CoreBluetooth.
- **Linux**: default desktop builds include Bluetooth and need `pkg-config` and
  the D-Bus development headers (`libdbus-1-dev` on Debian/Ubuntu). To build the
  desktop without Bluetooth, use `cargo build -p stencilcraft --no-default-features
  --features usb`.
- **Browser preview** — Install the wasm32-unknown-unknown target and Trunk, then
  run `trunk serve --locked` in `apps/stencilcraft`. See the
  [hosting notes](../packaging/web/README.md) for packaging and browser requirements.
  Run the browser build separately from the native workspace checks.

## Fonts

No fonts are bundled here, ever. If a UI feature later needs custom text shaping, fonts
go into a separately maintained craft-fonts repository read through an optional
`CRAFT_FONTS_DIR` build input. Build, test and runtime must all work with that variable
unset. For now the UI renders no user text via shaped fonts beyond the toolkit's own
interface font.

### Flatpak USB access

Both Flatpak manifests and the fallback bundle builder grant `--device=usb` for
the desktop's raw USB cutter transport. This requires a Flatpak version supporting
that permission; older versions may ignore it. Host device permissions still apply.
Rebuild and reinstall the package, then restart the app to apply manifest changes
to an existing installation. This does not itself enable USB support in CLI builds.
See [Flatpak sandbox permissions](https://docs.flatpak.org/en/latest/sandbox-permissions.html).

For Linux host cutter permissions, see [Linux cutter permissions](machine.md#linux-cutter-permissions).

### Flatpak Bluetooth access

The Flatpak manifests grant Bluetooth sockets, the host network namespace and
access to `org.bluez` on the system bus for planned Linux Bluetooth connections.
This grants broader network access; it does not implement Bluetooth transport.
Rebuild and reinstall the Flatpak to apply these permissions. See [Flatpak sandbox
permissions](https://docs.flatpak.org/en/latest/sandbox-permissions.html).

### Windows startup diagnostics

A Windows desktop launch that cannot prepare its profile shows a recovery dialog. For unattended launches, set `STENCILCRAFT_NO_STARTUP_DIALOG=1` to keep errors on stderr and exit without a dialog. Help, version, and `--control` requests do not show it.

On Windows the window starts on DirectX 12 alone when a graphics card supports it, so no Vulkan driver is loaded. Without such a card it uses OpenGL, or Windows' software renderer on a machine that has only that (32-bit builds always use OpenGL). `WGPU_BACKEND` (for example `vulkan` or `gl`) overrides the choice. The choice comes from `craft-gpu` in craft-libs.
