<p align="center">
  <a href="https://getartcraft.com/">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/brand/artcraft-logo-white.svg">
      <img alt="ArtCraft" src="docs/brand/artcraft-logo.svg" width="200">
    </picture>
  </a>
</p>

<p align="center">
  <img src="assets/app-icon/hicolor/256x256/apps/ai.storyteller.stencilcraft.png" width="128" height="128" alt="StencilCraft icon: a paper stencil with a bridged ring cut-out and a craft knife">
</p>

<h1 align="center">StencilCraft</h1>

<p align="center">
  <b>Cut preparation; an open-source, modern stencil and cutting-prep application, built in pure Rust.</b>
</p>

<p align="center">
  A fast, open-source stencil workflow for laser, vinyl and blade cutters. It runs natively on
  macOS, Windows and Linux, and in the browser via WebAssembly (planned).<br>
  <i>By the ArtCraft team.</i>
</p>

<p align="center">
  <img alt="Status: in active development" src="https://img.shields.io/badge/status-in%20active%20development-e8573f?style=flat-square">
  <img alt="Written in pure Rust" src="https://img.shields.io/badge/pure-Rust-b83a24?style=flat-square&logo=rust&logoColor=white">
  <img alt="Runs on macOS, Windows and Linux" src="https://img.shields.io/badge/runs%20on-macOS%20%C2%B7%20Windows%20%C2%B7%20Linux-555555?style=flat-square">
  <img alt="MCP server for agents" src="https://img.shields.io/badge/agents-MCP%20server-555555?style=flat-square">
  <img alt="License: MIT OR Apache-2.0" src="https://img.shields.io/badge/license-MIT%20OR%20Apache--2.0-555555?style=flat-square">
  <br>
  <a href="https://github.com/storytold/stencilcraft/actions/workflows/ci.yml"><img alt="CI" src="https://img.shields.io/github/actions/workflow/status/storytold/stencilcraft/ci.yml?branch=main&style=flat-square&label=CI"></a>
  <a href="https://sonarcloud.io/project/overview?id=storytold_stencilcraft"><img alt="Scanned by SonarCloud" src="https://img.shields.io/badge/Scanned_by-SonarCloud-4b9fd5?style=flat-square&logo=sonarqubecloud&logoColor=white"></a>
  <a href="https://coderabbit.ai"><img alt="Reviewed by CodeRabbit" src="https://img.shields.io/coderabbit/prs/github/storytold/stencilcraft?style=flat-square&label=Reviewed%20by%20CodeRabbit&logo=coderabbit"></a>
</p>

<p align="center">
  <a href="https://discord.gg/artcraft"><img alt="Join the ArtCraft community on Discord" src="https://img.shields.io/badge/Join%20us%20on%20Discord-5865F2?style=for-the-badge&logo=discord&logoColor=white" height="40"></a>
</p>

<p align="center">
  <a href="#quick-start"><b>Try StencilCraft</b></a> ·
  <a href="https://getartcraft.com/">ArtCraft</a> ·
  <a href="https://getartcraft.com/apps">All Crafting Apps</a>
</p>

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/stencilcraft-botanical-stencil-dark.png">
    <img src="docs/images/stencilcraft-botanical-stencil-light.png" alt="StencilCraft showing three flowers and six diamonds in a single cut operation" width="100%">
  </picture>
  <br><sub>Botanical stencil · 33 closed paths in one cut operation. <a href="examples/botanical-stencil.stencilcraft">Open the project file</a></sub>
</p>

> [!NOTE]
> `stencilcraft-cli cut` without `--device` is a **dry run**: it prints the exact
> device command transcript and never touches hardware. A real send is a
> deliberate, explicit step — and every model, media preset and cutting mat is
> chosen in the Send panel the same way.

<p align="center">
  <a href="#made-in-stencilcraft">Made in StencilCraft</a> ·
  <a href="#why-stencilcraft">Why StencilCraft</a> ·
  <a href="#quick-start">Quick start</a> ·
  <a href="#status">Status</a> ·
  <a href="#downloads">Downloads</a> ·
  <a href="#license-and-credits">License</a>
</p>

## Made in StencilCraft

Explore two original designs created from blank documents using StencilCraft’s own editor tools. Both were saved and reopened as editable native projects.

<table>
<tr>
<td width="50%" valign="top">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/stencilcraft-editor-rosette-dark.png">
    <img src="docs/images/stencilcraft-editor-rosette-light.png" alt="StencilCraft displaying a layered Art Deco rosette in teal, jade, ivory and gold" width="100%">
  </picture>
  <p align="center"><b>Art Deco rosette</b><br><sub>A geometric medallion built from ellipses, stars and compound shapes.<br><a href="examples/editor-rosette.stencilcraft">Open the project file</a></sub></p>
</td>
<td width="50%" valign="top">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/images/stencilcraft-editor-herbs-label-dark.png">
    <img src="docs/images/stencilcraft-editor-herbs-label-light.png" alt="StencilCraft displaying an illustrated green and gold Fresh Herbs label" width="100%">
  </picture>
  <p align="center"><b>Fresh Herbs label</b><br><sub>A decorative label with editor-created lettering, leaf details and rounded borders.<br><a href="examples/editor-herbs-label.stencilcraft">Open the project file</a></sub></p>
</td>
</tr>
</table>

## Why StencilCraft

- **Familiar.** A native editor with familiar design workflows and consistent Craft-suite
  conventions. StencilCraft is an independent clean-room implementation; development
  follows public documentation and the contributor guidelines in [AGENTS.md](AGENTS.md).
- **Cut-ready geometry.** Kerf compensation with miter, round or bevel joins, sheet tiling
  with overlap and registration marks, replicate (side, array, fill, mirror, rotate copies),
  offsets, Pathfinder booleans, and path editing (break, join, close, merge, simplify,
  outline stroke, compound paths). Every edit is one undoable command.
- **Robust.** No panics in shipped code: an untrusted file can never lose unsaved work.
  Fallible operations return `Result`; errors become calm messages, never aborts. The
  document reader is corpus-tested against thousands of malformed inputs.
- **Documented format.** The native document is plain JSON with the extension
  `.stencilcraft`; the current shared document format is version 2. SVG, DXF R2000 and G-code export.
- **Agent-native.** The CLI doubles as a JSON-lines control channel and MCP server, so
  agents can load, edit, kerf-apply, tile, export and *dry-run cut* files the way a person
  does — or drive the window that is already open.
- **Modular Rust workspace.** The reusable domain crates separate geometry, color,
  documents, kerf, tiling, exports and machine communication; nothing below `ui-egui`
  knows about egui (enforced by `cargo xtask layers`).

## Quick start

StencilCraft is currently available to build from source. There are no public installers yet.
Install [Git](https://git-scm.com/) and [Rust 1.95 or newer](https://rustup.rs/).
Linux requires system build dependencies; see the [platform-specific build guide](docs/development.md).

```sh
git clone https://github.com/storytold/stencilcraft.git
cd stencilcraft
cargo run --release --locked -p stencilcraft
```

The first build downloads and compiles dependencies. Open a new document or try a bundled
[example](examples/): `starter.stencilcraft`, `stencil-frame.stencilcraft` or `poster.stencilcraft`.

For headless operation, file exports and editor automation, see the
[CLI and MCP documentation](docs/mcp.md). The [development guide](docs/development.md)
covers build dependencies, tests and other developer commands.

### Copy artwork between Craft apps

On desktop, copy paths, a group or a placed image and use **Edit → Paste** in a
Craft app that supports Craft Objects. In StencilCraft, **Paste in Place** keeps
the source coordinates. Ordinary Paste shifts the artwork 80 screen pixels down
and right. One Undo removes the entire paste, including embedded images.

StencilCraft exchanges physical dimensions, path geometry and basic colours.
Text copied out of StencilCraft travels as outlines. For text, tables and clipped
groups copied in, StencilCraft uses the sender’s vector or image fallback when
available. Image clips become transparency. Linked files are never fetched.
Check the status message and preview the cut paths before sending a job.

## Status

StencilCraft is under active development. [**ROADMAP.md**](ROADMAP.md) has the stage,
the numbers by dimension and what's next; [`docs/gaps.md`](docs/gaps.md) the ranked
list of what's missing.

**Where we are: scaffold+.** The document model and `.stencilcraft` round trip, kerf
compensation (miter, round and bevel joins), sheet tiling with registration marks, and
SVG/DXF/G-code exports work and are tested. The engine has replicate (side, array, fill,
mirror, rotate copies), offsets, Pathfinder, alignment, path editing (break, join, close,
average, merge and delete nodes, node and segment types, simplify, outline stroke),
compound paths, locked and hidden shapes, and selection queries, all reachable from MCP and
`run --command`. The desktop shell has a native menu bar, shape tools,
click/box/lasso selection, an inspector, kerf preview, saves and opens files, and shows the
**Design → Make** split with a live machine dry-run. The CLI supports documented device command streams (the protocol is in place; real-hardware transport is the next step).

**What's missing:**
- SVG features beyond common paths/shapes/groups/transforms/styles (advanced CSS,
  external `<use>`, text conversion, clipping/masks/filters);
- interactive node editing on the canvas (the path commands exist; the pen and direct
  selection gestures are next) and selection refinements;
- bridge generation so counters stay attached, plus overlap merge of tiled sheets;
  print-and-cut has printable marks but no automatic sensor alignment;
- machine transports beyond the documented dry-run and opt-in serial (USB bulk, Bluetooth).

**Where we're going:** next is broader SVG import (CSS, `<use>`, text conversion,
clipping/masks/filters), then the kerf offset hardening pass, then bridges and
machine transports. The ranked list is in [`docs/gaps.md`](docs/gaps.md).

**Workspace:** `crates/{geom, color, doc, kerf, tiling, svg, dxf, gcode, engine, machine, mcp, ui-egui, testkit}`
and `apps/{stencilcraft, stencilcraft-cli}`. The egui frontend is its own crate, so the
UI can be swapped without touching the engine.

Agent and contributor rules (clean-room, the asset policy, no panics in shipped code,
quality gates) are in [`AGENTS.md`](AGENTS.md).
Every bundled asset is listed with its author, source and licence in [`ASSETS.md`](ASSETS.md).

## Downloads

There are no published releases yet. Until then, [build from source](#quick-start).

The release pipeline is in place: a push to the `release` branch builds signed installers
for Windows (x64, arm64, x86 `.msi` and portable `.zip`), macOS (Apple silicon and Intel `.dmg` builds, signed
and notarized), Linux (AppImage, Flatpak, `.deb`, `.rpm`, Arch package and tarball for
x86_64, aarch64 and riscv64) and FreeBSD 15.1 or newer, and drafts the GitHub Release. Once one is
published, the [GitHub Releases page](https://github.com/storytold/stencilcraft/releases)
will list every file with a `SHA256SUMS.txt`. The web build follows (M5).

## Star history

[![Star History Chart](https://api.star-history.com/svg?repos=storytold/stencilcraft&type=Date&legend=top-left)](https://www.star-history.com/?repos=storytold%2Fstencilcraft&type=date&legend=top-left)

## The Crafting Apps

Explore the other public apps from the ArtCraft team. For downloads and release status, see each project’s page.

| | App | What it's for | Code | Learn more |
|:-:|---|---|---|---|
| <img src="https://raw.githubusercontent.com/storytold/anicraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.anicraft.png" alt="" width="32" height="32"> | **AniCraft** | 2D vector animation | [GitHub: AniCraft](https://github.com/storytold/anicraft) | [Website](https://getartcraft.com/apps/anicraft) |
|  | **ArtCraft** | AI-assisted image and video creation | [GitHub: ArtCraft](https://github.com/storytold/artcraft) | [Website](https://getartcraft.com/) |
| <img src="https://raw.githubusercontent.com/storytold/craft-launcher/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.artcraft-launcher.png" alt="" width="32" height="32"> | **ArtCraft Launcher** | Discover and install Craft apps | [GitHub: ArtCraft Launcher](https://github.com/storytold/craft-launcher) | [Releases](https://github.com/storytold/craft-launcher/releases) |
| <img src="https://raw.githubusercontent.com/storytold/cadcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.cadcraft.png" alt="" width="32" height="32"> | **CADCraft** | Computer-aided design and drafting | [GitHub: CADCraft](https://github.com/storytold/cadcraft) | [Website](https://getartcraft.com/apps/cadcraft) |
| <img src="https://raw.githubusercontent.com/storytold/craft-anything/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.craft-anything.png" alt="" width="32" height="32"> | **Craft Anything** | Inspect and build software | [GitHub: Craft Anything](https://github.com/storytold/craft-anything) | [Website](https://getartcraft.com/apps/craft-anything) |
| <img src="https://raw.githubusercontent.com/storytold/deckcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.deckcraft.png" alt="" width="32" height="32"> | **DeckCraft** | Presentations and slide decks | [GitHub: DeckCraft](https://github.com/storytold/deckcraft) | [Website](https://getartcraft.com/apps/deckcraft) |
| <img src="https://raw.githubusercontent.com/storytold/designcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.designcraft.png" alt="" width="32" height="32"> | **DesignCraft** | Page layout and publishing | [GitHub: DesignCraft](https://github.com/storytold/designcraft) | [Website](https://getartcraft.com/apps/designcraft) |
| <img src="https://raw.githubusercontent.com/storytold/effectcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.effectcraft.png" alt="" width="32" height="32"> | **EffectCraft** | Motion graphics and compositing | [GitHub: EffectCraft](https://github.com/storytold/effectcraft) | [Website](https://getartcraft.com/apps/effectcraft) |
| <img src="https://raw.githubusercontent.com/storytold/figcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.figcraft.png" alt="" width="32" height="32"> | **FigCraft** | Interface design and prototyping | [GitHub: FigCraft](https://github.com/storytold/figcraft) | [Website](https://getartcraft.com/apps/figcraft) |
| <img src="https://raw.githubusercontent.com/storytold/filmcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.filmcraft.png" alt="" width="32" height="32"> | **FilmCraft** | Video editing, color and sound | [GitHub: FilmCraft](https://github.com/storytold/filmcraft) | [Website](https://getartcraft.com/apps/filmcraft) |
| <img src="https://raw.githubusercontent.com/storytold/fontcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.fontcraft.png" alt="" width="32" height="32"> | **FontCraft** | Browse, compare and manage fonts | [GitHub: FontCraft](https://github.com/storytold/fontcraft) |  |
| <img src="https://raw.githubusercontent.com/storytold/gridcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.gridcraft.png" alt="" width="32" height="32"> | **GridCraft** | Spreadsheets and data | [GitHub: GridCraft](https://github.com/storytold/gridcraft) | [Website](https://getartcraft.com/apps/gridcraft) |
| <img src="https://raw.githubusercontent.com/storytold/lightcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.lightcraft.png" alt="" width="32" height="32"> | **LightCraft** | Photo organization and RAW development | [GitHub: LightCraft](https://github.com/storytold/lightcraft) | [Website](https://getartcraft.com/apps/lightcraft) |
| <img src="https://raw.githubusercontent.com/storytold/loopcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.loopcraft.png" alt="" width="32" height="32"> | **LoopCraft** | Beats, patterns and songs | [GitHub: LoopCraft](https://github.com/storytold/loopcraft) |  |
| <img src="https://raw.githubusercontent.com/storytold/materialcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.materialcraft.png" alt="" width="32" height="32"> | **MaterialCraft** | Procedural materials | [GitHub: MaterialCraft](https://github.com/storytold/materialcraft) | [Website](https://getartcraft.com/apps/materialcraft) |
| <img src="https://raw.githubusercontent.com/storytold/pdfcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.pdfcraft.png" alt="" width="32" height="32"> | **PdfCraft** | Read and edit PDFs | [GitHub: PdfCraft](https://github.com/storytold/pdfcraft) | [Website](https://getartcraft.com/apps/pdfcraft) |
| <img src="https://raw.githubusercontent.com/storytold/photocraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.photocraft.png" alt="" width="32" height="32"> | **PhotoCraft** | Image editing | [GitHub: PhotoCraft](https://github.com/storytold/photocraft) | [Website](https://getartcraft.com/apps/photocraft) |
| <img src="https://raw.githubusercontent.com/storytold/soundcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.soundcraft.png" alt="" width="32" height="32"> | **SoundCraft** | Audio recording and editing | [GitHub: SoundCraft](https://github.com/storytold/soundcraft) | [Website](https://getartcraft.com/apps/soundcraft) |
| <img src="https://raw.githubusercontent.com/storytold/texturecraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.texturecraft.png" alt="" width="32" height="32"> | **TextureCraft** | 3D texture painting | [GitHub: TextureCraft](https://github.com/storytold/texturecraft) | [Website](https://getartcraft.com/apps/texturecraft) |
| <img src="https://raw.githubusercontent.com/storytold/vectorcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.vectorcraft.png" alt="" width="32" height="32"> | **VectorCraft** | Vector illustration | [GitHub: VectorCraft](https://github.com/storytold/vectorcraft) | [Website](https://getartcraft.com/apps/vectorcraft) |
| <img src="https://raw.githubusercontent.com/storytold/wordcraft/main/assets/app-icon/hicolor/64x64/apps/ai.storyteller.wordcraft.png" alt="" width="32" height="32"> | **WordCraft** | Word processing and documents | [GitHub: WordCraft](https://github.com/storytold/wordcraft) | [Website](https://getartcraft.com/apps/wordcraft) |

## License and credits

StencilCraft is dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), at your option.
Copyright (c) 2026 StencilCraft contributors. Required notices are in [NOTICE](NOTICE).

Bundled icons, images and other assets keep their own open licenses; each one is listed
with its author, source and license in [ASSETS.md](ASSETS.md). The app icon (a paper
stencil with a bridged ring cut-out and a craft knife) is the project owner's original
artwork; its files are in [`assets/app-icon/`](assets/app-icon/README.md).
