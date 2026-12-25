//! `stencilcraft-cli`: the headless driver and agent surface.
//!
//! Subcommands:
//! - `run --in FILE [--apply-kerf MM] [--tile-sheet WxH] [--overlap MM] --export OUT[.svg|.svgz|.dxf|.gcode]`
//! - `tile-preview --in FILE --sheet WxH --out PAGE.svg` — every sheet on one page
//! - `import-svg --in FILE.svg|svgz --out FILE.stencilcraft` — import SVG into the native document format
//! - `import --in FILE --out DOC` — SVG/DXF/CDR/CMX/HP-GL/PDF/EPS/AI vectors or a raster image to place
//!   (`.studio` / `.studio3` Silhouette Studio documents are read by `crates/studio`)
//! - `trace --in IMAGE|DOC --out DOC [options]` — trace a placed image into cut contours
//! - `mail-merge --in TEMPLATE --csv DATA.csv --out DOC [--columns N] [--gap MM]` — one filled
//!   copy of the template per CSV row (`{column}` placeholders in live text)
//! - `mcp [--control PORT]` — MCP and legacy JSON-lines control on stdio (see docs/mcp.md);
//!   with `--control`, requests are relayed to the running desktop app
//! - `make-starter --out FILE` — write the canonical starter document
//! - `cut --in FILE [--model ID] [--media …] [--bbox] [--out FILE] [--device DEV]` — machine cut prep
//! - `machines [--json]` — the cutter catalog; `devices [--status]` — USB cutters (feature `usb`)
//! - `help`

mod cut;
mod import;
mod mail_merge;
mod mcp_proxy;
mod pipeline;
mod run;
mod tile_preview;
mod trace;

use run::RunRequest;

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("run") => {
            let req = RunRequest::parse(&args[1..]).map_err(|e| e.to_string())?;
            run::execute(req)
        }
        Some("tile-preview") => tile_preview::execute(&args[1..]),
        Some("import-svg") => import_svg_command(&args[1..]),
        // .studio/.studio3 go through the Silhouette reader; everything else through crates/import.
        Some("import")
            if args.iter().any(|a| {
                std::path::Path::new(a)
                    .extension()
                    .and_then(std::ffi::OsStr::to_str)
                    .and_then(craft_file_formats::from_extension)
                    == Some(craft_file_formats::Format::Studio)
            }) =>
        {
            import_svg_command(&args[1..])
        }
        Some("import") => import::import_command(&args[1..]),
        Some("trace") => import::trace_command(&args[1..]),
        Some("mail-merge") => mail_merge::command(&args[1..]),
        Some("trace-image") => trace_image_command(&args[1..]),
        Some("print-cut") => print_cut_command(&args[1..]),
        Some("mcp") => mcp_command(&args[1..]),
        Some("machines") => cut::machines_command(&args[1..]),
        Some("devices") => cut::devices_command(&args[1..]),
        Some("cut") => {
            cut::execute(&args[1..])?;
            Ok(())
        }
        Some("make-starter") => {
            let out = args
                .iter()
                .position(|a| a == "--out")
                .and_then(|i| args.get(i + 1))
                .ok_or("make-starter needs --out FILE")?;
            stencilcraft_doc::save_to(&stencilcraft_testkit::starter(), out)
                .map_err(|e| e.to_string())
        }
        Some("-V" | "--version" | "version") => {
            println!("stencilcraft-cli {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        None | Some("-h" | "--help" | "help") => {
            print_help();
            Ok(())
        }
        Some(other) => Err(format!(
            "unknown command: {other} (try `stencilcraft-cli help`)"
        )),
    }
}

/// `mcp --automation-read-root DIR --automation-write-root DIR`: headless session, confined to
/// those folders. `mcp --control PORT`: relay to the desktop window instead.
fn mcp_command(args: &[String]) -> Result<(), String> {
    let mut port: Option<u16> = None;
    let mut read_root: Option<std::path::PathBuf> = None;
    let mut write_root: Option<std::path::PathBuf> = None;
    let mut auth = craft_automation::args::ControlOptions::default();
    let mut i = 0;
    while i < args.len() {
        match args.get(i).map(String::as_str).unwrap_or("") {
            flag if flag.starts_with("--control-token") => {
                let mut rest = args[i + 1..].iter().cloned();
                let before = rest.len();
                if !auth
                    .take_flag(flag, &mut rest)
                    .map_err(|e| format!("mcp: {e}"))?
                {
                    return Err(format!("mcp: unknown argument {flag}"));
                }
                // `--flag value` consumed the next argument; `--flag=value` did not.
                i += before - rest.len();
            }
            "--control" => {
                i += 1;
                let value = args.get(i).ok_or("mcp: --control needs a port")?;
                port = Some(
                    value
                        .trim()
                        .parse()
                        .map_err(|_| format!("mcp: --control {value}: expected a port"))?,
                );
            }
            flag @ ("--automation-read-root" | "--automation-write-root") => {
                i += 1;
                let value = args
                    .get(i)
                    .ok_or_else(|| format!("mcp: {flag} needs a folder"))?;
                let slot = if flag == "--automation-read-root" {
                    &mut read_root
                } else {
                    &mut write_root
                };
                if slot.replace(value.into()).is_some() {
                    return Err(format!("mcp: {flag} given twice"));
                }
            }
            "-h" | "--help" => {
                println!(
                    "usage: stencilcraft-cli mcp --automation-read-root DIR --automation-write-root DIR\n       stencilcraft-cli mcp --control PORT [--control-token TOKEN | --control-token-file PATH]"
                );
                println!(
                    "      Without --control the server owns a headless session and only reads\n      files below the read root and writes files below the write root."
                );
                println!(
                    "      With --control PORT every request is relayed to the running app's\n      control socket, so agents drive the document that is open in the window."
                );
                println!(
                    "      Pass the app's control token (printed at start when generated, or the\n      supplied token / token file) here, or through STENCILCRAFT_CONTROL_TOKEN\n      or STENCILCRAFT_CONTROL_TOKEN_FILE."
                );
                return Ok(());
            }
            other => return Err(format!("mcp: unknown argument {other}")),
        }
        i += 1;
    }
    match port {
        Some(_) if read_root.is_some() || write_root.is_some() => {
            Err("mcp: --control takes no automation roots: the desktop app is not confined".into())
        }
        Some(port) => {
            let names = craft_automation::args::EnvNames::for_app("STENCILCRAFT");
            let auth = craft_automation::args::ControlOptions::resolve_tokens(auth, &names)
                .map_err(|e| format!("mcp: {e}"))?;
            let token = craft_automation::security::client_token(
                auth.token.as_deref(),
                auth.token_file.as_deref(),
                &craft_automation::args::FlagNames::default(),
                &names,
            )
            .map_err(|e| format!("mcp: {e}"))?;
            mcp_proxy::run(port, &token)
        }
        None => {
            let (Some(read), Some(write)) = (read_root, write_root) else {
                return Err(
                    "mcp: --automation-read-root DIR and --automation-write-root DIR are required: \
                     the agent session only touches files below them"
                        .into(),
                );
            };
            let roots =
                stencilcraft_mcp::Roots::new(&read, &write).map_err(|e| format!("mcp: {e}"))?;
            mcp_loop(roots)
        }
    }
}

fn mcp_loop(roots: stencilcraft_mcp::Roots) -> Result<(), String> {
    use std::io::Write as _;
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let mut session = stencilcraft_mcp::Session::default().with_roots(roots);
    let mut input = stdin.lock();
    while let Some(line) = read_mcp_line(&mut input, &mut out)? {
        match session.handle_stdio_line(&line) {
            Ok(None) => continue,
            Ok(Some(response)) => {
                writeln!(out, "{response}").map_err(|e| format!("mcp: write: {e}"))?;
                out.flush().map_err(|e| format!("mcp: flush: {e}"))?;
            }
            Err(e) => return Err(format!("mcp: {e}")),
        }
    }
    Ok(())
}

fn read_mcp_line(
    input: &mut impl std::io::BufRead,
    out: &mut impl std::io::Write,
) -> Result<Option<String>, String> {
    loop {
        let bytes = match craft_jsonrpc::read_line(
            input,
            craft_jsonrpc::Limits::default().max_message_bytes,
        ) {
            Ok(Some(bytes)) => bytes,
            Ok(None) => return Ok(None),
            Err(craft_jsonrpc::LineError::TooLong) => {
                writeln!(
                    out,
                    "{}",
                    craft_jsonrpc::error_response(
                        serde_json::Value::Null,
                        craft_jsonrpc::RpcError::new(-32600, "Invalid Request")
                    )
                )
                .map_err(|e| format!("mcp: write: {e}"))?;
                out.flush().map_err(|e| format!("mcp: flush: {e}"))?;
                return Ok(None);
            }
            Err(e) => return Err(format!("mcp: read: {e}")),
        };
        match String::from_utf8(bytes) {
            Ok(line) => return Ok(Some(line)),
            Err(_) => {
                writeln!(out, "{}", craft_jsonrpc::parse_error_response())
                    .map_err(|e| format!("mcp: write: {e}"))?;
                out.flush().map_err(|e| format!("mcp: flush: {e}"))?;
                continue;
            }
        }
    }
}

fn import_svg_command(args: &[String]) -> Result<(), String> {
    let mut input = None;
    let mut output = None;
    let mut i = 0;
    while i < args.len() {
        let arg = args.get(i).map(String::as_str).unwrap_or("");
        match arg {
            "--in" => {
                i += 1;
                input = args.get(i).cloned();
            }
            "--out" => {
                i += 1;
                output = args.get(i).cloned();
            }
            "-h" | "--help" => {
                println!(
                    "usage: stencilcraft-cli import-svg --in FILE.svg|FILE.svgz --out FILE.stencilcraft"
                );
                return Ok(());
            }
            other => return Err(format!("import-svg: unknown argument {other}")),
        }
        i += 1;
    }
    let input = input.ok_or("import-svg: --in FILE.svg or FILE.svgz is required")?;
    let output = output.ok_or("import-svg: --out FILE.stencilcraft is required")?;
    let bytes = std::fs::read(&input).map_err(|e| format!("{input}: could not read: {e}"))?;
    let is_svg = matches!(
        craft_file_formats::detect(&input, &bytes),
        Some(craft_file_formats::Format::Svg | craft_file_formats::Format::Svgz)
    );
    let doc = if is_svg {
        stencilcraft_import::import_bytes(
            &bytes,
            &input,
            &stencilcraft_import::ImportOptions::default(),
        )
        .map_err(|e| e.to_string())?
    } else {
        load_document(&input)?
    };
    stencilcraft_doc::save_to(&doc, &output).map_err(|e| e.to_string())?;
    println!(
        "imported {} shapes on {} layers ({} × {} mm): {output}",
        doc.shape_count(),
        doc.layers.len(),
        doc.board.width_mm,
        doc.board.height_mm
    );
    Ok(())
}

/// Opens a native document, or imports a Silhouette Studio `.studio` / `.studio3`
/// document (warnings about skipped records go to stderr).
pub(crate) fn load_document(path: &str) -> Result<stencilcraft_doc::Document, String> {
    match stencilcraft_studio::import_path(path)? {
        Some(imported) => {
            for warning in &imported.warnings {
                eprintln!("{path}: {warning}");
            }
            Ok(imported.doc)
        }
        None => stencilcraft_doc::load_from(path).map_err(|e| e.to_string()),
    }
}

fn trace_image_command(args: &[String]) -> Result<(), String> {
    let mut input = None;
    let mut output = None;
    let mut threshold = trace::TraceOptions::default().threshold;
    let mut i = 0;
    while i < args.len() {
        let arg = args.get(i).map(String::as_str).unwrap_or("");
        match arg {
            "--in" => {
                i += 1;
                input = args.get(i).cloned();
            }
            "--out" => {
                i += 1;
                output = args.get(i).cloned();
            }
            "--threshold" => {
                i += 1;
                let value = args.get(i).ok_or("trace-image: --threshold needs 0..255")?;
                threshold = value
                    .parse::<u8>()
                    .map_err(|_| "trace-image: --threshold must be an integer from 0 to 255")?;
            }
            "-h" | "--help" => {
                println!(
                    "usage: stencilcraft-cli trace-image --in IMAGE.png|IMAGE.jpg --out FILE.stencilcraft [--threshold 0..255]"
                );
                println!(
                    "Dark threshold silhouette; output uses 96 dpi as the physical pixel scale."
                );
                return Ok(());
            }
            other => return Err(format!("trace-image: unknown argument {other}")),
        }
        i += 1;
    }
    let input = input.ok_or("trace-image: --in IMAGE is required")?;
    let output = output.ok_or("trace-image: --out FILE.stencilcraft is required")?;
    let doc = trace::trace_file(&input, trace::TraceOptions { threshold })?;
    stencilcraft_doc::save_to(&doc, &output).map_err(|error| error.to_string())?;
    println!(
        "traced {} closed cut contours ({} × {} mm): {output}",
        doc.shape_count(),
        doc.board.width_mm,
        doc.board.height_mm
    );
    Ok(())
}

fn print_cut_command(args: &[String]) -> Result<(), String> {
    let mut input = None;
    let mut output = None;
    let mut i = 0;
    while i < args.len() {
        match args.get(i).map(String::as_str).unwrap_or("") {
            "--in" => {
                i += 1;
                input = args.get(i).cloned();
            }
            "--out" => {
                i += 1;
                output = args.get(i).cloned();
            }
            "-h" | "--help" => {
                println!(
                    "usage: stencilcraft-cli print-cut --in FILE.stencilcraft --out SHEET.svg"
                );
                println!(
                    "Print the generated sheet at 100% / actual size, disable fit-to-page, and load it in the same orientation for manual visual alignment. Machine sensor reading is not implemented."
                );
                return Ok(());
            }
            other => return Err(format!("print-cut: unknown argument {other}")),
        }
        i += 1;
    }
    let input = input.ok_or("print-cut: --in FILE.stencilcraft is required")?;
    let output = output.ok_or("print-cut: --out SHEET.svg is required")?;
    let doc = load_document(&input)?;
    let svg = stencilcraft_svg::export_print_and_cut(&doc).map_err(|error| error.to_string())?;
    std::fs::write(&output, svg).map_err(|error| format!("{output}: {error}"))?;
    println!("wrote printable registration sheet: {output}");
    Ok(())
}

fn print_help() {
    println!("stencilcraft-cli — StencilCraft headless tools");
    println!();
    println!("  run --in FILE [--apply-kerf MM] [--tile-sheet WxH] [--overlap MM]");
    println!(
        "      [--tile-prefix PREFIX] [--tile-marks] [--tile-bounds page|artwork] --export OUT"
    );
    println!(
        "      Export is .svg, .svgz, .dxf, .gcode, .pdf, .png or .jpg (--dpi N, default 300);"
    );
    println!("      with --tile-sheet the tiles go");
    println!("      to PREFIX-00.svg … (tiles export as SVG, open in the app to inspect).");
    println!("      --tile-marks stamps registration brackets and overlap guides on each sheet.");
    println!("      G-code profile: --feed MM_PER_MIN --power S --engrave-power S");
    println!("      --passes N --ramp --laser-mode dynamic|constant.");
    println!("      --preview prints a per-operation summary of a .gcode export.");
    println!("  tile-preview --in FILE --sheet WxH --out PAGE.svg");
    println!("      [--overlap MM] [--columns N] [--scale N] [--marks] [--bounds page|artwork]");
    println!("      Every sheet of the tiling on one framed page, for inspection before cutting.");
    println!("  import-svg --in FILE.svg|FILE.svgz --out FILE.stencilcraft");
    println!("  import --in FILE --out FILE.stencilcraft [--fit-page ...] [--dpi N]");
    println!("      Any --in FILE also opens Silhouette Studio .studio/.studio3 documents.");
    println!("      Import common SVG shapes/groups/transforms into the native format.");
    println!(
        "{}",
        import::IMPORT_USAGE.replace("usage: stencilcraft-cli ", "  ")
    );
    println!(
        "{}",
        import::TRACE_USAGE.replace("usage: stencilcraft-cli ", "  ")
    );
    println!("  trace-image --in IMAGE.png|IMAGE.jpg --out FILE.stencilcraft [--threshold 0..255]");
    println!("      Trace dark raster silhouettes into closed cut contours at 96 dpi.");
    println!("  print-cut --in FILE.stencilcraft --out SHEET.svg");
    println!(
        "      Export artwork and three registration marks for a manually aligned print/cut workflow."
    );
    println!(
        "{}",
        mail_merge::USAGE.replace("usage: stencilcraft-cli ", "  ")
    );
    println!("  mcp --automation-read-root DIR --automation-write-root DIR");
    println!("  mcp --control PORT [--control-token TOKEN | --control-token-file PATH]");
    println!("      MCP and legacy JSON-lines control on stdio (docs/mcp.md).");
    println!("      With --control, requests drive the document open in the desktop app.");
    println!("  cut --in FILE [--model ID] [--media …] [--bbox] [--out FILE] [--device DEV]");
    println!("      Encode for a cutter (Silhouette/Graphtec GP-GL, HP-GL, DMPL); dry-run");
    println!("      transcript by default, limits enforced per model. --device sends for real.");
    println!("  machines [--json]");
    println!("      List every catalogued cutter with its documented limits.");
    println!("  devices [--status]");
    println!("      Enumerate USB cutters (build with --features usb); --status queries them.");
    println!("  make-starter --out FILE");
    println!("  help");
}
