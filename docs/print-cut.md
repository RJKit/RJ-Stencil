# Printable registration sheet (Print & Cut)

Create a printable page and its vector artwork with:

```sh
cargo run --release -p stencilcraft-cli -- print-cut \
  --in examples/starter.stencilcraft --out print-cut.svg
```

The SVG page is the artboard plus a 12 mm margin on each side. It has a small
black square in the top-left and asymmetric corner registration marks at the
top-right and bottom-left, plus the original cut/engrave paths in a nested,
physical-size SVG viewport. The asymmetry is intentional: keep the printed page
in the same orientation when aligning it on the mat. Print at **100% / actual
size** and disable “fit to page”; confirm the printer paper size matches the
page dimensions recorded in the root SVG.

This is a printable registration template and visual/manual alignment aid only.
It does not yet use a cutter's optical sensor, emit documented model-specific
registration commands, compensate for printer scaling, or calibrate machine
alignment. The `cut` command must not be treated as an automatic Print & Cut
workflow. Check mark visibility and test the workflow with pen/paper on the
specific model before cutting material.

Registration marks should not overlap artwork: the current fixed margin keeps
them outside the artwork viewport. Printer margins and supported page sizes
vary, so the generated SVG still needs to be sent to a printer that supports its
physical page size. StencilCraft does not launch or configure a printer.

For common setup failures—paper/mat orientation mismatch, clipped/faint marks,
scanner obstruction, or printer page-size mismatch—see the
[manufacturer's Print & Cut troubleshooting guidance](https://silhouetteamerica.freshdesk.com/support/solutions/articles/35000276219-print-and-cut-troubleshooting).

## Mark layouts in the app and in Print Then Cut sheets

This section is about the desktop **Print & Cut** panel and the
`production.print-sheet` / `export_print_sheet` sheets, not the `print-cut` CLI
template above.

| Layout | What the cutter can correct from it | Cutters |
|---|---|---|
| Type 1: square and two brackets | Offset, rotation, scale across and along the feed, skew between the two axes (three points) | Silhouette cutters with a registration sensor |
| Type 2: four brackets | The same, plus sheets whose far edges are no longer parallel | CAMEO 5 Alpha, Alpha Plus, CAMEO Pro MK II |
| Either one, with **Fit Marks to Design** | The same as without it, measured over a shorter span | The same as without it |

Silhouette documents three-mark registration and the four-mark system of the
[CAMEO 5 Alpha and Pro MK II](https://silhouetteamerica.freshdesk.com/support/solutions/articles/35000206201-silhouette-connect-overview).
It does not publish what its firmware corrects; the middle column follows from
the number of points, as Graphtec describes it for
[its own cutters](https://mygraphtec.jp/site_download/manual/ce8000/HTML_ENG/ce8000_eng/CE8000-151-05-01.html).
The panel offers Type 2 only for a cutter that reads it.

**Fit Marks to Design** (`page.compact` in the sheet options) moves the right and
bottom marks in to the artwork, so the rest of the sheet stays free. Put the
design at the top left of the safe area to save the most. Only the square (Type 1)
or the top-left bracket (Type 2) stays where it was. The marks keep their length
and thickness, and the box never gets narrower or shorter than three mark
lengths, so the brackets of one edge do not run into each other. Silhouette allows marks
[at any inset as long as they do not cross](https://www.silhouetteamerica.com/software/release-notes/id/3)
(Studio 4.4.895). The panel offers it only for a cutter StencilCraft can have
read marks, or with no cutter chosen. Cricut marks have a fixed layout, so Cricut
machines refuse it in the sheet options, where the bleed must also be 2 mm or
less.

The desktop **Send** tab does not make the cutter read marks. For Type 2 the panel
shows the `stencilcraft-cli cut --regmarks W,L,X,Y --regmark-quad` command with
the numbers for the current marks (see [`machine.md`](machine.md)). `cut` tells
the cutter 20 mm by 0.5 mm marks, which are
[Silhouette's defaults](https://silhouetteamerica.freshdesk.com/support/solutions/articles/35000273900-troubleshooting-silhouette-go),
so keep length and thickness there. For Type 1 the panel shows no command: the
app draws the square outside the mark box, while
[inkscape-silhouette](https://github.com/fablabnbg/inkscape-silhouette/blob/main/render_silhouette_regmarks.py)
draws it inside, with its outer corner on the first position, so which position to
give the cutter for these marks is not confirmed. None of this has been verified
on hardware.

Intermediate or segment marks for long jobs are not offered: StencilCraft has no
published command that makes a supported cutter read them.
