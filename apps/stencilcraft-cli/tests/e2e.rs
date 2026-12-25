//! End-to-end tests: drive the built `stencilcraft-cli` binary the way a user
//! does, against the committed `examples/` documents. Everything here must
//! exit cleanly — a failing operation reports an error, never a panic.

// Test-only file: helpers may fail loudly like tests do (clippy.toml allows
// unwrap/expect in tests; the lint needs the attribute escape here because
// helpers are not #[test] annotated). This file never ships.
#![allow(clippy::expect_used, clippy::unwrap_used, clippy::ok_expect)]

use std::io::{BufRead, Write};
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use craft_raster_codecs::common::{Pixel, Pixels, encode_for_path, encode_png};

fn bin() -> Command {
    Command::new(env!("CARGO_BIN_EXE_stencilcraft-cli"))
}

/// `stencilcraft-cli mcp` confined to `dir`, which the agent entry point requires.
fn mcp_in(dir: &std::path::Path) -> Command {
    let mut command = bin();
    command
        .arg("mcp")
        .arg("--automation-read-root")
        .arg(dir)
        .arg("--automation-write-root")
        .arg(dir);
    command
}

fn ws_root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .ok()
        .expect("workspace root exists")
}

fn example(name: &str) -> String {
    ws_root()
        .join("examples")
        .join(name)
        .to_string_lossy()
        .into_owned()
}

fn fresh_out_dir() -> PathBuf {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let dir = std::env::temp_dir().join("stencilcraft-e2e").join(format!(
        "{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&dir).ok().expect("create temp dir");
    dir
}

fn expect_exit0(out: &Output, stdout: &str) {
    assert!(
        out.status.success(),
        "exit {:?}\nstdout: {stdout}\nstderr: {}",
        out.status.code(),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn expect_exit1(out: &Output, label: &str) {
    assert!(!out.status.success(), "{label}: expected a non-zero exit");
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        !all.to_ascii_lowercase().contains("panic"),
        "{label}: rejected with a panic: {all}"
    );
}

#[test]
fn version_flags_report_package_version() {
    for flag in ["--version", "-V", "version"] {
        let mut cmd = bin();
        cmd.arg(flag);
        let out = cmd.output().ok().expect("child spawns");
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        expect_exit0(&out, &stdout);
        assert_eq!(
            stdout.trim(),
            format!("stencilcraft-cli {}", env!("CARGO_PKG_VERSION")),
            "flag {flag}"
        );
    }
}

#[test]
fn run_exports_svg_from_the_starter_example() {
    let dir = fresh_out_dir();
    let target = dir.join("starter-out.svg");
    let mut cmd = bin();
    cmd.args([
        "run",
        "--in",
        &example("starter.stencilcraft"),
        "--export",
        &target.to_string_lossy(),
    ]);
    let out = cmd.output().ok().expect("child spawns");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    expect_exit0(&out, &stdout);
    let svg = std::fs::read_to_string(&target).ok().expect("svg written");
    assert!(svg.contains("<svg"), "svg root present: {svg:.120}");
    assert!(svg.contains("path"), "cut paths exported");
    assert!(svg.len() > 50, "nontrivial document: len {}", svg.len());
}

#[test]
fn run_kerf_example_reports_applied_kerf() {
    let dir = fresh_out_dir();
    let target = dir.join("frame-out.svg");
    let mut cmd = bin();
    cmd.args([
        "run",
        "--in",
        &example("stencil-frame.stencilcraft"),
        "--export",
        &target.to_string_lossy(),
    ]);
    let out = cmd.output().ok().expect("child spawns");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    expect_exit0(&out, &stdout);
    assert!(stdout.contains("0.200 mm"), "kerf reported: {stdout}");
    assert!(target.is_file(), "svg written");
}

#[test]
fn run_commands_replicate_before_a_round_join_kerf() {
    let dir = fresh_out_dir();
    let plain = dir.join("plain.svg");
    let target = dir.join("replicated.svg");
    let run = |out: &PathBuf, extra: &[&str]| {
        let mut cmd = bin();
        cmd.args(["run", "--in", &example("starter.stencilcraft")]);
        cmd.args(extra);
        cmd.args(["--export", &out.to_string_lossy()]);
        let out = cmd.output().ok().expect("child spawns");
        expect_exit0(&out, &String::from_utf8_lossy(&out.stdout));
    };
    run(&plain, &[]);
    run(
        &target,
        &[
            "--command",
            r#"{"command":"shapes.rotate-copies","params":{"ids":[1],"count":3}}"#,
            "--apply-kerf",
            "0.4",
            "--kerf-join",
            "round",
            "--kerf-limit",
            "2",
        ],
    );
    let paths = |p: &PathBuf| {
        std::fs::read_to_string(p)
            .expect("svg written")
            .matches("<path")
            .count()
    };
    assert_eq!(paths(&target), paths(&plain) + 2, "two rotated copies");

    let mut bad = bin();
    bad.args([
        "run",
        "--in",
        &example("starter.stencilcraft"),
        "--command",
        r#"{"command":"shapes.rotate-copies","params":{"ids":[1],"count":0}}"#,
        "--export",
        &dir.join("never.svg").to_string_lossy(),
    ]);
    expect_exit1(&bad.output().ok().expect("child spawns"), "count 0");
}

#[test]
fn run_tiles_the_poster_into_sheets() {
    let dir = fresh_out_dir();
    let base = dir.join("poster-tile");
    let mut cmd = bin();
    cmd.args([
        "run",
        "--in",
        &example("poster.stencilcraft"),
        "--tile-sheet",
        "400x600",
        "--overlap",
        "10",
        "--export",
        &base.to_string_lossy(),
    ]);
    let out = cmd.output().ok().expect("child spawns");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    expect_exit0(&out, &stdout);
    assert!(stdout.contains("exported 2 tiles"), "tile count: {stdout}");
    let base_str = base.to_string_lossy().into_owned();
    for suffix in ["-00.svg", "-01.svg"] {
        let p = std::path::PathBuf::from(format!("{base_str}{suffix}"));
        assert!(p.is_file(), "tile file {} exists", p.display());
    }
}

const CONTROL_TOKEN: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

#[test]
fn mcp_control_proxy_relays_to_the_desktop_socket() {
    use craft_automation::security::{AuthStep, ServerHandshake};
    use std::net::TcpListener;

    // Stand in for the desktop app: answer each request line with a JSON-RPC result
    // carrying the same id, and ignore the connection a notification opens.
    let listener = TcpListener::bind("127.0.0.1:0").ok().expect("bind a port");
    let port = listener.local_addr().ok().expect("port").port();
    let server = std::thread::spawn(move || {
        let mut seen: Vec<String> = Vec::new();
        for _ in 0..3 {
            let Ok((stream, _)) = listener.accept() else {
                return seen;
            };
            let mut reader = std::io::BufReader::new(stream.try_clone().expect("clone"));
            let mut out = stream;
            // The app only reads a request once the connection has signed in.
            let mut handshake = ServerHandshake::new();
            let mut line = String::new();
            loop {
                line.clear();
                if reader.read_line(&mut line).is_err() {
                    return seen;
                }
                let (reply, step) = handshake.reply(line.trim(), CONTROL_TOKEN);
                let _ = writeln!(out, "{reply}");
                match step {
                    AuthStep::Authenticated => break,
                    AuthStep::Challenged => {}
                    AuthStep::Rejected => return seen,
                }
            }
            line.clear();
            if reader.read_line(&mut line).is_err() {
                return seen;
            }
            let value: serde_json::Value =
                serde_json::from_str(line.trim()).unwrap_or(serde_json::Value::Null);
            seen.push(line.trim().to_string());
            if let Some(id) = value.get("id") {
                let reply = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "result": { "proxied": true },
                });
                let _ = writeln!(out, "{reply}");
            }
        }
        seen
    });

    let mut child = bin()
        .args(["mcp", "--control", &port.to_string()])
        .env("STENCILCRAFT_CONTROL_TOKEN", CONTROL_TOKEN)
        .env_remove("STENCILCRAFT_CONTROL_TOKEN_FILE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()
        .expect("proxy starts");
    {
        let stdin = child.stdin.as_mut().expect("stdin");
        for line in [
            r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"test","version":"1"}}}"#,
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
            r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#,
        ] {
            writeln!(stdin, "{line}").ok().expect("write request");
        }
    }
    let out = child.wait_with_output().ok().expect("proxy exits");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    expect_exit0(&out, &stdout);
    let replies: Vec<&str> = stdout.lines().filter(|l| !l.trim().is_empty()).collect();
    assert_eq!(replies.len(), 2, "one reply per request: {stdout}");
    assert!(replies[0].contains("\"id\":1"), "{stdout}");
    assert!(replies[0].contains("\"proxied\":true"), "{stdout}");
    assert!(replies[1].contains("\"id\":2"), "{stdout}");
    let seen = server.join().ok().expect("server thread");
    assert_eq!(seen.len(), 3, "all three lines were relayed");
    assert!(seen[1].contains("notifications/initialized"), "{seen:?}");
}

#[test]
fn mcp_control_proxy_needs_a_token() {
    let out = bin()
        .args(["mcp", "--control", "9"])
        .env_remove("STENCILCRAFT_CONTROL_TOKEN")
        .env_remove("STENCILCRAFT_CONTROL_TOKEN_FILE")
        .stdin(Stdio::null())
        .output()
        .ok()
        .expect("runs");
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("--control-token"), "{stderr}");
}

#[test]
fn mcp_control_proxy_sends_nothing_to_an_app_that_does_not_know_the_token() {
    use std::net::TcpListener;
    // A process that took the port without holding the token: it cannot prove the token, so
    // the proxy must not send its proof or the request.
    let listener = TcpListener::bind("127.0.0.1:0").ok().expect("bind a port");
    let port = listener.local_addr().ok().expect("port").port();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().expect("accept");
        let mut reader = std::io::BufReader::new(stream.try_clone().expect("clone"));
        let mut out = stream;
        let mut seen = Vec::new();
        let mut line = String::new();
        while reader
            .read_line(&mut line)
            .ok()
            .filter(|n| *n > 0)
            .is_some()
        {
            seen.push(line.trim().to_string());
            line.clear();
            let wrong = "ab".repeat(32);
            let _ = writeln!(
                out,
                "{}",
                serde_json::json!({"id":1,"ok":true,"result":{"serverNonce":wrong,"serverProof":wrong}})
            );
        }
        seen
    });
    let mut child = bin()
        .args(["mcp", "--control", &port.to_string()])
        .env("STENCILCRAFT_CONTROL_TOKEN", CONTROL_TOKEN)
        .env_remove("STENCILCRAFT_CONTROL_TOKEN_FILE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()
        .expect("proxy starts");
    {
        let stdin = child.stdin.as_mut().expect("stdin");
        writeln!(stdin, r#"{{"jsonrpc":"2.0","id":5,"method":"ping"}}"#)
            .ok()
            .expect("write");
    }
    let out = child.wait_with_output().ok().expect("proxy exits");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(stdout.contains("did not prove"), "{stdout}");
    let seen = server.join().ok().expect("server thread");
    assert_eq!(seen.len(), 1, "only the challenge was sent: {seen:?}");
    assert!(!seen[0].contains(CONTROL_TOKEN), "{seen:?}");
}

#[test]
fn mcp_control_proxy_accepts_token_flags_token_file_and_help() {
    use craft_automation::security::{AuthStep, ServerHandshake};
    use std::net::TcpListener;

    let help = bin()
        .args(["mcp", "--help"])
        .output()
        .ok()
        .expect("help runs");
    let help_out = String::from_utf8_lossy(&help.stdout).into_owned();
    expect_exit0(&help, &help_out);
    assert!(help_out.contains("--control-token-file"), "{help_out}");

    let unknown = bin()
        .args(["mcp", "--control-token-extra", "value"])
        .output()
        .ok()
        .expect("unknown flag runs");
    expect_exit1(&unknown, "unknown --control-token-extra");

    let dir = fresh_out_dir();
    let token_file = dir.join("control.token");
    std::fs::write(&token_file, format!("{CONTROL_TOKEN}\n")).expect("write token file");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&token_file, std::fs::Permissions::from_mode(0o600))
            .expect("chmod 600");
    }

    // Conflicting inline token and token file are refused.
    let conflict = bin()
        .args([
            "mcp",
            "--control",
            "9",
            "--control-token",
            CONTROL_TOKEN,
            "--control-token-file",
            &token_file.to_string_lossy(),
        ])
        .env_remove("STENCILCRAFT_CONTROL_TOKEN")
        .env_remove("STENCILCRAFT_CONTROL_TOKEN_FILE")
        .stdin(Stdio::null())
        .output()
        .ok()
        .expect("conflict runs");
    expect_exit1(&conflict, "conflicting token flags");

    // Verify both `--control-token=TOKEN` and `--control-token-file PATH` relay cleanly.
    let listener = TcpListener::bind("127.0.0.1:0").ok().expect("bind");
    let port = listener.local_addr().ok().expect("port").port();
    let server = std::thread::spawn(move || {
        for _ in 0..2 {
            let (stream, _) = listener.accept().expect("accept");
            let mut reader = std::io::BufReader::new(stream.try_clone().expect("clone"));
            let mut out = stream;
            let mut handshake = ServerHandshake::new();
            let mut line = String::new();
            loop {
                line.clear();
                reader.read_line(&mut line).expect("read auth");
                let (reply, step) = handshake.reply(line.trim(), CONTROL_TOKEN);
                writeln!(out, "{reply}").expect("write auth");
                match step {
                    AuthStep::Authenticated => break,
                    AuthStep::Challenged => {}
                    AuthStep::Rejected => panic!("rejected: {reply}"),
                }
            }
            line.clear();
            reader.read_line(&mut line).expect("read req");
            writeln!(out, r#"{{"jsonrpc":"2.0","id":7,"result":{{"ok":true}}}}"#)
                .expect("write reply");
        }
    });

    for extra_args in [
        vec![format!("--control-token={CONTROL_TOKEN}")],
        vec![
            "--control-token-file".to_string(),
            token_file.to_string_lossy().into_owned(),
        ],
    ] {
        let mut child = bin()
            .args(["mcp", "--control", &port.to_string()])
            .args(&extra_args)
            .env_remove("STENCILCRAFT_CONTROL_TOKEN")
            .env_remove("STENCILCRAFT_CONTROL_TOKEN_FILE")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .ok()
            .expect("proxy starts");
        writeln!(
            child.stdin.as_mut().expect("stdin"),
            r#"{{"jsonrpc":"2.0","id":7,"method":"ping"}}"#
        )
        .ok()
        .expect("write ping");
        let out = child.wait_with_output().ok().expect("proxy exits");
        let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
        expect_exit0(&out, &stdout);
        assert!(stdout.contains("\"ok\":true"), "{stdout}");
    }
    server.join().expect("server finishes");
}

#[test]
fn mcp_control_proxy_reports_a_dead_socket() {
    // Nothing is listening on this port: a request must come back as an error rather
    // than leaving the client waiting.
    let listener = std::net::TcpListener::bind("127.0.0.1:0")
        .ok()
        .expect("bind");
    let port = listener.local_addr().ok().expect("port").port();
    drop(listener);
    let mut child = bin()
        .args(["mcp", "--control", &port.to_string()])
        .env("STENCILCRAFT_CONTROL_TOKEN", CONTROL_TOKEN)
        .env_remove("STENCILCRAFT_CONTROL_TOKEN_FILE")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()
        .expect("proxy starts");
    {
        let stdin = child.stdin.as_mut().expect("stdin");
        writeln!(stdin, r#"{{"jsonrpc":"2.0","id":5,"method":"ping"}}"#)
            .ok()
            .expect("write");
    }
    let out = child.wait_with_output().ok().expect("proxy exits");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    expect_exit0(&out, &stdout);
    assert!(
        stdout.contains("\"error\"") && stdout.contains("not reachable"),
        "{stdout}"
    );
    assert!(stdout.contains("-32000"), "{stdout}");
}

#[test]
fn run_tile_marks_are_engraved_on_each_sheet() {
    let dir = fresh_out_dir();
    let base = dir.join("marked");
    let mut cmd = bin();
    cmd.args([
        "run",
        "--in",
        &example("poster.stencilcraft"),
        "--tile-sheet",
        "400x600",
        "--overlap",
        "10",
        "--tile-marks",
        "--export",
        &base.to_string_lossy(),
    ]);
    let out = cmd.output().ok().expect("child spawns");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    expect_exit0(&out, &stdout);
    let sheet = std::path::PathBuf::from(format!("{}-00.svg", base.to_string_lossy()));
    let svg = std::fs::read_to_string(&sheet)
        .ok()
        .expect("first sheet exists");
    assert!(
        svg.contains("stencilcraft-engrave"),
        "marks are engraved, not cut: {svg}"
    );
}

#[test]
fn tile_preview_puts_every_sheet_on_one_page() {
    let dir = fresh_out_dir();
    let page = dir.join("page.svg");
    let mut cmd = bin();
    cmd.args([
        "tile-preview",
        "--in",
        &example("poster.stencilcraft"),
        "--sheet",
        "400x600",
        "--overlap",
        "10",
        "--columns",
        "2",
        "--scale",
        "0.5",
        "--marks",
        "--out",
        &page.to_string_lossy(),
    ]);
    let out = cmd.output().ok().expect("child spawns");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    expect_exit0(&out, &stdout);
    assert!(stdout.contains("previewed 2 sheets"), "{stdout}");
    let svg = std::fs::read_to_string(&page)
        .ok()
        .expect("preview written");
    assert!(svg.contains("stencilcraft-cut"), "artwork is shown");
    assert!(
        svg.contains("stencilcraft-engrave"),
        "frames and marks are shown"
    );
}

#[test]
fn run_tile_prefix_names_the_sheets() {
    let dir = fresh_out_dir();
    let prefix = dir.join("sheets");
    let ignored = dir.join("ignored");
    let mut cmd = bin();
    cmd.args([
        "run",
        "--in",
        &example("poster.stencilcraft"),
        "--tile-sheet",
        "400x600",
        "--overlap",
        "10",
        "--tile-prefix",
        &prefix.to_string_lossy(),
        "--export",
        &ignored.to_string_lossy(),
    ]);
    let out = cmd.output().ok().expect("child spawns");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    expect_exit0(&out, &stdout);
    let prefix_str = prefix.to_string_lossy().into_owned();
    assert!(
        std::path::PathBuf::from(format!("{prefix_str}-00.svg")).is_file(),
        "--tile-prefix decides the sheet names: {stdout}"
    );
    assert!(
        !std::path::PathBuf::from(format!("{}-00.svg", ignored.to_string_lossy())).exists(),
        "--export must not override --tile-prefix"
    );
}

#[test]
fn cut_dry_run_prints_a_valid_transcript() {
    let mut cmd = bin();
    cmd.args(["cut", "--in", &example("starter.stencilcraft")]);
    let out = cmd.output().ok().expect("child spawns");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    expect_exit0(&out, &stdout);
    assert!(stdout.contains("dry run: encoded"), "header: {stdout:.100}");
    let program = stdout.split("program:\n").nth(1).unwrap_or("");
    assert!(!program.is_empty(), "transcript has program:");
    let lines: Vec<&str> = program.lines().collect();
    // Observed Cameo 4 order: mat block first, then the tool select.
    assert_eq!(lines.first(), Some(&"TG9"), "setup starts with mat select");
    assert!(lines.contains(&"J1"), "tool select appears");
    assert!(
        lines.iter().any(|l| l.starts_with("FX")),
        "tool selection appears"
    );
    assert!(
        lines.iter().any(|l| l.starts_with("TG")),
        "mat registration appears"
    );
    assert!(lines.iter().any(|l| l.starts_with('M')), "move commands");
    assert!(lines.iter().any(|l| l.starts_with('D')), "draw commands");
    assert!(
        lines.iter().any(|l| l.starts_with("SO")),
        "ends by parking the head"
    );
    for line in &lines {
        assert!(
            line.chars()
                .next()
                .map(|c| { c.is_ascii_uppercase() || c.is_ascii_digit() || c == '!' || c == '\\' })
                .unwrap_or(true),
            "command line shape: {line:?}"
        );
    }
}

#[test]
fn cut_rejects_unknown_media_calmly() {
    let mut cmd = bin();
    cmd.args([
        "cut",
        "--in",
        &example("starter.stencilcraft"),
        "--media",
        "adamantium",
    ]);
    let out = cmd.output().ok().expect("child spawns");
    expect_exit1(&out, "cut --media");
    assert!(!out.status.success(), "unknown media must fail");
}

#[test]
fn cut_device_without_serial_is_a_calm_error() {
    let mut cmd = bin();
    cmd.args([
        "cut",
        "--in",
        &example("starter.stencilcraft"),
        "--device",
        "/dev/definitely-not-a-tty",
    ]);
    let out = cmd.output().ok().expect("child spawns");
    expect_exit1(&out, "cut --device");
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        all.contains("needs serial support") || all.contains("serial"),
        "calm feature message: {all}"
    );
}

#[test]
fn absent_input_reports_and_fails_the_pipeline() {
    let mut cmd = bin();
    cmd.args([
        "run",
        "--in",
        "/definitely/absent.stencilcraft",
        "--export",
        "x.svg",
    ]);
    let out = cmd.output().ok().expect("child spawns");
    expect_exit1(&out, "run --in absent");
}

#[test]
fn make_starter_writes_a_reloadable_document() {
    let dir = fresh_out_dir();
    let target = dir.join("made.stencilcraft");
    let mut cmd = bin();
    cmd.args(["make-starter", "--out", &target.to_string_lossy()]);
    let out = cmd.output().ok().expect("child spawns");
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    expect_exit0(&out, &stdout);
    assert!(target.is_file(), "starter written");
    let json = std::fs::read_to_string(&target).ok().expect("read back");
    assert!(json.contains("stencilcraft"), "format header present");
}

#[test]
fn import_svg_cli_roundtrips_our_svg_exports() {
    let dir = fresh_out_dir();
    let native = dir.join("native.stencilcraft");
    let svg = dir.join("roundtrip.svg");
    let reexported = dir.join("reexported.svg");
    let mut export_cmd = bin();
    export_cmd.args([
        "run",
        "--in",
        &example("starter.stencilcraft"),
        "--export",
        &svg.to_string_lossy(),
    ]);
    let export_out = export_cmd.output().expect("export command starts");
    expect_exit0(&export_out, &String::from_utf8_lossy(&export_out.stdout));
    let mut import_cmd = bin();
    import_cmd.args([
        "import-svg",
        "--in",
        &svg.to_string_lossy(),
        "--out",
        &native.to_string_lossy(),
    ]);
    let import_out = import_cmd.output().expect("import command starts");
    expect_exit0(&import_out, &String::from_utf8_lossy(&import_out.stdout));
    let mut reexport = bin();
    reexport.args([
        "run",
        "--in",
        &native.to_string_lossy(),
        "--export",
        &reexported.to_string_lossy(),
    ]);
    let reexport_out = reexport.output().expect("re-export command starts");
    expect_exit0(
        &reexport_out,
        &String::from_utf8_lossy(&reexport_out.stdout),
    );
    assert!(reexported.is_file(), "reimported document exports again");
}

#[test]
fn trace_image_cli_imports_png_to_native_document() {
    let dir = fresh_out_dir();
    let image_path = dir.join("silhouette.png");
    let native = dir.join("silhouette.stencilcraft");
    let png = encode_png(&Pixels::from_pixel(1, 1, Pixel([0_u8, 0, 0, 255])))
        .expect("PNG fixture encodes");
    std::fs::write(&image_path, png).expect("image fixture written");

    let mut cmd = bin();
    cmd.args([
        "trace-image",
        "--in",
        &image_path.to_string_lossy(),
        "--out",
        &native.to_string_lossy(),
    ]);
    let out = cmd.output().expect("trace-image command starts");
    expect_exit0(&out, &String::from_utf8_lossy(&out.stdout));
    let native_path = native.to_string_lossy();
    let doc = stencilcraft_doc::load_from(&native_path).expect("native document written");
    assert_eq!(doc.shape_count(), 1);
    assert!(
        doc.get_shape(doc.layers[0].members[0])
            .unwrap()
            .path
            .elements()
            .len()
            >= 4
    );
}

#[test]
fn mail_merge_cli_fills_a_template_from_a_csv_file() {
    use stencilcraft_engine::{Command as EngineCommand, Engine};
    let dir = fresh_out_dir();
    let template = dir.join("badge.stencilcraft");
    let data = dir.join("guests.csv");
    let merged = dir.join("badges.stencilcraft");
    let mut engine = Engine::default();
    for command in [
        r#"{"command":"shape.add-rect","params":{"x":10,"y":10,"width":60,"height":30}}"#,
        r#"{"command":"text.add","params":{"text":"{name} / {table}","font":{"family":"StencilCraft Single Line"},"size":24,"x":14,"y":28}}"#,
    ] {
        let command: EngineCommand = serde_json::from_str(command).expect("command parses");
        engine.run(command).expect("template builds");
    }
    stencilcraft_doc::save_to(&engine.doc, &template.to_string_lossy()).expect("template saved");
    std::fs::write(
        &data,
        "Name,Notes\r\n\"Lovelace, Ada\",vip\r\nGrace,\r\nKatherine,late\r\n",
    )
    .expect("csv written");

    let run = |csv: &PathBuf, out: &PathBuf| {
        let mut cmd = bin();
        cmd.args([
            "mail-merge",
            "--in",
            &template.to_string_lossy(),
            "--csv",
            &csv.to_string_lossy(),
            "--out",
            &out.to_string_lossy(),
            "--columns",
            "2",
        ]);
        cmd.output().expect("mail-merge command starts")
    };
    let out = run(&data, &merged);
    let stdout = String::from_utf8_lossy(&out.stdout).into_owned();
    expect_exit0(&out, &stdout);
    assert!(
        stdout.contains("placeholders with no column: table"),
        "{stdout}"
    );
    assert!(stdout.contains("columns not used: Notes"), "{stdout}");
    let doc = stencilcraft_doc::load_from(&merged.to_string_lossy()).expect("merged document");
    assert_eq!(doc.shape_count(), 6);
    let texts: Vec<&str> = doc
        .shapes()
        .filter_map(|shape| shape.text.as_deref())
        .map(|text| text.text.as_str())
        .collect();
    assert_eq!(
        texts,
        [
            "Lovelace, Ada / {table}",
            "Grace / {table}",
            "Katherine / {table}"
        ]
    );

    // A missing CSV is an error, and no document is written.
    let never = dir.join("never.stencilcraft");
    expect_exit1(&run(&dir.join("absent.csv"), &never), "absent csv");
    assert!(!never.exists());
}

#[test]
fn print_cut_cli_writes_registration_sheet() {
    let dir = fresh_out_dir();
    let target = dir.join("starter-print-cut.svg");
    let mut cmd = bin();
    cmd.args([
        "print-cut",
        "--in",
        &example("starter.stencilcraft"),
        "--out",
        &target.to_string_lossy(),
    ]);
    let out = cmd.output().expect("print-cut command starts");
    expect_exit0(&out, &String::from_utf8_lossy(&out.stdout));
    let svg = std::fs::read_to_string(target).expect("sheet written");
    assert!(svg.contains("id=\"registration-marks\""));
    assert!(svg.contains("width=\"124.000mm\""));
    assert!(svg.contains("class=\"stencilcraft-cut\""));
}

#[test]
fn mcp_stdio_interactive_handshake_and_tools() {
    use std::io::{BufRead, BufReader};
    let mut child = mcp_in(&std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start MCP");
    let mut input = child.stdin.take().expect("stdin");
    let mut output = BufReader::new(child.stdout.take().expect("stdout"));
    fn request(
        input: &mut impl Write,
        output: &mut impl BufRead,
        message: serde_json::Value,
    ) -> serde_json::Value {
        writeln!(input, "{message}").expect("write request");
        input.flush().expect("flush request");
        let mut line = String::new();
        output.read_line(&mut line).expect("read response");
        serde_json::from_str(&line).expect("JSON response")
    }
    let init = request(
        &mut input,
        &mut output,
        serde_json::json!({"jsonrpc":"2.0", "id":1, "method":"initialize", "params":{"protocolVersion":"2025-03-26", "capabilities":{}, "clientInfo":{"name":"test", "version":"1"}}}),
    );
    assert_eq!(init["result"]["protocolVersion"], "2025-03-26");
    writeln!(
        input,
        "{}",
        serde_json::json!({"jsonrpc":"2.0", "method":"notifications/initialized"})
    )
    .unwrap();
    let list = request(
        &mut input,
        &mut output,
        serde_json::json!({"jsonrpc":"2.0", "id":2, "method":"tools/list"}),
    );
    assert!(
        list["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .any(|tool| tool["name"] == "command_execute")
    );
    let add = request(
        &mut input,
        &mut output,
        serde_json::json!({"jsonrpc":"2.0", "id":3, "method":"tools/call", "params":{"name":"command_execute", "arguments":{"command":"shape.add-rect", "params":{"x":0,"y":0,"width":5,"height":5}}}}),
    );
    assert_eq!(add["result"]["isError"], false);
    let summary = request(
        &mut input,
        &mut output,
        serde_json::json!({"jsonrpc":"2.0", "id":4, "method":"tools/call", "params":{"name":"doc_summary", "arguments":{}}}),
    );
    let text = summary["result"]["content"][0]["text"].as_str().unwrap();
    let doc: serde_json::Value = serde_json::from_str(text).unwrap();
    assert_eq!(doc["shapes"], 1);
    drop(input);
    assert!(child.wait().expect("MCP exits").success());
}

fn parity_doc() -> stencilcraft_doc::Document {
    use stencilcraft_doc::{Layer, Operation, OperationKind, OperationSettings};
    let mut doc = stencilcraft_doc::Document::default();
    doc.layers.push(Layer::new("main"));
    let add = |doc: &mut stencilcraft_doc::Document, y: f64| {
        let mut p = kurbo::BezPath::new();
        p.move_to(kurbo::Point::new(0.0, y));
        p.line_to(kurbo::Point::new(10.0, y));
        doc.push_shape(0, p).unwrap().id
    };
    let cut = add(&mut doc, 0.0);
    let mut square = kurbo::BezPath::new();
    square.move_to(kurbo::Point::new(0.0, 20.0));
    square.line_to(kurbo::Point::new(10.0, 20.0));
    square.line_to(kurbo::Point::new(10.0, 30.0));
    square.line_to(kurbo::Point::new(0.0, 30.0));
    square.close_path();
    let eng = doc.push_shape(0, square).unwrap().id;
    let score = add(&mut doc, 40.0);
    let _orphan = add(&mut doc, 60.0);
    let op = |id: u64, name: &str, kind: OperationKind, members: Vec<u64>| Operation {
        id,
        name: name.to_string(),
        kind,
        settings: OperationSettings::default(),
        color: None,
        visible: true,
        locked: false,
        members,
        icon: None,
    };
    let mut cut_op = op(1, "cut", OperationKind::Cut, vec![cut]);
    cut_op.settings.power = 80.0;
    cut_op.settings.speed_mm_per_min = 600.0;
    cut_op.settings.passes = 2;
    let mut eng_op = op(2, "engrave", OperationKind::Engrave, vec![eng]);
    eng_op.settings.power = 20.0;
    eng_op.settings.speed_mm_per_min = 3000.0;
    eng_op.settings.strategy = Some(stencilcraft_doc::Strategy::Fill);
    eng_op.settings.fill = Some(stencilcraft_doc::SweepSettings {
        line_interval_mm: 2.5,
        angle_deg: 0.0,
        bidirectional: true,
        overscan_mm: 1.0,
        cross_hatch: false,
        flatten_tolerance_mm: 0.01,
    });
    doc.operations.push(cut_op);
    doc.operations.push(eng_op);
    doc.operations
        .push(op(3, "score", OperationKind::Score, vec![score]));
    let pixels = stencilcraft_raster::RgbaImage::from_raw(2, 2, vec![0; 16]).unwrap();
    let png = stencilcraft_raster::encode_png_base64(&pixels).unwrap();
    let image = doc
        .push_image(stencilcraft_doc::RasterImage {
            id: 0,
            name: "raster".to_string(),
            x_mm: 0.0,
            y_mm: 0.0,
            width_mm: 4.0,
            height_mm: 4.0,
            rotation_deg: 0.0,
            width_px: 2,
            height_px: 2,
            png_base64: png.into(),
            original_png_base64: None,
        })
        .unwrap();
    let mut raster_op = op(4, "raster", OperationKind::Engrave, vec![image]);
    raster_op.settings.strategy = Some(stencilcraft_doc::Strategy::Raster);
    raster_op.settings.raster = Some(stencilcraft_doc::RasterSettings::default());
    doc.operations.push(raster_op);
    doc
}

fn save_native(doc: &stencilcraft_doc::Document, dir: &std::path::Path) -> PathBuf {
    let path = dir.join("parity.stencilcraft");
    stencilcraft_doc::save_to(doc, path.to_string_lossy().as_ref()).expect("save native document");
    path
}

#[test]
fn phase3_fixture_skips_driverless_operations_and_matches_its_golden() {
    let source = example("phase3/operations-mixed.stencilcraft");
    let dir = fresh_out_dir();
    let export = dir.join("operations-mixed.gcode");
    let mut cmd = bin();
    cmd.args([
        "run",
        "--in",
        &source,
        "--export",
        &export.to_string_lossy(),
    ]);
    let run = cmd.output().expect("CLI starts");
    expect_exit0(&run, &String::from_utf8_lossy(&run.stdout));

    let stderr = String::from_utf8_lossy(&run.stderr);
    let warnings: Vec<&str> = stderr
        .lines()
        .filter(|line| line.starts_with("warning: "))
        .collect();
    assert_eq!(
        warnings.len(),
        4,
        "one warning per driverless operation: {stderr}"
    );
    for tool in ["Creaser", "Pen", "Punch", "Print"] {
        assert!(
            warnings.iter().any(|line| line.contains(tool)),
            "missing skip warning for {tool}: {stderr}"
        );
    }

    let expected =
        std::fs::read_to_string(ws_root().join("examples/phase3/expected/operations-mixed.gcode"))
            .expect("read phase 3 golden");
    let actual = std::fs::read_to_string(&export).expect("read export");
    assert_eq!(actual, expected, "phase 3 fixture drifted from its golden");
}

#[test]
fn phase6_fixtures_load_export_and_round_trip() {
    let dir = fresh_out_dir();
    for name in [
        "sweep-fill",
        "sweep-crosshatch",
        "sweep-shallow-edge",
        "fill-open-path",
        "raster-gradient",
        "raster-photo",
        "raster-missing-image",
    ] {
        let source = example(&format!("phase6/{name}.stencilcraft"));
        let doc = stencilcraft_doc::load_from(&source).expect("fixture loads");
        doc.validate().expect("fixture validates");

        let again = dir.join(format!("{name}-roundtrip.stencilcraft"));
        stencilcraft_doc::save_to(&doc, again.to_string_lossy().as_ref()).expect("fixture saves");
        let reloaded =
            stencilcraft_doc::load_from(again.to_string_lossy().as_ref()).expect("reload");
        assert_eq!(doc, reloaded, "{name} must round-trip unchanged");

        let export = dir.join(format!("{name}.gcode"));
        let mut cmd = bin();
        cmd.args([
            "run",
            "--in",
            &source,
            "--export",
            &export.to_string_lossy(),
        ]);
        let run = cmd.output().expect("CLI starts");
        expect_exit0(&run, &String::from_utf8_lossy(&run.stdout));
        if name == "fill-open-path" {
            let stderr = String::from_utf8_lossy(&run.stderr);
            assert!(
                stderr.contains("no closed region"),
                "the open path warns instead of tracing: {stderr}"
            );
        }

        let golden = ws_root()
            .join("examples/phase6/expected")
            .join(format!("{name}.gcode"));
        if golden.exists() {
            let expected = std::fs::read_to_string(&golden).expect("read golden");
            let actual = std::fs::read_to_string(&export).expect("read export");
            assert_eq!(actual, expected, "{name} drifted from its golden");
        }
    }

    // The missing-image fixture reports the warning and writes no stroke.
    let empty = dir.join("raster-missing-image.gcode");
    assert!(
        std::fs::read_to_string(&empty)
            .expect("missing-image export")
            .lines()
            .all(|line| !line.starts_with("G1 ")),
        "a Raster operation without an image emits no strokes"
    );

    // The photo fixture comes from the import path: dark rows burn harder than light ones,
    // and the transparent column leaves a gap in every scanline.
    let photo = std::fs::read_to_string(dir.join("raster-photo.gcode")).expect("photo export");
    let power_on = |row: &str| -> u32 {
        row.split(" S")
            .nth(1)
            .and_then(|rest| rest.split(' ').next())
            .and_then(|value| value.parse().ok())
            .unwrap_or(0)
    };
    let burns: Vec<&str> = photo
        .lines()
        .filter(|line| line.starts_with("G1 ") && !line.contains(" S0 "))
        .collect();
    assert!(
        burns.len() >= 6,
        "the photo raster burns scanline segments:\n{photo}"
    );
    let dark = burns.iter().map(|line| power_on(line)).max().unwrap_or(0);
    let light = burns
        .iter()
        .map(|line| power_on(line))
        .min()
        .unwrap_or(u32::MAX);
    assert!(
        dark > light,
        "black rows burn harder than white ones: {dark} vs {light}"
    );

    // The open-path fixture warns and writes no stroke; it must not trace the outline.
    let skipped = dir.join("fill-open-path.gcode");
    assert!(
        std::fs::read_to_string(&skipped)
            .expect("open-path export")
            .lines()
            .all(|line| !line.starts_with("G1 ")),
        "a Fill operation without a closed region emits no strokes"
    );
}

#[test]
fn export_gcode_parity_across_desktop_cli_and_mcp() {
    use std::io::BufReader;

    let doc = parity_doc();
    let expected =
        stencilcraft_gcode::export_report(&doc, &stencilcraft_gcode::GcodeSettings::default())
            .expect("in-process export");

    let dir = fresh_out_dir();
    let native = save_native(&doc, &dir);

    // CLI surface.
    let cli_out = dir.join("cli.gcode");
    let mut cli = bin();
    cli.args([
        "run",
        "--in",
        &native.to_string_lossy(),
        "--export",
        &cli_out.to_string_lossy(),
    ]);
    let cli_run = cli.output().expect("CLI starts");
    expect_exit0(&cli_run, &String::from_utf8_lossy(&cli_run.stdout));
    let cli_text = std::fs::read_to_string(&cli_out).expect("read CLI output");
    assert_eq!(
        cli_text, expected.text,
        "CLI bytes differ from export_report"
    );
    assert!(
        !cli_text.contains("warning:"),
        "warnings must not enter the G-code file"
    );
    let cli_stderr = String::from_utf8_lossy(&cli_run.stderr);
    let cli_warnings: Vec<String> = cli_stderr
        .lines()
        .filter_map(|line| line.strip_prefix("warning: ").map(str::to_string))
        .collect();
    assert_eq!(
        cli_warnings, expected.warnings,
        "CLI warnings differ from export_report"
    );

    // Exporting twice is byte-identical.
    let cli_again = dir.join("cli-again.gcode");
    let mut cli2 = bin();
    cli2.args([
        "run",
        "--in",
        &native.to_string_lossy(),
        "--export",
        &cli_again.to_string_lossy(),
    ]);
    expect_exit0(&cli2.output().expect("CLI starts"), "second CLI export");
    assert_eq!(
        std::fs::read_to_string(&cli_again).expect("read second output"),
        cli_text,
        "repeat export differs"
    );

    // MCP surface over stdio.
    let mcp_out = dir.join("mcp.gcode");
    let mut child = mcp_in(&dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start MCP");
    let mut input = child.stdin.take().expect("stdin");
    let mut output = BufReader::new(child.stdout.take().expect("stdout"));
    fn request(
        input: &mut impl Write,
        output: &mut impl BufRead,
        message: serde_json::Value,
    ) -> serde_json::Value {
        writeln!(input, "{message}").expect("write request");
        input.flush().expect("flush request");
        let mut line = String::new();
        output.read_line(&mut line).expect("read response");
        serde_json::from_str(&line).expect("JSON response")
    }
    request(
        &mut input,
        &mut output,
        serde_json::json!({"jsonrpc":"2.0", "id":1, "method":"initialize", "params":{"protocolVersion":"2025-03-26", "capabilities":{}, "clientInfo":{"name":"test", "version":"1"}}}),
    );
    writeln!(
        input,
        "{}",
        serde_json::json!({"jsonrpc":"2.0", "method":"notifications/initialized"})
    )
    .unwrap();
    request(
        &mut input,
        &mut output,
        serde_json::json!({"jsonrpc":"2.0", "id":2, "method":"tools/call", "params":{"name":"doc_open", "arguments":{"path": native.to_string_lossy().to_string()}}}),
    );
    let export = request(
        &mut input,
        &mut output,
        serde_json::json!({"jsonrpc":"2.0", "id":3, "method":"tools/call", "params":{"name":"export_gcode", "arguments":{"path": mcp_out.to_string_lossy()}}}),
    );
    let text = export["result"]["content"][0]["text"]
        .as_str()
        .expect("export_gcode result text");
    let result: serde_json::Value = serde_json::from_str(text).expect("result JSON");
    let warnings: Vec<String> = serde_json::from_value(result["warnings"].clone()).unwrap();
    assert_eq!(warnings, expected.warnings, "MCP warnings differ");
    let mcp_text = std::fs::read_to_string(&mcp_out).expect("read MCP output");
    assert_eq!(
        mcp_text, expected.text,
        "MCP bytes differ from export_report"
    );
    drop(input);
    assert!(child.wait().expect("MCP exits").success());
}

#[test]
fn cli_gcode_warnings_sanitize_control_characters() {
    let mut doc = parity_doc();
    doc.operations[2].name = "score\u{1b}[31m".to_string();
    let dir = fresh_out_dir();
    let native = save_native(&doc, &dir);
    let out = dir.join("escape.gcode");
    let mut cmd = bin();
    cmd.args([
        "run",
        "--in",
        &native.to_string_lossy(),
        "--export",
        &out.to_string_lossy(),
    ]);
    let run = cmd.output().expect("CLI starts");
    expect_exit0(&run, &String::from_utf8_lossy(&run.stdout));
    let stderr = String::from_utf8_lossy(&run.stderr);
    assert!(
        stderr.contains("warning:"),
        "skip warning printed: {stderr}"
    );
    assert!(
        !stderr.contains('\u{1b}'),
        "control characters must not reach the terminal"
    );
    let text = std::fs::read_to_string(&out).expect("read output");
    assert!(
        !text.contains('\u{1b}'),
        "control characters must not reach the G-code file"
    );
}

#[test]
fn mcp_process_executes_vectorcraft_primitives_and_undo_redo() {
    let requests = [
        serde_json::json!({
            "id": 1,
            "method": "command.execute",
            "params": {"command": "shape.add-ellipse", "params": {"x": 5.0, "y": 5.0, "width": 10.0, "height": 6.0}}
        }),
        serde_json::json!({
            "id": 2,
            "method": "command.execute",
            "params": {"command": "shape.add-polygon", "params": {"cx": 25.0, "cy": 20.0, "radius": 8.0, "sides": 6, "rotation": 10.0}}
        }),
        serde_json::json!({
            "id": 3,
            "method": "command.execute",
            "params": {"command": "shape.add-star", "params": {"cx": 45.0, "cy": 20.0, "radius": 9.0, "inner_radius": 4.0, "points": 5, "rotation": 0.0}}
        }),
        serde_json::json!({"id": 4, "method": "doc.summary"}),
        serde_json::json!({
            "id": 5,
            "method": "command.execute",
            "params": {"command": "edit.undo", "params": null}
        }),
        serde_json::json!({"id": 6, "method": "doc.summary"}),
        serde_json::json!({
            "id": 7,
            "method": "command.execute",
            "params": {"command": "edit.redo", "params": null}
        }),
        serde_json::json!({"id": 8, "method": "doc.summary"}),
    ];
    let input = requests
        .iter()
        .map(serde_json::Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    let mut child = mcp_in(&std::env::temp_dir())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("MCP CLI process starts");
    child
        .stdin
        .as_mut()
        .expect("MCP stdin is piped")
        .write_all(input.as_bytes())
        .expect("write MCP requests");
    drop(child.stdin.take());
    let output = child.wait_with_output().expect("MCP process finishes");
    expect_exit0(&output, &String::from_utf8_lossy(&output.stdout));

    let responses = String::from_utf8_lossy(&output.stdout)
        .lines()
        .map(|line| serde_json::from_str::<serde_json::Value>(line).expect("response is JSON"))
        .collect::<Vec<_>>();
    assert_eq!(responses.len(), requests.len());
    assert!(responses.iter().all(|response| response["ok"] == true));
    assert_eq!(responses[3]["result"]["shapes"], 3);
    assert_eq!(responses[5]["result"]["shapes"], 2);
    assert_eq!(responses[7]["result"]["shapes"], 3);
}

#[test]
fn unknown_flag_fails_with_a_message_naming_the_flag() {
    let mut cmd = bin();
    cmd.args(["run", "--wednesday"]);
    let out = cmd.output().ok().expect("child spawns");
    expect_exit1(&out, "run --wednesday");
    let all = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(all.contains("--wednesday"), "flag named: {all}");
}

#[test]
fn import_rejects_a_non_studio_file_with_a_clear_message() {
    let dir = fresh_out_dir();
    let input = dir.join("fake.studio");
    std::fs::write(&input, b"PK\x03\x04 not a studio file").unwrap();
    let out = bin()
        .args([
            "import",
            "--in",
            &input.to_string_lossy(),
            "--out",
            &dir.join("x.stencilcraft").to_string_lossy(),
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("not a Silhouette Studio document"), "{err}");
    assert!(!err.contains("panicked"), "{err}");
}

#[test]
fn import_trace_and_raster_pdf_exports() {
    let dir = fresh_out_dir();
    let image_path = dir.join("ring.gif");
    let pixels = Pixels::from_fn(40, 40, |x, y| {
        let d = (x as f64 - 20.0).hypot(y as f64 - 20.0);
        if (8.0..16.0).contains(&d) {
            Pixel([0, 0, 0, 255])
        } else {
            Pixel([255, 255, 255, 255])
        }
    });
    std::fs::write(
        &image_path,
        encode_for_path(&image_path, &pixels).expect("GIF fixture written"),
    )
    .expect("image fixture saved");
    let placed = dir.join("placed.stencilcraft");
    let traced = dir.join("traced.stencilcraft");
    let run = |args: &[&str]| {
        let out = bin().args(args).output().expect("command starts");
        expect_exit0(&out, &String::from_utf8_lossy(&out.stdout));
    };
    let s = |p: &std::path::Path| p.to_string_lossy().into_owned();
    run(&[
        "import",
        "--in",
        &s(&image_path),
        "--out",
        &s(&placed),
        "--dpi",
        "254",
    ]);
    let doc = stencilcraft_doc::load_from(&s(&placed)).expect("placed document");
    assert_eq!(doc.images.len(), 1);
    run(&[
        "trace",
        "--in",
        &s(&placed),
        "--out",
        &s(&traced),
        "--mode",
        "outer",
    ]);
    let doc = stencilcraft_doc::load_from(&s(&traced)).expect("traced document");
    assert_eq!(doc.shape_count(), 1, "outer-edge mode drops the hole");
    for name in ["traced.pdf", "traced.png", "traced.jpg", "traced.dxf"] {
        let target = dir.join(name);
        run(&[
            "run",
            "--in",
            &s(&traced),
            "--export",
            &s(&target),
            "--dpi",
            "600",
        ]);
        assert!(
            std::fs::metadata(&target).expect("export written").len() > 0,
            "{name}"
        );
    }
    // The DXF comes back in through `import` as one closed outline.
    let back = dir.join("back.stencilcraft");
    run(&[
        "import",
        "--in",
        &s(&dir.join("traced.dxf")),
        "--out",
        &s(&back),
    ]);
    assert_eq!(
        stencilcraft_doc::load_from(&s(&back))
            .expect("dxf import")
            .shape_count(),
        1
    );
    let bad = bin()
        .args([
            "trace",
            "--in",
            &s(&placed),
            "--out",
            &s(&traced),
            "--threshold",
            "500",
        ])
        .output()
        .expect("starts");
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("threshold"));
}

#[test]
fn mcp_refuses_to_start_without_both_roots() {
    let dir = std::env::temp_dir();
    for args in [
        vec!["mcp"],
        vec!["mcp", "--automation-read-root", dir.to_str().unwrap()],
        vec!["mcp", "--automation-write-root", dir.to_str().unwrap()],
    ] {
        let out = bin().args(&args).output().expect("CLI starts");
        assert!(!out.status.success(), "{args:?} must not start");
        assert!(
            String::from_utf8_lossy(&out.stderr).contains("--automation-read-root"),
            "{args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    let mixed = bin()
        .args([
            "mcp",
            "--control",
            "9",
            "--automation-read-root",
            dir.to_str().unwrap(),
            "--automation-write-root",
            dir.to_str().unwrap(),
        ])
        .output()
        .expect("CLI starts");
    assert!(!mixed.status.success(), "--control must reject root flags");
    assert!(
        String::from_utf8_lossy(&mixed.stderr).contains("--control takes no automation roots"),
        "{}",
        String::from_utf8_lossy(&mixed.stderr)
    );
}

#[test]
fn mcp_session_cannot_write_or_read_outside_its_roots() {
    let base = std::env::temp_dir().join(format!("stencilcraft-mcp-roots-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&base);
    let (read, write, outside) = (base.join("read"), base.join("write"), base.join("outside"));
    for d in [&read, &write, &outside] {
        std::fs::create_dir_all(d).unwrap();
    }
    let escape = outside.join("escaped.svg");
    let mut requests = vec![
        serde_json::json!({"id": 1, "method": "export.svg", "params": {"path": escape}}),
        serde_json::json!({"id": 2, "method": "export.svg", "params": {"path": "../outside/escaped.svg"}}),
        serde_json::json!({"id": 3, "method": "doc.open", "params": {"path": "/etc/hostname"}}),
        serde_json::json!({"id": 4, "method": "export.svg", "params": {"path": "inside.svg"}}),
    ];
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(&outside, write.join("link")).unwrap();
        requests.push(serde_json::json!({"id": 5, "method": "export.svg", "params": {"path": "link/escaped.svg"}}));
    }
    let input = requests
        .iter()
        .map(serde_json::Value::to_string)
        .collect::<Vec<_>>()
        .join("\n");
    let mut child = bin()
        .args(["mcp", "--automation-read-root"])
        .arg(&read)
        .arg("--automation-write-root")
        .arg(&write)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("start MCP");
    child
        .stdin
        .as_mut()
        .unwrap()
        .write_all(input.as_bytes())
        .unwrap();
    drop(child.stdin.take());
    let out = child.wait_with_output().expect("MCP exits");
    let lines: Vec<serde_json::Value> = String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| serde_json::from_str(l).expect("response line"))
        .collect();
    let refused = |id: u64| lines.iter().find(|l| l["id"] == id).expect("response")["ok"] == false;
    assert!(refused(1) && refused(2) && refused(3), "{lines:?}");
    assert!(!refused(4), "{lines:?}");
    #[cfg(unix)]
    assert!(refused(5), "{lines:?}");
    assert!(
        !escape.exists(),
        "a file was written outside the write root"
    );
    assert!(write.join("inside.svg").exists());
    let _ = std::fs::remove_dir_all(&base);
}
