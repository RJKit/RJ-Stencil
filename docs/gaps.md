# gaps

Every known shortfall, ranked; the standing work list. Pick the first item you can finish.

Items 16 onward come from the reference-app inventory in
[`reference-apps.md`](reference-apps.md). It holds the feature-by-feature detail and the
clean-room posture for studying Silhouette Studio and Cricut Design Space.

1. **SVG import**: common shapes (`path`, basic shapes), groups, standard affine
   transforms, inherited presentation/inline display and production styles, physical
   units/viewBox/`preserveAspectRatio`, local `<use>` of supported shapes/groups, and
   `<symbol>` templates with viewBox sizing are supported. Embedded CSS covers type,
   class, ID and attribute selectors (all six operators), descendant/child/`+`/`~`
   combinators, `:not()` (one level), `:first-child`, `:last-child` and `:root`, with
   specificity cascade. Stroke colours (all CSS Color 4 hex/`rgb()`/`hsl()`/named forms,
   alpha dropped, `currentColor`, paint fallbacks) put shapes on one `Line #rrggbb`
   layer per colour, as the Silhouette importer does. `clip-path: url(#id)` clips
   geometry through the VectorCraft boolean engine (open paths are flattened and clipped
   as polylines). `import_with_warnings` names what it skips — `<text>`, masks, filters,
   `@media`/`@import`/`@supports` blocks, selectors outside the subset, clips it cannot
   apply — and the strict `import` (import crate, MCP `import_file`) refuses such files.
   `<image>`, `<foreignObject>` and unknown drawables still fail. Remaining: text to
   outlines (the SVG crate cannot reach the engine's font layout; needs a font seam
   below the engine), masks and filters (warned, never applied), `objectBoundingBox`
   clip units, `clip-path` on a `<clipPath>`, `<use>`/text inside a clip path, CSS
   basic-shape clips (`inset()`, `circle()`), external `<use>` and stylesheets,
   `@media` evaluation, backtracking for long descendant/sibling selector chains, and
   fill-only shapes are not coloured by fill. The desktop and MCP import paths flatten
   layers, so per-colour layers survive only the CLI `import-svg` document. The parser
   bounds XML/CSS bytes, nodes/depth/coordinates, warnings (64), clip nesting (16),
   rejects duplicate IDs/reference cycles, and caps `<use>` instancing at 10,000; a
   deterministic mutation corpus covers the colour/CSS/clip/text paths.
   Coverage-guided fuzzing remains to be done.
2. **Kerf robustness**: every contour, growing or shrinking, goes through VectorCraft's path
   offsetter (to its 1 µm stroking tolerance): a feature thinner than twice the distance closes
   up, a pinched neck splits the contour and a slot narrower than twice the distance closes,
   instead of inverting or crossing itself; kerf compensation keeps a hole narrower than the
   kerf on its drawn line so it is still cut. Counter detection counts nesting depth (outline,
   hole, island, …), but containment is tested vertex-by-vertex against flattened contours, so
   a deeply nested or nearly touching pair can still be misjudged. Round and bevel joins and a
   corner (miter) limit are selectable (`--kerf-join`, `--kerf-limit`, `shapes.offset`); tests
   cover area growing with distance, bevel ≤ round ≤ miter area on convex shapes, and the
   corner limit bevelling a 90° corner.
3. **Tiling**: geometry is clipped to each sheet (closed contours that cross the edge come
   back as open runs, so no cut is added along the material edge) and sheets with nothing
   on them are not exported. Sheets can be stamped with corner registration brackets and
   edge overlap guides (`--tile-marks`, `tile.run {marks}`), and `tile-preview`
   (`tile.preview`) renders the whole tiling on one labelled page with cut lines in red and
   engraving in blue. Still missing: overlap merge of the clipped halves into one
   registered sheet — the marks make it possible to align two sheets by hand, but the
   artwork is not re-joined for the machine. A separate `print-cut` command outputs
   artwork with three printable registration/alignment marks, but it does not send sensor
   commands or calibrate a cutter. Tilings are capped at 4096 sheets. Tiling defaults to
   the page (the desktop status line, the CLI and `tile.run`/`tile.preview` warn with the
   number of affected shapes when geometry extends past the page edge), and all three also
   support tiling the visible artwork's bounds instead (`--tile-bounds artwork` /
   `bounds: "artwork"` / Tile Area › Artwork), with configurable sheet size, overlap and
   marks in the desktop export dialog.
4. **G-code**: feed, cut and engrave power, repeated passes with an optional power
   ramp, and the `M4`/`M3` laser-mode switch are settable (`--feed`, `--power`,
   `--engrave-power`, `--passes`, `--ramp`, `--laser-mode`, and the same knobs on
   `export.gcode`); rapids are always emitted with the beam off, and closed contours
   return to their start point. Per-operation power, speed and passes override those
   export defaults when set (zero power or speed, and passes equal to 1, mean not set;
   an operation set to passes 1 cannot override an explicit passes of 3). Under ADR 0003
   policy 2A, operations whose tool has no G-code driver (Score on a creaser, Draw on a
   pen, Punch, PrintThenCut) are skipped with one warning each and never burned as laser
   passes. Perforate is skipped with a warning rather than cutting a continuous outline.
   Engrave runs the Fill strategy by default (sweep scan lines at the operation's
   angle and line interval) and can switch to Raster per operation (image luminance
   sampled at the raster line interval, with grayscale/threshold/dither modes); Raster
   operations hold image members and refuse shapes, and removing an image drops it from
   its operations in the same undo step. A strategy switch keeps the inactive block, so
   switching back restores its parameters. Fill accepts line interval 0.01–10 mm, angle
   −360–360°, overscan 0–50 mm, flatten tolerance 0.001–1 mm, serpentine and cross hatch;
   Raster accepts line interval 0.02–5 mm, threshold 0–255, 0–100 % power bounds, 0° or
   90° scan angle and Bayer or error-diffusion dithering. Both refuse non-finite input and
   cap work before allocating (flattening edges, source pixels, and 200,000 scan lines per
   operation), reporting the operation name in the error. An open path or a fill that
   sweeps no line falls back to tracing the contour rather than emitting nothing. In the
   G-code preview a feed move with `S0` is an overscan run, not a cut path, so preview
   path counts match the burning scan lines. KissCut and DieCut still emit
   today's contour until their strategies exist; passes above 10 are clamped with a
   warning. Profiles are GUI-only (no
   control-channel or MCP method), a gap against AGENTS rule 14. Missing: a material/machine preset table (the right
   numbers for a diode on 3 mm ply are the operator's, not a guess), separate
   first/last-pass settings, Z-based knife/plotter mode with per-pass depth, lead-in
   and lead-out, and corner power compensation on acceleration-limited machines.
   **Ownership:** the GRBL writer and reply parser live in shared `craft-gcode`.
   StencilCraft keeps operation dispatch, settings policy, and the export preview locally.
5. **DXF**: layers carry operation colours (red cut, blue engrave; hidden layers are
   written with a negative index, the DXF "layer off" convention) so CAM tools that
   sort by colour do the right thing. Import reads LINE, LWPOLYLINE (bulges), POLYLINE,
   CIRCLE, ARC, ELLIPSE, SPLINE and more through VectorCraft's DXF reader, with "fit to
   page" / as-is and endpoint joining, and a mutation corpus. Missing: arc entities
   (export flattens curves into line segments) and block/INSERT reuse on export. DXF
   export preserves canvas orientation using a board-height Y reflection. The DXF
   importer normalizes the artwork to its extents, so absolute page offsets and blank
   margins do not round-trip. Axis conventions elsewhere, including tile previews, still
   need a separate audit.
6. **Engine**: VectorCraft backs StencilCraft shape creation, transforms, Pathfinder,
   alignment/distribution and edit-journal undo/redo; StencilCraft retains its millimetre
   document and metadata snapshots. Node-level path commands (break, join, close,
   average/merge, delete, corner/smooth, line/curve segment), simplify, outline stroke,
   compound make/release, Subtract All, lock/hide flags and selection/node-count queries
   exist as engine commands and MCP tools (`docs/mcp.md`); desktop menus and panels
   expose a subset, while complete node-editing workflows remain unfinished. Shapes carry one operation colour, so "same fill" and "same stroke" differ
   only by open vs closed paths. The model still has no explicit persistent selection,
   and undo snapshots clone whole documents rather than sharing structure.
7. **UI**: craft-suite integration complete with CSD `TitleBar` (window frame and embedded icon), `MenuBar` (File, Edit, Object, View, Window, Help), contextual `OptionsBar`, and vertical `ToolRail` with flyouts. Node editing (move points, convert smooth/corner) via `BezierOverlay`, interactive path drawing via `PenDraft`, live drag-to-create shape primitives, millimetre `Rulers` with draggable zero-origin reset, and dockable `Layers & Objects` and inspector panels using `craft-ui` components.
8. **Agent surface**: the CLI offers MCP stdio tools and legacy JSON-lines control, including
   serde-tagged engine commands; the CLI session stays headless. The desktop `--control`
   socket queues each request onto the UI thread and runs it against the engine behind the
   visible canvas, so agents edit the open document (undoable, with the window
   repainting). Requests are handled between frames, one at a time. `stencilcraft-cli mcp
   --control PORT` bridges an MCP client to that socket, so the same tool names drive the
   open window. Both paths use shared bounded JSON-RPC validation, line reads and MCP session envelopes. The wider
   command set is not wrapped in dedicated tools, the JSON channel
   has no fuzz corpus, and a request can only be answered while the window is alive. (The
   document reader does have a malformed-input no-panic corpus now.)
9. **wasm**: the editor preview supports local files and downloads. Full export parity and machine jobs remain open.
10. **ci**: `xtask layers` checks dependencies by reading manifests (cheap and honest),
   but there is no `cleanroom`/`assets` check yet; `ASSETS.md` is enforced by review only.
11. **Raster trace**: PNG, JPEG, BMP, GIF, TIFF and WebP import as placed image objects
   (bounded decoding) and `image.trace` traces them with threshold, despeckle, low/high-pass
   filters, colour-range mode, smoothing and corner threshold, in all-edges, outer-edge or
   detach mode, plus background removal (`stencilcraft-raster`). Missing: HEIC/HEIF (the optional shared decoder is not enabled), centreline tracing and curve fitting beyond
   midpoint quadratics; `image.trace-colours` traces by colour into layers. The desktop places PNG, JPEG, JPEG-LS, BMP, GIF, TIFF and WebP as
   image objects at 300 dpi, draws them under the cut lines, and lets you pick, drag,
   undo and delete them, and traces them from the Trace panel (see item 24).
12. **PDF/EPS/AI import and PDF/PNG/JPEG export**: vector paths from PDF, EPS/PS and
   `.ai` come in through VectorCraft's readers; fills, text, images and symbol instances
   are dropped and every path becomes a cut shape. PDF export writes cut/engrave paths and
   embeds placed raster images; PNG/JPEG export renders at a chosen dpi and preserves DPI
   metadata on export and reimport.
13. **Packaging**: window icon wired from embedded PNG asset (`APP_ICON_PNG`); Linux packaging tarball and Flatpak scripts (`packaging/linux/package.sh`, `flatpak-bundle.sh`) with `.desktop` and metainfo established.
14. **Craft-libs and desktop UI**: `craft-ui`, `craft-theme`, `craft-window`, `craft-settings`, and `craft-atomic` are wired across the desktop application at the `storytold/craft-libs` revision `875531c2`, with `craft-draw` supplying the Bezier/pen path editing. The app uses shared chrome (`TitleBar`, `MenuBar`, `OptionsBar`, `ToolRail`, `StatusBar`, `DockArea`) and installs the suite default theme, the same base VectorCraft relies on. Layout and visual parity with VectorCraft remain incomplete.
15. **Typing and dialog behaviour on the new head**: `TextField` buffers typing until Enter, focus loss or commit, and a plain field passes Escape through instead of clearing. The text-dialog test encodes this; any UI that assumed per-keystroke updates should commit explicitly.
16. **Visual parity with VectorCraft**: both apps share the craft-libs `suite_default` theme and chrome.
    - Top bar: StencilCraft has a Home button; the workspace switcher was removed (one layout only; Window › Reset Panels to Default restores it).
    - Right dock: `Properties` and `Layers` tabs share a dock group; VectorCraft also has an icon strip and Libraries tab.
    - Canvas navigation uses the shared bottom status bar; VectorCraft also shows render and fps stats.
    - Remaining differences include tool rail grouping and flyout markers, and the production controls in StencilCraft's top toolbar.
16a. **User offset**: `shapes.offset` creates outward or inward outlines with miter,
    round or bevel joins; the desktop Offset panel provides a preview and Apply. Welding
    multiple offset results into one remains missing.
17. **Groups, stacking and layer control**: the desktop groups and ungroups (groups select
    and move as one), arranges (Bring to Front/Forward, Send Backward/to Back) and has
    object and layer locks. The Layers panel shows, locks, renames, reorders and
    deletes layers and makes guide layers (shown, never cut); Object › Arrange › Send to
    Layer moves objects between layers, and Attach/Detach and Contour have desktop
    controls; the Inspector renames a selected group.
18. **Snapping and guides**: guides, grid and snap settings, snapping and measuring are
    engine commands, and the desktop wires them: guides drag out of the rulers, move and
    drop off to remove; moving a selection snaps (grid, guides, objects, spacing, points)
    and draws smart guides. Drawing shapes, lines, arcs and knife cuts snaps too.
    Resizing the selection box and dragging nodes snap, and holding Ctrl (Cmd) suspends
    snapping; drawing shows a live W/H (or length and angle) callout, and a move drag is one
    undo step. Missing: snapping for the pen (craft-draw's PenDraft has no snap hook); isometric grid (Smart Snap only within media is in Page Setup) (spacing, divisions, tolerance and the toggles are in Page Setup).
    Preferences › Units shows and takes lengths in mm, cm or inches.
19. **Text**: as in SS 5.0.556, the Text tool types on the canvas: click the page (the
    first baseline starts there) and type; letters appear as you type, one undo step per
    key; arrows, Home/End, Backspace/Delete, Enter and paste edit; a click inside moves
    the caret; Esc or a click elsewhere ends it; double-click text to edit it again. New
    text is 72 pt in Arial (or another installed outline font). The Text Style panel sets
    font (with search), size, justification, line spacing, character spacing (SS's %
    scale, measured: each 100 % adds 0.366 em) and kerning for the text being typed or
    selected, with a Style choice (Bold, Italic… as the font has them) and recently used
    fonts, Horizontal or Vertical direction (upright letters), Type on a Path, curved text and a
    Glyphs panel. Missing: selecting a range of letters and styling it, underline and the
    wrap bar (the craft-libs `TextSpec` has no runs or wrap width).
20. **Replicate and nesting**: engine commands and desktop panels cover directional,
    mirrored, array, radial and fill-page copies. Production mat planning has nesting, by
    bounding boxes or by outline (voxel) with a reported bounding-box fallback;
    an integrated desktop mat preview and hardware validation remain open.
21. **Cut job settings**: Make offers job-wide cut/draw, tool, holder, passes, mirror, pressure, speed and AutoBlade depth; per-layer controls remain missing. cut order (none/speed/roller), interior contours first,
    closed-contour overcut and line-segment overcut exist as job settings (CLI `cut`, MCP
    `machine.dry_run`); the desktop Send panel doesn't expose them yet, and the speed order
    doesn't choose contour start points. Send › Advanced exposes cut order, inner contours first, overcut, weld on cut and track enhancing; Send › My materials saves and reuses pressure, speed, passes and blade depth by name; Machine › Test Cut and per-colour/layer rows exist (untested on hardware).
    Also missing: weed lines and borders, and more operation types (pen, score,
    perforate). Also missing: Send modes that set one row of settings per line or fill
    colour, assigning lines to tool holder 1 or 2 (or skipping them) on the cut preview,
    and advanced material settings (acceleration, track enhancing, kraft-blade loop
    corners).
22. **Machine connection**: Linux BLE finds paired cutters and has verified Cameo 4 firmware/status queries and blade-up movement; Linux Classic lists paired serial cutters and a Cameo 4 answered firmware and status queries. Reconnection is intermittent. Channel detection and cutting verification remain open. macOS finds advertising BLE cutters and has verified Cameo 5 firmware, status and tool queries and a Test Cut that ran to completion, at the wrong scale and origin (#211); it has no Classic transport; Windows has no Bluetooth transport. CLI supports serial/CDC and feature-gated USB bulk, device
    discovery and status queries; USB and registration-mark sessions need real hardware
    validation. Desktop USB and BLE discovery and submission are available (paired cutters on Linux, a scan for advertising cutters on macOS); live status, active Bluetooth scanning on Linux, interactive mat preview,
    multi-cutter output and batch jobs remain open. Cricut hardware control is out of
    scope without a public protocol. A GP-GL, HP-GL or DMPL plotter can be reached at a
    typed `tcp://HOST:PORT`; missing: a desktop entry for Grbl and Silhouette models, send
    modes, the job queue, Test Cut and status over the network, discovery, and any try on a
    real plotter.
23. **Path editing tools**: the desktop now has Silhouette's drawing set — Line, Polyline,
    Curve, Arc, Freehand, Smooth Freehand, Knife and Eraser — with Shift/Alt modifiers,
    polygon/star/corner options, and point editing with click-to-add, a right-click point
    menu, drag-an-end-to-join, break/join/close, corner/smooth, flat/curve, simplify and a
    node count (Points panel). Desktop Copy, Cut and Paste use Craft Objects. Paste in
    Front keeps the original position. Cross-app text, tables and clipped groups need a
    sender-provided fallback. Images in groups paste independently. Rich text editing,
    multiple paints and blend modes do not transfer. Still to check or build against
    Silhouette: on-canvas rounded-corner handles (needs parametric rounded rectangles),
    Select by Color, Detach Lines, Silhouette's separate rotation knob above the
    selection (the desktop rotates from the band outside a corner), a preference
    for what a tool does after use, and warp.
24. **Trace**: the desktop Trace panel follows SS 5.0.556 (2026-11-23,
    [observations](observations/silhouette-studio.md)): Select Trace Area and drag a box;
    a live solid-yellow or outline preview follows Threshold (default 45 %), Despeckle and
    the High/Low Pass filters; Trace, Trace Outer Edge and Trace and Detach each make one
    compound path (`image.trace` with `area` and `compound`), keep the image and clear the
    area. The trace box resizes from eight handles and moves when dragged inside;
    Trace Quality (Low…Max) sets how closely outlines follow the pixels; Effect › Remove
    Background clears an image's background; the box's × button clears the area. Still
    missing: SS's Scale setting. Trace by Colour traces each of the image's main colours
    into its own filled layer. Despeckle is in pixels, where SS shows a percentage. The desktop places images
    at SS's 300 dpi, while `ImportOptions` (`crates/import`, CLI/MCP) still defaults to
    96 dpi.
25. **Print & Cut, beyond item 3**: File › Print opens the Print & Cut sheet (marks,
    fills, line colours and placed raster images, at 100 %) or a PDF of the page in the
    system viewer, and View › Show Print Border draws a quarter-inch printable area.
    Panels › Print & Cut sets the marks' length, thickness and inset, bleed, and warns
    about shapes over the marks. Missing: other mark styles, gradients, reading the marks
    with the cutter's sensor, and calibration. Scan-to-cut (PixScan) is low priority.
26. **Formats**: DXF, CDR/CMX, HP-GL (`.plt`), PDF and EPS/AI vector import (File › Import; HP-GL
    labels, symbols, tick marks and raster data are left out and reported), PDF/PNG/JPEG export
    (File › Export) and placed raster images are available with the fidelity limits in
    items 5, 11 and 12. The `.studio`/`.studio3` reader imports a limited, lossy subset;
    writing and GSD remain unsupported. CDR/CMX import leaves out text, bitmaps, blend,
    contour and brush groups and outline widths, and does not apply clipping; there is no
    CDR export. The desktop snapshots unsaved work every
    30 s and offers earlier sessions' snapshots (File › Open Recovered…).
27. **Documents and preferences**: one board per document and one document per window,
    with no tabs (Close Tab starts a new document). File › New opens a New Document dialog
    with size/mat/laser presets, recent sizes and saved presets (Save as Preset); a preset
    can start with a card fold score, a tag hole or Print & Cut marks.
    A local Library panel, Starter Mode (a short panel set) and a Preferences panel exist.
    The cutter model, mat and material are remembered between sessions. A Home screen (New, Open, recent files) is on the title bar's Home button. No UI language choice.
    The browser/mobile client is item 9.
28. **Line and fill styles for pens and specialty tools**: shapes are cut or engrave,
    with a line colour and a solid fill colour (Line Style and Fill Color panels, drawn on
    the canvas and on the Print & Cut sheet). Sketch, stipple, emboss/deboss patterns,
    pop-up cards and image effects are in the Effects panel. Panels › Stroke edits visual
    width, which File › Export Artwork SVG preserves. Missing: dashed lines with
    joins and caps, gradient/pattern fills, and a spelling check for text.
29. **Outline Stroke and Expand**: Object › Path › Outline Stroke (`path.outline-stroke`)
    turns a stroked or open path into a closed cuttable outline, and Object › Expand
    converts live shapes and text to plain paths. Outline Stroke still uses the Modify panel width.
30. **Mirror on mat and load type**: Machine › Mirror on Mat, Load Type (on a mat or
    without one / roll) and Mat Preview exist, and Make validates matless sheet sizes with
    optional AutoBlade depth. Roller margins, Pop-out cutting ([research and protocol
    gaps](pop-out-cut.md)), project copies and arranging pieces on a mat preview remain
    missing.
31. **Weld on cut and cut by layer**: the job layer has weld on cut (`cut --weld`, MCP
    `weld`), and the desktop Send tab has Silhouette's send modes: Standard, or a row per
    line colour, fill colour or layer, each with on/off, cut/draw, pressure, speed and
    passes, cut one after another; Send › Advanced has weld on cut. Missing: per-row tool
    holder and material, a chosen row order, and weld treats a shape lying wholly inside
    another as a hole. Per-row cutting is untested on hardware.
32. **Path construction**: Join, Average, Break, Close, Merge/Delete Points, compound
    paths and Clipping Mask › Make/Release (a non-destructive intersect of two shapes) are
    in the Object menu; one mask clips several shapes.
33. **Transform power tools**: Transform Again, Transform Each, shear, flip, align to a
    key object and distribute spacing by value now run from the menus and the Transform
    panel, which also has Silhouette's 33/50/100/200/300 % Scale presets. Missing: a
    key-object picker (the key is the last shape selected), Rotate To (an absolute angle
    needs a stored per-shape rotation), and the Ctrl+Alt+Shift+D shortcut. Move To with a
    reference point is the options bar's X/Y fields and pivot.
34. **More cutters and formats** (see the Cutters and File formats tables in
    [`reference-apps.md`](reference-apps.md)): the model catalog and USB transport have
    expanded but need hardware validation, and not every model is supported. The readers
    and exporters in items 5, 11, 12 and 26 cover subsets; HEIC and GSD remain
    unsupported. Cricut hardware control lacks a public protocol.
35. **Multiple boards**: the document model supports extra pages and the command
    layer can create a document from templates. Desktop multi-page editing and a fully
    integrated template wizard remain incomplete (Save Selection As exists).
36. **View aids**: Zoom to Selection, zoom presets, Rotate Page (0/90/180/270, view
    only), Smart Guides, Snap to Point and Guides (show, lock, make, release, clear) exist.
    Outline View, Show Print/Cut Border and Show Dimensions exist too, and the Page Setup
    panel sets the page, mat, orientation and grid. Make Guides turns a
    shape into its bounds' edge lines, not a guide of its own outline (guides are
    straight lines only).
37. **Select menu**: Select Inverse, Select Same (fill, stroke, fill & stroke, stroke
    weight, layer, operation, text attributes), Select Object (same layers, stray points,
    open paths, text objects), Next Object Above/Below, Select by Color and saved
    selections (Save/Edit Selection) exist.
38. **Rhinestone, lattice and other generators**: the Effects panel runs rhinestone,
    sketch, stipple, emboss patterns, warp, puzzle, pop-up card, weed lines, lattice and
    stencil bridges, with a live preview; Free Distort and Lattice Distort bend shapes by
    a grid of handles. Flexishapes, cross-stitch and a font creator remain open.
39. **Colour tools**: swatches (Fill Color, Line Style), recolouring (Select by Color ›
    Recolor), graphic styles (saved line/fill/operation sets) and Match Style (the
    eyedropper, in the Graphic Styles panel) exist.
40. **Automation**: Panels › Actions records edits and plays them on another selection;
    MCP and the CLI cover scripting from outside. Batch replay over many files is
    missing.
41. **Design Space conveniences**: Edit › History lists the undo steps and goes back or
    forward to any of them. Missing: tool and accessory prompts on the Make screen, a
    favourite-materials list, an uploaded-images library and project collections (as local
    folders).

42. **Sticker workflow** (Design Space Create Sticker): engine/MCP provide a sticker
    command with a welded border and kiss-cut or die-cut operation metadata. Desktop
    creation, print rendering and hardware depth validation remain open. See the
    [Cricut library](cricut-design-space/edit-bar.md#create-sticker).
43. **Live (non-destructive) shape operations**: engine/MCP Combine retains source
    shapes for Unite, Subtract, Intersect and Exclude and can uncombine them; the desktop
    has Object › Combine (live) and the Inspector changes a combine's operation. Pathfinder
    stays destructive, as in Silhouette.
44. **Offset UI**: the desktop Offset panel previews and applies `shapes.offset` with
    join style and miter limit, and can weld overlapping offsets into one outline.
45. **Templates and Guide layers**: a layer can be a guide layer (Layers panel: shown,
    never cut). Panels › Templates adds sizing backgrounds (shirts, mug wraps, card blanks, a
    tote) on a Templates guide layer. Missing: document presets ("base type").
46. **Make-screen validation**: desktop Cricut preparation offers ordinary compatible mats,
    their usable cut areas, and model-specific matless availability. Missing checks for each machine's limits: Smart Materials
    minimum and maximum lengths, card mats (2×2, 1×2, Joy), Print Then Cut usable area
    and page size, and roller margins. Also missing: remembering the material between mats.
47. **Upload cleanup**: Effect › Erase Colour clears a colour (connected or everywhere)
    from a placed image, and its Brush mode erases under a stroke. Missing: a Restore brush (the
    document keeps no original pixels),
    preview as a single layer (Effect › Reduce Colours, Despeckle and Smooth clean an upload), and saving an upload as a
    printable image rather than an outline. User pattern uploads are also missing.
48. **Monogram and text conveniences**: engine/MCP provide a monogram command, ungroup
    to lines or letters, and curved text by diameter. Desktop builders and editing controls
    are not yet wired.
49. **Silhouette fills, groups and live text**: the `.studio` reader maps line colours to
    layers but drops fill colours, groups and live-text parameters (text comes in as
    outlines); no writer.
50. **Control channel while the window gets no frames**: requests now time out after 10 s
    and `app.screenshot` falls back to a 96 dpi document render, but that render has no
    window chrome, selection or kerf preview, and edits still cannot be applied until the
    window draws again (the headless session could run them off the UI thread).

51. **G-code preview**: the desktop's G-code Preview panel shows a static per-operation
    legend plus the emitted polylines (or the burned bitmap for a Raster operation) in each
    operation's colour, refreshed after edits with a short debounce. Generation and parsing
    run off the UI thread behind a cancelable progress line. Missing (Phase 4): travel and
    order animation, pass stepping, tabs/overcut/focus overlays, a time estimate and
    machine extents.
52. **Mail merge**: `text.mail-merge` fills `{column}` placeholders in live text from a CSV
    and lays one copy per row in a grid (File › Mail Merge…, `stencilcraft-cli mail-merge`,
    MCP `text_mail_merge`). Remaining: a dialog that previews the merge and sets the columns
    and gap (the menu entry uses the command's defaults); a page per row, or a new page when
    the grid runs past the board; placeholders that feed barcode objects; copying placed
    images and groups with the template; a way to pick part of the document as the
    template; and the MCP tool takes the CSV text, not a file path.

The menu-bar placement and proposed engine command for each of these is in
[`menu-map.md`](menu-map.md).


### Barcode output

Tools › Barcode and QR code creates ordinary paths. To change the encoded text, generate
a new code. The quiet zone is empty space, so moving or resizing the artwork can reduce it.
Keep the area clear and scan a proof at production size. QR readers that assume a different
encoding may misread non-ASCII UTF-8 text. Code 128 supports ASCII without GS1 functions.
