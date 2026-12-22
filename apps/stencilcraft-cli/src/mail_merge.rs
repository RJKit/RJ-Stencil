//! `mail-merge`: fill a template document from a CSV file (`text.mail-merge`).

use stencilcraft_engine::text::mail_merge::{MailMerge, csv_text};
use stencilcraft_engine::{Command, Effect, Engine};

pub const USAGE: &str = "usage: stencilcraft-cli mail-merge --in TEMPLATE --csv DATA.csv --out FILE.stencilcraft [--columns N] [--gap MM]\n      One filled copy of the template per CSV data row, in a grid. A placeholder is\n      {column name} in live text; {{ and }} are literal braces. --columns is the copies\n      per grid row (default: as many as fit across the board), --gap the space between\n      copies in mm (default 5).";

fn value<'a>(args: &'a [String], i: usize, flag: &str) -> Result<&'a str, String> {
    args.get(i + 1)
        .map(String::as_str)
        .ok_or_else(|| format!("mail-merge: {flag} needs a value"))
}

pub fn command(args: &[String]) -> Result<(), String> {
    let (mut input, mut csv, mut output) = (None, None, None);
    let mut columns: Option<u32> = None;
    let mut gap_mm: Option<f64> = None;
    let mut i = 0;
    while i < args.len() {
        let arg = args.get(i).map(String::as_str).unwrap_or("");
        match arg {
            "--in" => input = Some(value(args, i, arg)?.to_string()),
            "--csv" => csv = Some(value(args, i, arg)?.to_string()),
            "--out" => output = Some(value(args, i, arg)?.to_string()),
            "--columns" => {
                let v = value(args, i, arg)?;
                columns = Some(
                    v.trim()
                        .parse()
                        .map_err(|_| format!("mail-merge: --columns {v}: expected a count"))?,
                );
            }
            "--gap" => {
                let v = value(args, i, arg)?;
                gap_mm = Some(
                    v.trim()
                        .parse()
                        .map_err(|_| format!("mail-merge: --gap {v}: expected millimetres"))?,
                );
            }
            "-h" | "--help" => {
                println!("{USAGE}");
                return Ok(());
            }
            other => return Err(format!("mail-merge: unknown argument {other}")),
        }
        i += 2;
    }
    let input = input.ok_or("mail-merge: --in TEMPLATE is required")?;
    let csv = csv.ok_or("mail-merge: --csv DATA.csv is required")?;
    let output = output.ok_or("mail-merge: --out FILE.stencilcraft is required")?;

    let mut engine = Engine::new(crate::load_document(&input)?);
    let bytes = std::fs::read(&csv).map_err(|e| format!("{csv}: could not read: {e}"))?;
    let text = csv_text(&bytes).map_err(|e| format!("{csv}: {e}"))?;
    let mut params = serde_json::json!({ "csv": text });
    if let Some(columns) = columns {
        params["columns"] = columns.into();
    }
    if let Some(gap_mm) = gap_mm {
        params["gap_mm"] = gap_mm.into();
    }
    let merge: MailMerge = serde_json::from_value(params).map_err(|e| e.to_string())?;
    let report = match engine
        .run(Command::TextMailMerge(merge))
        .map_err(|e| e.to_string())?
    {
        Effect::MailMerged(report) => report,
        other => return Err(format!("mail-merge: unexpected result {other:?}")),
    };
    stencilcraft_doc::save_to(&engine.doc, &output).map_err(|e| e.to_string())?;
    println!(
        "merged {} rows into {} shapes, {} to a row: {output}",
        report.rows,
        report.ids.len(),
        report.columns
    );
    if !report.unmatched_placeholders.is_empty() {
        println!(
            "placeholders with no column: {}",
            report.unmatched_placeholders.join(", ")
        );
    }
    if !report.unused_columns.is_empty() {
        println!("columns not used: {}", report.unused_columns.join(", "));
    }
    Ok(())
}
