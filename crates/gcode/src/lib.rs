//! Per-operation G-code export and preview for StencilCraft documents.
//! The wire format and GRBL replies belong to shared `craft-gcode`.

pub mod laser;
pub mod preview;
mod raster_out;
mod sweep_out;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
pub use stencilcraft_dispatch::SkipReason;
use stencilcraft_dispatch::{Outcome, Registry};
use stencilcraft_doc::{Document, Operation, OperationKind, Process, Strategy};

use laser::Sink;

pub use craft_gcode::{
    Error as WriterError, LaserMode, MAX_PASSES, MAX_POWER, ScanMove, Settings, Writer, check_power,
};

#[derive(Debug, thiserror::Error)]
pub enum GcodeError {
    #[error("gcode: {0}")]
    Invalid(String),
    #[error("gcode: {0}")]
    Write(String),
    /// A preview job asked to stop; no program was produced.
    #[error("gcode: cancelled")]
    Cancelled,
}

/// How a long export lets its caller stop it and watch it advance.
pub struct ExportWatch {
    /// Set to stop between strokes.
    pub cancel: Arc<AtomicBool>,
    /// Counts the strokes written, for a progress line.
    pub strokes: Arc<AtomicU64>,
}

impl ExportWatch {
    /// A fresh watch that has not been cancelled and has no strokes yet.
    pub fn new() -> Self {
        Self {
            cancel: Arc::new(AtomicBool::new(false)),
            strokes: Arc::new(AtomicU64::new(0)),
        }
    }

    /// Counts one stroke about to be written, or says the export was stopped. The shared
    /// writer knows nothing of previews, so the strategy bodies call this between strokes.
    pub(crate) fn stroke(&self) -> Result<(), GcodeError> {
        if self.cancelled() {
            return Err(GcodeError::Cancelled);
        }
        self.strokes.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

impl Default for ExportWatch {
    fn default() -> Self {
        Self::new()
    }
}

/// Output settings shared by the CLI and UI. Mapping layers and selecting operation power is
/// StencilCraft policy; command syntax and encoding belong to [`craft_gcode`].
#[derive(Debug, Clone, PartialEq)]
pub struct GcodeSettings {
    pub feed_mm_per_min: f64,
    pub power: u32,
    pub engrave_power: Option<u32>,
    pub passes: u32,
    pub ramp_power: bool,
    pub mode: LaserMode,
}

impl Default for GcodeSettings {
    fn default() -> Self {
        Self {
            feed_mm_per_min: 1000.0,
            power: 500,
            engrave_power: None,
            passes: 1,
            ramp_power: false,
            mode: LaserMode::Dynamic,
        }
    }
}

impl GcodeSettings {
    fn shared(&self) -> Settings {
        Settings {
            feed_mm_per_min: self.feed_mm_per_min,
            passes: self.passes,
            ramp_power: self.ramp_power,
            mode: self.mode,
        }
    }

    pub fn validate(&self) -> Result<(), GcodeError> {
        self.shared()
            .validate()
            .map_err(|e| GcodeError::Invalid(e.to_string()))?;
        check_power("power", self.power).map_err(|e| GcodeError::Invalid(e.to_string()))?;
        if let Some(power) = self.engrave_power {
            check_power("engrave power", power).map_err(|e| GcodeError::Invalid(e.to_string()))?;
        }
        Ok(())
    }

    pub fn power_for_pass(&self, base: u32, pass: u32) -> u32 {
        self.shared().power_for_pass(base, pass)
    }
}

/// The exported program plus the warnings raised for it (skipped operations, clamped passes).
#[derive(Debug, Clone, PartialEq)]
pub struct GcodeReport {
    pub text: String,
    pub warnings: Vec<String>,
}

/// The registry that drives one export. ADR 0003 decision 2A: only the Laser tool is registered,
/// so Score (Creaser), Draw (Pen), Punch and PrintThenCut (Print) have no driver and are skipped
/// with one warning each, never burned as laser passes.
pub fn default_registry<'a, 'w>() -> Registry<Process, Strategy, laser::Block<'a>, Sink<'w>> {
    let mut registry = Registry::new();
    // The Laser driver serves one tool; registration cannot fail for a fresh registry.
    let _ = registry.register(laser::Laser);
    registry
}

/// Whether the default registry emits an operation of `kind`, or why it does not.
///
/// This is the same registry [`export_report`] uses, so the UI can name an
/// operation's tool without duplicating the driver policy (ADR 0003 decision 2A).
pub fn support(kind: OperationKind) -> Result<(), SkipReason> {
    default_registry().supports(kind.process(), kind.strategy())
}

/// Serialise a document to G-code, returning the program and its warnings.
///
/// The operation loop, banner, per-operation comment and hidden-operation skip stay here; power,
/// feed and passes are applied by the Laser driver's `prepare` and the strokes by its strategy.
pub fn export_report(doc: &Document, settings: &GcodeSettings) -> Result<GcodeReport, GcodeError> {
    export_report_watched(doc, settings, None)
}

/// The same export, letting a preview stop it between strokes and watch its progress.
pub fn export_report_watched(
    doc: &Document,
    settings: &GcodeSettings,
    watch: Option<&ExportWatch>,
) -> Result<GcodeReport, GcodeError> {
    settings.validate()?;
    doc.validate()
        .map_err(|e| GcodeError::Invalid(e.to_string()))?;
    let banner = format!(
        "generated by stencilcraft ({} shapes, kerf {:.3} mm)",
        doc.shape_count(),
        doc.kerf.width_mm
    );
    let mut writer =
        Writer::new(settings.shared(), &banner).map_err(|e| GcodeError::Invalid(e.to_string()))?;
    let mut warnings: Vec<String> = Vec::new();
    for op in doc.operations.iter().filter(|op| !op.kind.is_guide()) {
        if watch.is_some_and(ExportWatch::cancelled) {
            return Err(GcodeError::Cancelled);
        }
        let kind = op.kind.kind_name();
        writer.comment(&format!("operation {} ({kind})", op.name));
        if !op.visible {
            writer.comment("(operation hidden, skipped)");
            continue;
        }
        let block = laser::Block::from_operation(op, doc);
        // The registry, block and sink borrow the writer and warnings; drop them before the
        // skip handling below re-borrows those same values.
        let outcome = {
            let registry = default_registry();
            let mut sink = Sink {
                writer: &mut writer,
                settings,
                warnings: &mut warnings,
                power: settings.power,
                watch,
            };
            registry.run(
                op.kind.process(),
                op.effective_strategy(),
                &block,
                &mut sink,
            )
        };
        match outcome {
            Ok(Outcome::Emitted) => warn_unapplied_settings(op, &mut warnings),
            Ok(Outcome::Skipped(reason)) => {
                let why = skip_reason_text(&reason);
                writer.comment(&format!("operation {} ({kind}) skipped: {why}", op.name));
                warnings.push(format!("operation {} ({kind}) skipped: {why}", op.name));
            }
            Err(e) => {
                if watch.is_some_and(ExportWatch::cancelled) {
                    return Err(GcodeError::Cancelled);
                }
                return Err(GcodeError::Write(e.to_string()));
            }
        }
    }
    if watch.is_some_and(ExportWatch::cancelled) {
        return Err(GcodeError::Cancelled);
    }
    Ok(GcodeReport {
        text: writer.finish(),
        warnings,
    })
}

/// One warning per stored setting the laser export does not carry out, so a value in the
/// document is never dropped silently. The kind sits between the name and the colon because the
/// preview reads `operation NAME: reason` as why an operation came out empty.
fn warn_unapplied_settings(op: &Operation, warnings: &mut Vec<String>) {
    let kind = op.kind.kind_name();
    if op.settings.focus_mm != 0.0 {
        warnings.push(format!(
            "operation {} ({kind}): focus {} mm is not applied, G-code export has no Z moves",
            op.name, op.settings.focus_mm
        ));
    }
    if !op.settings.tabs.is_empty() {
        warnings.push(format!(
            "operation {} ({kind}): tabs are not applied, contours are cut whole",
            op.name
        ));
    }
}

/// The `S` word an operation runs at: its own power percent, else the export default
/// (Engrave has its own default). Shared with the preview's raster tint so both see the
/// same levels.
pub fn operation_power(op: &Operation, settings: &GcodeSettings) -> Result<u32, GcodeError> {
    if op.settings.power > 0.0 {
        let percent = op.settings.power;
        if !percent.is_finite() || !(0.0..=100.0).contains(&percent) {
            return Err(GcodeError::Invalid(format!(
                "operation {}: power {percent} percent is outside 0..=100 or not finite",
                op.name
            )));
        }
        Ok(((percent / 100.0) * f64::from(MAX_POWER)).round().max(0.0) as u32)
    } else {
        Ok(match op.kind {
            OperationKind::Engrave => settings.engrave_power.unwrap_or(settings.power),
            _ => settings.power,
        })
    }
}

/// Human-readable reason for a skip, without leaking debug formatting into the machine stream.
fn skip_reason_text(reason: &SkipReason) -> String {
    match reason {
        SkipReason::NoTool => "no tool assigned".to_string(),
        SkipReason::NoDriver(tool) => format!("no G-code driver for tool {tool}"),
        SkipReason::Unsupported(tool, strategy) => {
            format!("tool {tool} does not support strategy {strategy}")
        }
    }
}

/// Serialise a document to G-code. Kept as a text-only wrapper so existing callers compile.
pub fn export(doc: &Document, settings: &GcodeSettings) -> Result<String, GcodeError> {
    Ok(export_report(doc, settings)?.text)
}

#[cfg(test)]
mod tests {
    use kurbo::Point;

    use super::*;

    fn line_doc() -> Document {
        let mut doc = Document::default();
        let mut p = kurbo::BezPath::new();
        p.move_to(Point::new(0.0, 0.0));
        p.line_to(Point::new(10.0, 0.0));
        let id = doc.push_shape(0, p).unwrap().id;
        doc.operations.push(stencilcraft_doc::Operation {
            id: 1,
            name: "cut".to_string(),
            kind: stencilcraft_doc::OperationKind::Cut,
            settings: Default::default(),
            color: None,
            visible: true,
            locked: false,
            members: vec![id],
            icon: None,
        });
        doc
    }

    #[test]
    fn header_and_footer_modality() {
        let g = export(&line_doc(), &GcodeSettings::default()).unwrap();
        assert!(g.contains("G21"));
        assert!(g.contains("G90"));
        // The header starts dark; power arrives just before the first cut.
        assert!(g.contains("M4 S0 ; laser off until the first cut"), "{g}");
        assert!(g.contains("M4 S500"), "{g}");
        assert!(g.contains("M5"));
        assert!(g.starts_with("; generated by stencilcraft"));
    }

    #[test]
    fn travel_then_cut_with_feed() {
        let g = export(&line_doc(), &GcodeSettings::default()).unwrap();
        assert!(g.contains("G0 X0.0000 Y0.0000"), "{g}");
        assert!(g.contains("G1 X10.0000 Y0.0000 F1000"), "{g}");
    }

    #[test]
    fn rapids_never_run_with_the_beam_on() {
        let mut doc = Document::default();
        for x in [0.0, 40.0] {
            let mut p = kurbo::BezPath::new();
            p.move_to(Point::new(x, 0.0));
            p.line_to(Point::new(x + 10.0, 0.0));
            doc.push_shape(0, p).unwrap();
        }
        let g = export(&doc, &GcodeSettings::default()).unwrap();
        let mut beam_on = false;
        for line in g.lines().filter(|l| !l.starts_with(';')) {
            if line.starts_with("M4 S0") || line.starts_with("M5") {
                beam_on = false;
            } else if line.starts_with("M4 ") || line.starts_with("M3 ") {
                beam_on = !line.ends_with("S0");
            } else if line.starts_with("G0") {
                assert!(!beam_on, "rapid with the beam on:\n{g}");
            }
        }
    }

    #[test]
    fn constant_mode_uses_m3() {
        let g = export(
            &line_doc(),
            &GcodeSettings {
                mode: LaserMode::Constant,
                ..GcodeSettings::default()
            },
        )
        .unwrap();
        assert!(g.contains("M3 S0"), "{g}");
        assert!(g.contains("M3 S500"), "{g}");
        assert!(!g.contains("M4"), "{g}");
    }

    #[test]
    fn engraved_layers_take_their_own_power() {
        let mut doc = Document::default();
        doc.layers.push(stencilcraft_doc::Layer::new("score"));
        let mut p = kurbo::BezPath::new();
        p.move_to(Point::new(0.0, 0.0));
        p.line_to(Point::new(5.0, 0.0));
        p.line_to(Point::new(5.0, 4.0));
        p.line_to(Point::new(0.0, 4.0));
        p.close_path();
        let sid = doc.push_shape(1, p).unwrap().id;
        let cid = doc
            .push_shape(0, {
                let mut cut = kurbo::BezPath::new();
                cut.move_to(Point::new(0.0, 20.0));
                cut.line_to(Point::new(5.0, 20.0));
                cut
            })
            .unwrap()
            .id;
        doc.operations.push(stencilcraft_doc::Operation {
            id: 1,
            name: "cut".to_string(),
            kind: stencilcraft_doc::OperationKind::Cut,
            settings: Default::default(),
            color: None,
            visible: true,
            locked: false,
            members: vec![cid],
            icon: None,
        });
        doc.operations.push(stencilcraft_doc::Operation {
            id: 2,
            name: "score".to_string(),
            kind: stencilcraft_doc::OperationKind::Engrave,
            settings: Default::default(),
            color: None,
            visible: true,
            locked: false,
            members: vec![sid],
            icon: None,
        });
        let g = export(
            &doc,
            &GcodeSettings {
                power: 800,
                engrave_power: Some(150),
                ..GcodeSettings::default()
            },
        )
        .unwrap();
        assert!(g.contains("M4 S800"), "{g}");
        assert!(g.contains("M4 S150"), "{g}");
    }

    #[test]
    fn passes_repeat_each_contour() {
        let g = export(
            &line_doc(),
            &GcodeSettings {
                passes: 3,
                ..GcodeSettings::default()
            },
        )
        .unwrap();
        assert_eq!(g.matches("G1 X10.0000 Y0.0000 F1000").count(), 3, "{g}");
        assert_eq!(g.matches("M4 S500").count(), 3, "{g}");
        assert!(g.contains("; pass 1 of 3"), "{g}");
        assert!(g.contains("; pass 3 of 3"), "{g}");
    }

    #[test]
    fn an_operation_pass_count_beats_the_export_default() {
        let mut doc = line_doc();
        doc.operations[0].settings.passes = 2;
        let g = export(
            &doc,
            &GcodeSettings {
                passes: 3,
                ..GcodeSettings::default()
            },
        )
        .unwrap();
        assert_eq!(g.matches("G1 X10.0000 Y0.0000 F1000").count(), 2, "{g}");
        assert!(g.contains("; pass 2 of 2"), "{g}");
        assert!(!g.contains("; pass 3 of 3"), "{g}");
    }

    #[test]
    fn ramp_power_climbs_to_the_set_power() {
        let settings = GcodeSettings {
            passes: 4,
            ramp_power: true,
            ..GcodeSettings::default()
        };
        assert_eq!(settings.power_for_pass(800, 1), 200);
        assert_eq!(settings.power_for_pass(800, 2), 400);
        assert_eq!(settings.power_for_pass(800, 3), 600);
        assert_eq!(settings.power_for_pass(800, 4), 800);
        // Without a ramp every pass is the full power.
        let flat = GcodeSettings {
            passes: 4,
            ..GcodeSettings::default()
        };
        assert_eq!(flat.power_for_pass(800, 1), 800);
        // Never round a pass down to a beam-off pass.
        let fine = GcodeSettings {
            passes: MAX_PASSES,
            ramp_power: true,
            ..GcodeSettings::default()
        };
        assert!(fine.power_for_pass(3, 1) >= 1);
    }

    #[test]
    fn closed_loops_return_to_start() {
        let mut doc = Document::default();
        let mut p = kurbo::BezPath::new();
        p.move_to(Point::new(0.0, 0.0));
        p.line_to(Point::new(10.0, 0.0));
        p.line_to(Point::new(10.0, 10.0));
        p.close_path();
        let id = doc.push_shape(0, p).unwrap().id;
        doc.operations.push(stencilcraft_doc::Operation {
            id: 1,
            name: "cut".to_string(),
            kind: stencilcraft_doc::OperationKind::Cut,
            settings: Default::default(),
            color: None,
            visible: true,
            locked: false,
            members: vec![id],
            icon: None,
        });
        let g = export(&doc, &GcodeSettings::default()).unwrap();
        let last_y10 = g.matches("Y0.0000").count();
        assert!(last_y10 >= 2, "must return to start on a closed loop:\n{g}");
    }

    #[test]
    fn bad_feed_rejected() {
        assert!(matches!(
            export(
                &line_doc(),
                &GcodeSettings {
                    feed_mm_per_min: 0.0,
                    ..GcodeSettings::default()
                }
            ),
            Err(GcodeError::Invalid(_))
        ));
    }

    #[test]
    fn out_of_range_profiles_rejected() {
        for settings in [
            GcodeSettings {
                power: MAX_POWER + 1,
                ..GcodeSettings::default()
            },
            GcodeSettings {
                engrave_power: Some(MAX_POWER + 1),
                ..GcodeSettings::default()
            },
            GcodeSettings {
                passes: 0,
                ..GcodeSettings::default()
            },
            GcodeSettings {
                passes: MAX_PASSES + 1,
                ..GcodeSettings::default()
            },
        ] {
            assert!(
                matches!(settings.validate(), Err(GcodeError::Invalid(_))),
                "accepted {settings:?}"
            );
        }
    }

    #[test]
    fn nan_kerf_rejected() {
        let mut doc = Document::default();
        doc.kerf.width_mm = f64::NAN;
        assert!(matches!(
            export(&doc, &GcodeSettings::default()),
            Err(GcodeError::Invalid(_))
        ));
    }
}
