//! The `run` pipeline: load → (kerf) → (tile) → export.
//!
//! Splitting the load/transform/export core from `run`'s argument handling keeps
//! the logic testable without shelling out and keeps `main.rs` thin.

use stencilcraft_doc::Document;
use stencilcraft_gcode::GcodeSettings;

pub enum ExportKind {
    Svg,
    Svgz,
    Dxf,
    Gcode,
    Pdf,
    Png,
    Jpeg,
}

impl ExportKind {
    /// `.svg`, `.svgz`, `.dxf`, `.gcode` by extension, defaulting to SVG — and honest about
    /// which one it picked, per the CLI's message contract.
    pub fn from_filename(name: &str) -> (Self, String) {
        let extension = std::path::Path::new(name)
            .extension()
            .and_then(std::ffi::OsStr::to_str)
            .unwrap_or_default();
        let kind = craft_file_formats::from_extension(extension);
        let output = match kind {
            Some(craft_file_formats::Format::Dxf) => Self::Dxf,
            Some(craft_file_formats::Format::Pdf) => Self::Pdf,
            Some(craft_file_formats::Format::Png) => Self::Png,
            Some(craft_file_formats::Format::Jpeg) => Self::Jpeg,
            Some(craft_file_formats::Format::Gcode) => Self::Gcode,
            Some(craft_file_formats::Format::Svg) => Self::Svg,
            Some(craft_file_formats::Format::Svgz) => Self::Svgz,
            _ => return (Self::Svg, format!("{name}.svg")),
        };
        (output, name.to_string())
    }
}

/// Tile geometry, parsed from `WxH` with an independent overlap request and an
/// optional registration-mark stamp.
pub struct Tiling {
    pub sheet_w: f64,
    pub sheet_h: f64,
    pub overlap: f64,
    pub prefix: String,
    pub marks: bool,
    pub scope: stencilcraft_tiling::TileScope,
}

#[derive(Debug, thiserror::Error)]
pub enum PipelineError {
    #[error("{0}")]
    User(String),
}

/// The lines to print plus any warnings the exporter raised (skipped operations, clamped passes).
#[derive(Debug, Clone, PartialEq)]
pub struct PipelineOutput {
    pub lines: Vec<String>,
    pub warnings: Vec<String>,
}

struct Rendered {
    final_name: String,
    bytes: Vec<u8>,
    warnings: Vec<String>,
    gcode_text: Option<String>,
}

/// Export knobs shared by the single-file path and the preview.
pub struct ExportOptions {
    /// G-code profile; other formats ignore it.
    pub gcode: GcodeSettings,
    /// Pixels per inch for `.png`/`.jpg` exports.
    pub dpi: f64,
    /// Print the parsed per-operation G-code summary.
    pub preview: bool,
}

/// Replace control characters so a hostile operation name cannot drive the terminal.
pub(crate) fn sanitize_line(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

/// Load a document, then operate:
/// 1. if `kerf_mm` is Some, kerf-compensate into a derived document;
/// 2. if `tiling` is Some, produce per-sheet documents and export each one;
/// 3. otherwise export the single document.
///
/// Returns one human-readable report line per exported file, plus the exporter's warnings.
pub fn run_pipeline(
    doc: &Document,
    kerf_mm: Option<f64>,
    kerf_options: &stencilcraft_kerf::OffsetOptions,
    tiling: Option<&Tiling>,
    export_base: &str,
    export: &ExportOptions,
) -> Result<PipelineOutput, PipelineError> {
    if export.preview {
        if tiling.is_some() {
            return Err(PipelineError::User(
                "--preview applies to a single .gcode export, not a tiled export".to_string(),
            ));
        }
        let (kind, _) = ExportKind::from_filename(export_base);
        if !matches!(kind, ExportKind::Gcode) {
            return Err(PipelineError::User(
                "--preview applies to a single .gcode export".to_string(),
            ));
        }
    }
    let compensated = match kerf_mm {
        Some(k) => {
            let mut with_setting = doc.clone();
            with_setting.kerf.width_mm = k;
            Some(
                stencilcraft_kerf::apply_with(&with_setting, kerf_options)
                    .map_err(|e| PipelineError::User(e.to_string()))?,
            )
        }
        None => stencilcraft_kerf::apply_for_export(doc, kerf_options)
            .map_err(|e| PipelineError::User(e.to_string()))?
            .into_owned()
            .into(),
    };
    let working = compensated.as_ref().unwrap_or(doc);

    let Some(tiling) = tiling else {
        let rendered = render(working, export_base, &export.gcode, export.dpi)?;
        let mut lines = vec![format!(
            "exported: {export_base} (kerf {:.3} mm)",
            working.kerf.width_mm
        )];
        if export.preview {
            let text = rendered.gcode_text.as_deref().ok_or_else(|| {
                PipelineError::User("--preview applies to a single .gcode export".to_string())
            })?;
            let parsed = stencilcraft_gcode::preview::parse_with_warnings(text, &rendered.warnings)
                .map_err(|e| PipelineError::User(format!("--preview: {e}")))?;
            lines.extend(
                parsed
                    .summary()
                    .into_iter()
                    .map(|line| sanitize_line(&line)),
            );
        }
        std::fs::write(&rendered.final_name, &rendered.bytes)
            .map_err(|e| PipelineError::User(format!("{}: {e}", rendered.final_name)))?;
        return Ok(PipelineOutput {
            lines,
            warnings: rendered.warnings,
        });
    };

    let options = stencilcraft_tiling::SheetOptions {
        sheet_w: tiling.sheet_w,
        sheet_h: tiling.sheet_h,
        overlap_mm: tiling.overlap,
        marks: tiling.marks,
        scope: tiling.scope,
    };
    let pieces = stencilcraft_tiling::tile_document_with(working, &options)
        .map_err(|e| PipelineError::User(e.to_string()))?;
    let mut reports = Vec::with_capacity(pieces.len());
    for (i, piece) in pieces.iter().enumerate() {
        let tile_name = format!("{}-{i:02}.svg", tiling.prefix);
        let text = stencilcraft_import::write_document(piece, "svg", 300.0)
            .map_err(|e| PipelineError::User(e.to_string()))?;
        std::fs::write(&tile_name, text)
            .map_err(|e| PipelineError::User(format!("{tile_name}: {e}")))?;
        reports.push(format!(
            "tile {i}: {tile_name} ({} × {} mm, {} shapes)",
            piece.board.width_mm,
            piece.board.height_mm,
            piece.shape_count()
        ));
    }
    reports.push(format!(
        "exported {} tiles: base {} (kerf {:.3} mm, overlap {:.1} mm)",
        pieces.len(),
        tiling.prefix,
        working.kerf.width_mm,
        tiling.overlap
    ));
    Ok(PipelineOutput {
        lines: reports,
        warnings: if tiling.scope == stencilcraft_tiling::TileScope::Page {
            stencilcraft_tiling::past_board_warning(working)
                .into_iter()
                .collect()
        } else {
            Vec::new()
        },
    })
}

fn render(
    doc: &Document,
    path: &str,
    gcode: &GcodeSettings,
    dpi: f64,
) -> Result<Rendered, PipelineError> {
    let (kind, final_name) = ExportKind::from_filename(path);
    let user = |e: &dyn std::fmt::Display| PipelineError::User(e.to_string());
    let (bytes, warnings, gcode_text) = match kind {
        ExportKind::Pdf => (
            stencilcraft_import::write_document(doc, "pdf", dpi).map_err(|e| user(&e))?,
            Vec::new(),
            None,
        ),
        ExportKind::Png => (
            stencilcraft_import::write_document(doc, "png", dpi).map_err(|e| user(&e))?,
            Vec::new(),
            None,
        ),
        ExportKind::Jpeg => (
            stencilcraft_import::write_document(doc, "jpg", dpi).map_err(|e| user(&e))?,
            Vec::new(),
            None,
        ),
        ExportKind::Svg => (
            stencilcraft_import::write_document(doc, "svg", dpi).map_err(|e| user(&e))?,
            Vec::new(),
            None,
        ),
        ExportKind::Svgz => (
            stencilcraft_import::write_document(doc, "svgz", dpi).map_err(|e| user(&e))?,
            Vec::new(),
            None,
        ),
        ExportKind::Dxf => (
            stencilcraft_import::write_document(doc, "dxf", dpi).map_err(|e| user(&e))?,
            Vec::new(),
            None,
        ),
        ExportKind::Gcode => {
            let report = stencilcraft_gcode::export_report(doc, gcode).map_err(|e| user(&e))?;
            let text = report.text;
            (text.clone().into_bytes(), report.warnings, Some(text))
        }
    };
    Ok(Rendered {
        final_name,
        bytes,
        warnings,
        gcode_text,
    })
}

/// Parse `400x600` (mm, case-insensitive x).
pub fn parse_sheet_size(s: &str) -> Result<(f64, f64), PipelineError> {
    let (w, h) = s.split_once(['x', 'X']).ok_or_else(|| {
        PipelineError::User(format!("--tile-sheet {s}: expected WxH (e.g. 400x600)"))
    })?;
    let w: f64 = w
        .trim()
        .parse()
        .map_err(|_| PipelineError::User(format!("--tile-sheet {s}: bad width")))?;
    let h: f64 = h
        .trim()
        .parse()
        .map_err(|_| PipelineError::User(format!("--tile-sheet {s}: bad height")))?;
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
        return Err(PipelineError::User(format!(
            "--tile-sheet {s}: must be positive"
        )));
    }
    Ok((w, h))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sheet_sizes_parse() {
        assert_eq!(parse_sheet_size("400x600").unwrap(), (400.0, 600.0));
        assert_eq!(parse_sheet_size("300 X 200").unwrap(), (300.0, 200.0));
        assert!(parse_sheet_size("400").is_err());
        assert!(parse_sheet_size("-5x600").is_err());
    }

    #[test]
    fn export_kind_by_suffix() {
        let (kind, name) = ExportKind::from_filename("out.dxf");
        assert!(matches!(kind, ExportKind::Dxf));
        assert_eq!(name, "out.dxf");
        let (kind, name) = ExportKind::from_filename("out");
        assert!(matches!(kind, ExportKind::Svg));
        assert_eq!(name, "out.svg");
    }

    #[test]
    fn pipeline_exports_svg_to_tmp() {
        use stencilcraft_testkit as tk;
        let dir = std::env::temp_dir().join("sc-pipeline-tests");
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_current_dir(&dir).unwrap();
        let out = dir.join("pipe").to_string_lossy().into_owned();
        let report = run_pipeline(
            &tk::simple_square(),
            None,
            &Default::default(),
            None,
            &out,
            &ExportOptions {
                gcode: GcodeSettings::default(),
                dpi: 96.0,
                preview: false,
            },
        )
        .unwrap();
        assert_eq!(report.lines.len(), 1);
        assert!(report.warnings.is_empty());
        let svg_name = ExportKind::from_filename(&out).1;
        let text = std::fs::read_to_string(&svg_name).unwrap();
        assert!(text.contains("stencilcraft-cut"));
    }

    #[test]
    fn pipeline_tiles_into_files() {
        use stencilcraft_testkit as tk;
        let dir = std::env::temp_dir().join("sc-pipeline-tests");
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_current_dir(&dir).unwrap();
        let tiling = Tiling {
            sheet_w: 300.0,
            sheet_h: 300.0,
            overlap: 10.0,
            prefix: dir.join("t").to_string_lossy().into_owned(),
            marks: false,
            scope: stencilcraft_tiling::TileScope::Page,
        };
        let reports = run_pipeline(
            &tk::big_diagonal(),
            Some(0.2),
            &Default::default(),
            Some(&tiling),
            "ignored",
            &ExportOptions {
                gcode: GcodeSettings::default(),
                dpi: 96.0,
                preview: false,
            },
        )
        .unwrap();
        // The diagonal misses the top-left sheet, which is not exported: 3 tiles
        // plus the summary line.
        assert_eq!(reports.lines.len(), 4);
        assert!(
            std::fs::read_to_string(format!("{}-00.svg", tiling.prefix))
                .unwrap()
                .contains("stencilcraft-cut")
        );
    }

    #[test]
    fn pipeline_rejects_bad_kerf() {
        use stencilcraft_testkit as tk;
        let r = run_pipeline(
            &tk::simple_square(),
            Some(-1.0),
            &Default::default(),
            None,
            "/tmp/never",
            &ExportOptions {
                gcode: GcodeSettings::default(),
                dpi: 96.0,
                preview: false,
            },
        );
        assert!(r.is_err());
    }

    fn with_score(mut doc: stencilcraft_doc::Document, name: &str) -> stencilcraft_doc::Document {
        doc.operations.push(stencilcraft_doc::Operation {
            id: 99,
            name: name.to_string(),
            kind: stencilcraft_doc::OperationKind::Score,
            settings: stencilcraft_doc::OperationSettings::default(),
            color: None,
            visible: true,
            locked: false,
            members: vec![1],
            icon: None,
        });
        doc
    }

    #[test]
    fn preview_lists_each_operation_and_writes_the_gcode() {
        let dir = std::env::temp_dir().join("sc-pipeline-tests");
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_current_dir(&dir).unwrap();
        let doc = with_score(stencilcraft_testkit::simple_square(), "score");
        let out = dir.join("preview.gcode").to_string_lossy().into_owned();
        let report = run_pipeline(
            &doc,
            None,
            &Default::default(),
            None,
            &out,
            &ExportOptions {
                gcode: GcodeSettings::default(),
                dpi: 96.0,
                preview: true,
            },
        )
        .unwrap();
        let preview: Vec<_> = report
            .lines
            .iter()
            .filter(|line| line.starts_with("preview: "))
            .collect();
        assert_eq!(preview.len(), 2);
        assert!(preview.iter().any(|line| line.contains("skipped")));
        let written = std::fs::read_to_string(&out).unwrap();
        assert!(written.contains("; operation cut"));
        assert!(written.contains("skipped"));

        let plain = run_pipeline(
            &doc,
            None,
            &Default::default(),
            None,
            &out,
            &ExportOptions {
                gcode: GcodeSettings::default(),
                dpi: 96.0,
                preview: false,
            },
        )
        .unwrap();
        assert!(
            plain
                .lines
                .iter()
                .all(|line| !line.starts_with("preview: "))
        );
    }

    #[test]
    fn preview_rejects_non_gcode_and_tiling() {
        let doc = stencilcraft_testkit::simple_square();
        let svg = std::env::temp_dir().join("sc-preview.svg");
        let err = run_pipeline(
            &doc,
            None,
            &Default::default(),
            None,
            &svg.to_string_lossy(),
            &ExportOptions {
                gcode: GcodeSettings::default(),
                dpi: 96.0,
                preview: true,
            },
        )
        .unwrap_err();
        assert!(matches!(err, PipelineError::User(ref message) if message.contains(".gcode")));
        assert!(!svg.exists());

        let tiling = Tiling {
            sheet_w: 300.0,
            sheet_h: 300.0,
            overlap: 0.0,
            prefix: "/tmp/sc-preview-tile".to_string(),
            marks: false,
            scope: stencilcraft_tiling::TileScope::Page,
        };
        let err = run_pipeline(
            &doc,
            None,
            &Default::default(),
            Some(&tiling),
            "/tmp/sc-preview.gcode",
            &ExportOptions {
                gcode: GcodeSettings::default(),
                dpi: 96.0,
                preview: true,
            },
        )
        .unwrap_err();
        assert!(matches!(err, PipelineError::User(ref message) if message.contains(".gcode")));
    }

    #[test]
    fn preview_sanitizes_control_characters() {
        let dir = std::env::temp_dir().join("sc-pipeline-tests");
        std::fs::create_dir_all(&dir).unwrap();
        std::env::set_current_dir(&dir).unwrap();
        let doc = with_score(stencilcraft_testkit::simple_square(), "bad\u{1b}name");
        let out = dir.join("sanitize.gcode").to_string_lossy().into_owned();
        let report = run_pipeline(
            &doc,
            None,
            &Default::default(),
            None,
            &out,
            &ExportOptions {
                gcode: GcodeSettings::default(),
                dpi: 96.0,
                preview: true,
            },
        )
        .unwrap();
        assert!(report.lines.iter().any(|line| line.contains("bad name")));
        assert!(report.lines.iter().all(|line| !line.contains('\u{1b}')));
    }
}
