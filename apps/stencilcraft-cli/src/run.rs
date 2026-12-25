//! `run --in FILE [--command JSON]... [--apply-kerf MM] [--kerf-join miter|round|bevel]
//!      [--kerf-limit N] [--tile-sheet WxH] [--overlap MM] [--tile-prefix PREFIX]
//!      [--tile-marks] --export OUT`

use super::pipeline::{self, PipelineError, Tiling};
use stencilcraft_gcode::GcodeSettings;

pub struct RunRequest {
    pub input: Option<String>,
    pub kerf_mm: Option<f64>,
    pub tiling: Option<Tiling>,
    pub export: Option<String>,
    /// `--preview`: print the parsed per-operation G-code summary (`.gcode` only).
    pub preview: bool,
    pub overlap: f64,
    /// `--tile-prefix`, wherever it appears on the command line: the tiling block
    /// itself may be introduced before or after it.
    pub tile_prefix: Option<String>,
    /// `--tile-marks`: stamp registration marks on every sheet.
    pub tile_marks: bool,
    /// `--tile-bounds page|artwork`: tile the page (default) or the visible artwork bounds.
    pub tile_scope: stencilcraft_tiling::TileScope,
    /// Cut profile for `.gcode` exports; other formats ignore it.
    pub gcode: GcodeSettings,
    /// Pixels per inch for `.png`/`.jpg` exports.
    pub dpi: f64,
    /// `--kerf-join` / `--kerf-limit`: corner handling for `--apply-kerf`.
    pub kerf_options: stencilcraft_kerf::OffsetOptions,
    /// `--command JSON`, in order: engine commands run on the document before kerf
    /// and export (e.g. `{"command":"shapes.replicate-fill","params":{...}}`).
    pub commands: Vec<stencilcraft_engine::Command>,
}

impl Default for RunRequest {
    fn default() -> Self {
        Self {
            input: None,
            kerf_mm: None,
            tiling: None,
            export: None,
            preview: false,
            overlap: 0.0,
            tile_prefix: None,
            tile_marks: false,
            tile_scope: stencilcraft_tiling::TileScope::Page,
            gcode: GcodeSettings::default(),
            dpi: 300.0,
            kerf_options: stencilcraft_kerf::OffsetOptions::default(),
            commands: Vec::new(),
        }
    }
}

impl RunRequest {
    /// Hand-rolled POSIX-style parsing, as with the parent binary: plain flags,
    /// no shell escapes, honest errors.
    pub fn parse(args: &[String]) -> Result<Self, PipelineError> {
        let mut req = RunRequest::default();
        let mut i = 0;
        while i < args.len() {
            let flag = args[i].as_str();
            let value = || -> Result<&str, PipelineError> {
                args.get(i + 1)
                    .map(String::as_str)
                    .ok_or_else(|| PipelineError::User(format!("{flag} needs a value")))
            };
            // Most flags take a value; `--tile-marks` and `--help` do not.
            let mut advance = 2;
            match flag {
                "--in" => req.input = Some(value()?.to_string()),
                "--command" => {
                    let v = value()?;
                    req.commands.push(
                        serde_json::from_str(v)
                            .map_err(|e| PipelineError::User(format!("--command {v}: {e}")))?,
                    );
                }
                "--apply-kerf" => {
                    let v = value()?;
                    req.kerf_mm = Some(v.trim().parse().map_err(|_| {
                        PipelineError::User(format!("--apply-kerf {v}: expected a number of mm"))
                    })?);
                }
                "--kerf-join" => {
                    let v = value()?;
                    req.kerf_options.join =
                        stencilcraft_kerf::JoinStyle::parse(v).ok_or_else(|| {
                            PipelineError::User(format!(
                                "--kerf-join {v}: expected miter, round or bevel"
                            ))
                        })?;
                }
                "--kerf-limit" => {
                    let v = value()?;
                    req.kerf_options.miter_limit = v
                        .trim()
                        .parse::<f64>()
                        .ok()
                        .filter(|limit| limit.is_finite() && *limit >= 1.0)
                        .ok_or_else(|| {
                            PipelineError::User(format!(
                                "--kerf-limit {v}: expected a number of at least 1"
                            ))
                        })?;
                }
                "--tile-sheet" => {
                    let (w, h) = pipeline::parse_sheet_size(value()?)?;
                    // Reuse the block if `--overlap`/`--tile-prefix` already made one,
                    // so flags stay order-independent.
                    let overlap = req.overlap;
                    let marks = req.tile_marks;
                    let scope = req.tile_scope;
                    let tiling = req.tiling.get_or_insert_with(|| Tiling {
                        sheet_w: w,
                        sheet_h: h,
                        overlap,
                        prefix: String::new(),
                        marks,
                        scope,
                    });
                    tiling.sheet_w = w;
                    tiling.sheet_h = h;
                    tiling.overlap = overlap;
                    tiling.scope = scope;
                }
                "--tile-marks" => {
                    req.tile_marks = true;
                    if let Some(t) = req.tiling.as_mut() {
                        t.marks = true;
                    }
                    advance = 1;
                }
                "--tile-bounds" => {
                    let scope = stencilcraft_tiling::TileScope::parse(value()?)
                        .map_err(|e| PipelineError::User(e.to_string()))?;
                    req.tile_scope = scope;
                    if let Some(t) = req.tiling.as_mut() {
                        t.scope = scope;
                    }
                }
                "--preview" => {
                    req.preview = true;
                    advance = 1;
                }
                "--overlap" => {
                    let v = value()?;
                    req.overlap = v
                        .trim()
                        .parse()
                        .map_err(|_| PipelineError::User(format!("--overlap {v}: expected mm")))?;
                    if let Some(t) = req.tiling.as_mut() {
                        t.overlap = req.overlap;
                    }
                }
                "--tile-prefix" => req.tile_prefix = Some(value()?.to_string()),
                "--feed" => {
                    let v = value()?;
                    req.gcode.feed_mm_per_min = v.trim().parse().map_err(|_| {
                        PipelineError::User(format!("--feed {v}: expected mm per minute"))
                    })?;
                }
                "--power" => {
                    let v = value()?;
                    req.gcode.power = parse_count("--power", v)?;
                }
                "--engrave-power" => {
                    let v = value()?;
                    req.gcode.engrave_power = Some(parse_count("--engrave-power", v)?);
                }
                "--passes" => {
                    let v = value()?;
                    req.gcode.passes = parse_count("--passes", v)?;
                }
                "--ramp" => {
                    req.gcode.ramp_power = true;
                    advance = 1;
                }
                "--laser-mode" => {
                    let v = value()?;
                    req.gcode.mode = stencilcraft_gcode::LaserMode::parse(v).ok_or_else(|| {
                        PipelineError::User(format!(
                            "--laser-mode {v}: expected dynamic or constant"
                        ))
                    })?;
                }
                "--export" => req.export = Some(value()?.to_string()),
                "--dpi" => {
                    let v = value()?;
                    req.dpi = v.trim().parse().map_err(|_| {
                        PipelineError::User(format!("--dpi {v}: expected pixels per inch"))
                    })?;
                }
                "-h" | "--help" => {
                    println!("usage: stencilcraft-cli run --in FILE [flags] --export OUT");
                    println!(
                        "flags: --apply-kerf MM --kerf-join miter|round|bevel --kerf-limit N --tile-sheet WxH --overlap MM --tile-prefix PREFIX --tile-marks --tile-bounds page|artwork"
                    );
                    println!(
                        "       --command JSON (repeatable; an engine command such as shapes.replicate-fill, run before kerf)"
                    );
                    println!(
                        "       --feed MM_PER_MIN --power S --engrave-power S --passes N --ramp --laser-mode dynamic|constant"
                    );
                    println!("       --dpi N (PNG/JPEG exports; 300, 600, 1200 …)");
                    println!(
                        "       --preview (print the parsed per-operation G-code summary; .gcode only)"
                    );
                    std::process::exit(0);
                }
                "--" => {
                    // Remaining tokens are positional: not expected for run.
                    if i + 1 < args.len() {
                        return Err(PipelineError::User(format!(
                            "unexpected positional argument: {}",
                            args[i + 1]
                        )));
                    }
                    break;
                }
                other => {
                    return Err(PipelineError::User(format!(
                        "run: unknown flag {other} (see `stencilcraft-cli help`)"
                    )));
                }
            }
            i += advance;
        }
        if req.input.is_none() {
            return Err(PipelineError::User(
                "run: --in FILE is required".to_string(),
            ));
        }
        if req.export.is_none() {
            return Err(PipelineError::User(
                "run: --export OUT is required".to_string(),
            ));
        }
        if req.preview {
            if req.tiling.is_some() {
                return Err(PipelineError::User(
                    "--preview applies to a single .gcode export, not a tiled export".to_string(),
                ));
            }
            let (kind, _) =
                pipeline::ExportKind::from_filename(req.export.as_deref().unwrap_or_default());
            if !matches!(kind, pipeline::ExportKind::Gcode) {
                return Err(PipelineError::User(
                    "--preview applies to a single .gcode export".to_string(),
                ));
            }
        }
        if let Some(t) = req.tiling.as_mut() {
            // An explicit `--tile-prefix` wins; otherwise tile names hang off the
            // export path, which is what a bare `--tile-sheet` run expects.
            t.prefix = match req.tile_prefix.clone() {
                Some(prefix) => prefix,
                None => req.export.clone().unwrap_or_else(|| "tile".to_string()),
            };
            t.marks |= req.tile_marks;
        }
        Ok(req)
    }
}

/// Parses a small non-negative integer flag, naming it in the error.
fn parse_count(flag: &str, value: &str) -> Result<u32, PipelineError> {
    value
        .trim()
        .parse()
        .map_err(|_| PipelineError::User(format!("{flag} {value}: expected a whole number")))
}

/// Executes a parsed request: returns the process message or a printable error.
pub fn execute(req: RunRequest) -> Result<(), String> {
    let input = req.input.clone().unwrap_or_default();
    let export = req.export.clone().unwrap_or_default();
    let mut engine = stencilcraft_engine::Engine::new(crate::load_document(&input)?);
    for command in req.commands {
        let effect = engine.run(command).map_err(|e| format!("--command: {e}"))?;
        println!("{}", serde_json::to_string(&effect).unwrap_or_default());
    }
    let export_options = pipeline::ExportOptions {
        gcode: req.gcode,
        dpi: req.dpi,
        preview: req.preview,
    };
    let output = pipeline::run_pipeline(
        &engine.doc,
        req.kerf_mm,
        &req.kerf_options,
        req.tiling.as_ref(),
        &export,
        &export_options,
    )
    .map_err(|e| e.to_string())?;
    for r in output.lines {
        println!("{r}");
    }
    for warning in output.warnings {
        eprintln!("warning: {}", pipeline::sanitize_line(&warning));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn requires_input_and_export() {
        assert!(RunRequest::parse(&args(&["run", "--in", "a.stencilcraft"])).is_err());
        assert!(RunRequest::parse(&args(&["--export", "out.svg"])).is_err());
        let ok =
            RunRequest::parse(&args(&["--in", "a.stencilcraft", "--export", "out.svg"])).unwrap();
        assert_eq!(ok.input.as_deref(), Some("a.stencilcraft"));
    }

    #[test]
    fn engine_commands_parse_and_bad_ones_are_named() {
        let ok = RunRequest::parse(&args(&[
            "--in",
            "a",
            "--command",
            r#"{"command":"path.simplify","params":{"ids":[1],"tolerance_mm":0.1}}"#,
            "--export",
            "b.svg",
        ]))
        .unwrap();
        assert_eq!(ok.commands.len(), 1);
        let bad = RunRequest::parse(&args(&["--in", "a", "--command", "{", "--export", "b"]));
        assert!(matches!(bad, Err(PipelineError::User(ref m)) if m.contains("--command")));
    }

    #[test]
    fn unknown_flag_rejected_calmly() {
        let r = RunRequest::parse(&args(&["--in", "a", "--export", "b", "--what"]));
        assert!(matches!(r, Err(PipelineError::User(ref m)) if m.contains("--what")));
    }

    #[test]
    fn tile_marks_is_a_standalone_flag() {
        let ok = RunRequest::parse(&args(&[
            "--in",
            "a.stencilcraft",
            "--tile-sheet",
            "400x600",
            "--tile-marks",
            "--export",
            "tiles/out",
        ]))
        .unwrap();
        assert!(ok.tiling.expect("tiling present").marks);
        let plain = RunRequest::parse(&args(&[
            "--in",
            "a.stencilcraft",
            "--tile-sheet",
            "400x600",
            "--export",
            "tiles/out",
        ]))
        .unwrap();
        assert!(!plain.tiling.expect("tiling present").marks);
    }

    #[test]
    fn gcode_profile_flags_parse() {
        let ok = RunRequest::parse(&args(&[
            "--in",
            "a.stencilcraft",
            "--export",
            "out.gcode",
            "--feed",
            "1200",
            "--power",
            "800",
            "--engrave-power",
            "150",
            "--passes",
            "3",
            "--ramp",
            "--laser-mode",
            "constant",
        ]))
        .unwrap();
        assert_eq!(ok.gcode.feed_mm_per_min, 1200.0);
        assert_eq!(ok.gcode.power, 800);
        assert_eq!(ok.gcode.engrave_power, Some(150));
        assert_eq!(ok.gcode.passes, 3);
        assert!(ok.gcode.ramp_power);
        assert_eq!(ok.gcode.mode, stencilcraft_gcode::LaserMode::Constant);
        // Defaults otherwise: a bare run keeps the documented profile.
        let plain = RunRequest::parse(&args(&["--in", "a", "--export", "b.gcode"])).unwrap();
        assert_eq!(plain.gcode, GcodeSettings::default());
    }

    #[test]
    fn bad_gcode_profile_flags_are_named() {
        for flags in [
            vec!["--passes", "many"],
            vec!["--power", "-5"],
            vec!["--laser-mode", "blinky"],
            vec!["--feed", "fast"],
        ] {
            let mut argv = args(&["--in", "a", "--export", "b.gcode"]);
            argv.extend(flags.iter().map(|s| s.to_string()));
            let err = match RunRequest::parse(&argv) {
                Ok(_) => panic!("accepted {flags:?}"),
                Err(err) => err.to_string(),
            };
            assert!(err.contains(flags[0]), "{flags:?} -> {err}");
        }
    }

    #[test]
    fn kerf_join_limit_and_commands_parse() {
        let ok = RunRequest::parse(&args(&[
            "--in",
            "a",
            "--export",
            "b.svg",
            "--kerf-join",
            "round",
            "--kerf-limit",
            "2.5",
            "--command",
            r#"{"command":"shapes.rotate-copies","params":{"ids":[1],"count":6}}"#,
        ]))
        .unwrap();
        assert_eq!(ok.kerf_options.join, stencilcraft_kerf::JoinStyle::Round);
        assert_eq!(ok.kerf_options.miter_limit, 2.5);
        assert_eq!(
            ok.commands,
            vec![stencilcraft_engine::Command::ShapesRotateCopies {
                ids: vec![1],
                count: 6,
                half_turn: false,
            }]
        );
        let plain = RunRequest::parse(&args(&["--in", "a", "--export", "b"])).unwrap();
        assert_eq!(
            plain.kerf_options,
            stencilcraft_kerf::OffsetOptions::default()
        );
        for flags in [
            vec!["--kerf-join", "spiky"],
            vec!["--kerf-limit", "0.5"],
            vec!["--kerf-limit", "NaN"],
            vec!["--command", "{\"command\":\"shapes.nope\"}"],
        ] {
            let mut argv = args(&["--in", "a", "--export", "b"]);
            argv.extend(flags.iter().map(|s| s.to_string()));
            assert!(RunRequest::parse(&argv).is_err(), "{flags:?}");
        }
    }

    #[test]
    fn tile_prefix_wins_over_export_path_in_any_order() {
        for prefix_first in [true, false] {
            let flags = if prefix_first {
                args(&[
                    "--in",
                    "a.stencilcraft",
                    "--tile-prefix",
                    "sheets/poster",
                    "--tile-sheet",
                    "400x600",
                    "--export",
                    "out/ignored",
                ])
            } else {
                args(&[
                    "--in",
                    "a.stencilcraft",
                    "--tile-sheet",
                    "400x600",
                    "--export",
                    "out/ignored",
                    "--tile-prefix",
                    "sheets/poster",
                ])
            };
            let ok = RunRequest::parse(&flags).unwrap();
            let tiling = ok.tiling.expect("tiling present");
            assert_eq!(
                tiling.prefix, "sheets/poster",
                "prefix first: {prefix_first}"
            );
            assert_eq!(ok.export.as_deref(), Some("out/ignored"));
        }
    }

    #[test]
    fn tiling_flows_from_flags() {
        let ok = RunRequest::parse(&args(&[
            "--in",
            "a.stencilcraft",
            "--export",
            "tiles/out",
            "--tile-sheet",
            "400x600",
            "--overlap",
            "12.5",
        ]))
        .unwrap();
        let tiling = ok.tiling.expect("tiling present");
        assert_eq!(tiling.sheet_w, 400.0);
        assert_eq!(tiling.sheet_h, 600.0);
        assert_eq!(tiling.overlap, 12.5);
        assert_eq!(tiling.prefix, "tiles/out");
    }

    #[test]
    fn preview_flag_parses_and_requires_gcode() {
        let ok = RunRequest::parse(&args(&[
            "--in",
            "a.stencilcraft",
            "--export",
            "out.gcode",
            "--preview",
        ]))
        .unwrap();
        assert!(ok.preview);
        let plain = RunRequest::parse(&args(&["--in", "a", "--export", "b.gcode"])).unwrap();
        assert!(!plain.preview);
        let bad = RunRequest::parse(&args(&["--in", "a", "--export", "b.svg", "--preview"]));
        assert!(matches!(bad, Err(PipelineError::User(ref m)) if m.contains(".gcode")));
        let tiled = RunRequest::parse(&args(&[
            "--in",
            "a",
            "--export",
            "b.gcode",
            "--tile-sheet",
            "400x600",
            "--preview",
        ]));
        assert!(matches!(tiled, Err(PipelineError::User(ref m)) if m.contains(".gcode")));
    }
}
