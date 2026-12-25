//! A headless Weston, the app on it and the control connection, torn down on drop.

use std::io::{BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use craft_automation::security::{
    AUTH_METHOD, AuthDeadlineStream, CHALLENGE_METHOD, LineRead, MAX_REQUEST_BYTES, ProofRole,
    generate_nonce, handshake_proof, proof_matches, read_bounded_line,
};
use serde_json::{Value, json};

/// Why a session could not start. `Missing` is a machine without Weston or a software Vulkan driver:
/// the gate treats it as a failure when `E2E_REQUIRE=1` (what `cargo xtask e2e` sets).
#[derive(Debug)]
pub enum Unavailable {
    Missing(String),
    Failed(String),
}

pub struct Session {
    weston: Child,
    app: Child,
    port: u16,
    /// The per-run control token, given to the app by environment and sent on every connection.
    token: String,
    dir: PathBuf,
}

fn on_path(name: &str) -> Option<PathBuf> {
    std::env::var_os("PATH")?
        .to_string_lossy()
        .split(':')
        .map(|d| Path::new(d).join(name))
        .find(|p| p.is_file())
}

fn lavapipe() -> Option<PathBuf> {
    [
        "/usr/share/vulkan/icd.d/lvp_icd.json",
        "/usr/share/vulkan/icd.d/lvp_icd.x86_64.json",
        "/etc/vulkan/icd.d/lvp_icd.json",
    ]
    .iter()
    .map(PathBuf::from)
    .find(|p| p.is_file())
}

/// Why the app's `doc.summary` is not that of the document file `text` (its JSON), if it is not:
/// the board and the layer and operation counts must agree.
fn document_not_loaded(text: &str, summary: &Value) -> Option<String> {
    let file: Value = match serde_json::from_str(text) {
        Ok(file) => file,
        Err(e) => return Some(format!("not a JSON document: {e}")),
    };
    // The native format omits an empty `operations` vector; a present field must still be an array.
    let len = |v: &Value, key: &str| match v.get(key) {
        None if key == "operations" => Some(0),
        field => field.and_then(Value::as_array).map(Vec::len),
    };
    let board = |w: &Value, h: &Value| [w.as_f64(), h.as_f64()];
    let expected = board(&file["board"]["width_mm"], &file["board"]["height_mm"]);
    let shown = board(&summary["board"][0], &summary["board"][1]);
    if expected != shown {
        return Some(format!(
            "board {shown:?} on screen, {expected:?} in the file"
        ));
    }
    for key in ["layers", "operations"] {
        let shown = summary[key].as_u64();
        if shown != len(&file, key).map(|n| n as u64) {
            return Some(format!(
                "{key}: {shown:?} on screen, {:?} in the file",
                len(&file, key)
            ));
        }
    }
    None
}

/// Whether a `--version` line is a nightly build's (`StencilCraft <v> (nightly-v1)`).
fn is_nightly_version_line(line: &str) -> bool {
    line.contains("(nightly-v1)")
}

/// A nightly build refuses `--control` and `STENCILCRAFT_CONFIG_DIR`, and the runner needs both,
/// so it is refused up front with a clear message instead of a control port that never answers.
fn refuse_nightly(app_bin: &Path) -> Result<(), Unavailable> {
    let out = Command::new(app_bin)
        .arg("--version")
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .map_err(|e| Unavailable::Failed(format!("{}: {e}", app_bin.display())))?;
    if is_nightly_version_line(&String::from_utf8_lossy(&out.stdout)) {
        return Err(Unavailable::Failed(format!(
            "{} is a nightly build, which has no control port: run the gate against a stable build",
            app_bin.display()
        )));
    }
    Ok(())
}

impl Session {
    /// Starts Weston (private runtime dir and socket, so the user's session is never touched), then the
    /// app at `app_bin` on it, opening `file`, and waits until the control port answers.
    pub fn start(app_bin: &Path, file: &Path) -> Result<Session, Unavailable> {
        let weston_bin = on_path("weston")
            .ok_or_else(|| Unavailable::Missing("`weston` is not on PATH".into()))?;
        let icd = lavapipe()
            .ok_or_else(|| Unavailable::Missing("no lavapipe (vulkan-swrast) ICD found".into()))?;
        if !app_bin.is_file() {
            return Err(Unavailable::Failed(format!(
                "{} is not built (cargo build -p stencilcraft)",
                app_bin.display()
            )));
        }
        refuse_nightly(app_bin)?;
        let dir = std::env::temp_dir().join(format!(
            "stencilcraft-e2e-{}-{}",
            std::process::id(),
            Instant::now().elapsed().as_nanos()
        ));
        let fail = |m: String| Unavailable::Failed(m);
        let make = |sub: &str| -> Result<PathBuf, Unavailable> {
            let p = dir.join(sub);
            std::fs::create_dir_all(&p).map_err(|e| fail(format!("{}: {e}", p.display())))?;
            Ok(p)
        };
        let runtime = make("run")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700))
                .map_err(|e| fail(e.to_string()))?;
        }
        // Generate the control token and placeholder before spawning Weston so any startup
        // failure leaves no running Weston process behind.
        let token =
            craft_automation::security::generate_token().map_err(|e| fail(e.to_string()))?;
        let placeholder = Command::new("true")
            .spawn()
            .map_err(|e| fail(format!("placeholder: {e}")))?;
        let socket = "wl-stencilcraft-e2e";
        let weston = Command::new(weston_bin)
            .args([
                "--backend=headless",
                "--renderer=pixman",
                "--no-config",
                "--width=1400",
                "--height=900",
            ])
            .arg(format!("--socket={socket}"))
            .env("XDG_RUNTIME_DIR", &runtime)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| fail(format!("weston: {e}")))?;
        let mut session = Session {
            weston,
            app: placeholder,
            port: 0,
            token,
            dir: dir.clone(),
        };
        let deadline = Instant::now() + Duration::from_secs(15);
        while !runtime.join(socket).exists() {
            if Instant::now() > deadline {
                return Err(fail("weston did not create its socket in 15 s".into()));
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        let port = TcpListener::bind("127.0.0.1:0")
            .and_then(|l| l.local_addr())
            .map_err(|e| fail(e.to_string()))?
            .port();
        let _ = session.app.wait();
        session.app = Command::new(app_bin)
            .args(["--control", &port.to_string()])
            .arg(file)
            .env_remove("DISPLAY")
            .env_remove("STENCILCRAFT_CONTROL_TOKEN_FILE")
            .env("STENCILCRAFT_CONTROL_TOKEN", &session.token)
            .env("XDG_RUNTIME_DIR", &runtime)
            .env("WAYLAND_DISPLAY", socket)
            .env("VK_ICD_FILENAMES", icd)
            .env("WGPU_BACKEND", "vulkan")
            // A run never reads or writes the user's preferences, recovered sessions or caches.
            // The app's own override wins over XDG_CONFIG_HOME, so it must point at the run's
            // private config too: otherwise an inherited profile is opened and its recent files
            // are written.
            .env("STENCILCRAFT_CONFIG_DIR", make("config")?)
            .env("XDG_CONFIG_HOME", make("config")?)
            .env("XDG_DATA_HOME", make("data")?)
            .env("XDG_STATE_HOME", make("state")?)
            .env("XDG_CACHE_HOME", make("cache")?)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| fail(format!("{}: {e}", app_bin.display())))?;
        session.port = port;
        let deadline = Instant::now() + Duration::from_secs(90);
        let summary = loop {
            if let Ok(summary) = session.call("doc.summary", json!({})) {
                break summary;
            }
            if Instant::now() > deadline {
                return Err(fail(
                    "the app did not answer on its control port in 90 s".into(),
                ));
            }
            std::thread::sleep(Duration::from_millis(300));
        };
        // The app keeps its default document when the named one cannot be opened: any reply would
        // do for readiness, so check that the document on screen is the one the scenario names.
        let text =
            std::fs::read_to_string(file).map_err(|e| fail(format!("{}: {e}", file.display())))?;
        if let Some(why) = document_not_loaded(&text, &summary) {
            return Err(fail(format!("{} did not load: {why}", file.display())));
        }
        // A first screenshot makes the window draw complete frames (shaders, textures) before any input.
        let _ = session.screenshot(&session.dir.join("warmup.png"));
        // The window fits the page to its first frames: aim only once what is on screen stops moving.
        let mut last = String::new();
        let mut steady = 0;
        let mut trouble = String::new();
        let deadline = Instant::now() + Duration::from_secs(30);
        while steady < 3 {
            std::thread::sleep(Duration::from_millis(400));
            match session.state() {
                Ok(state) => {
                    let now = state["images"].to_string() + &state["view"].to_string();
                    steady = if now == last { steady + 1 } else { 0 };
                    last = now;
                }
                // Not ready is a reason to wait, not to treat the view as steady.
                Err(e) => {
                    steady = 0;
                    trouble = e;
                }
            }
            if Instant::now() > deadline {
                return Err(fail(format!("the view did not settle in 30 s: {trouble}")));
            }
        }
        Ok(session)
    }

    /// One control request; the `result` of an `ok` reply, or the error text.
    pub fn call(&self, method: &str, params: Value) -> Result<Value, String> {
        call_control(self.port, &self.token, method, params)
    }

    /// Queues pointer/key events and waits until egui has taken them all.
    pub fn input(&self, events: Value) -> Result<(), String> {
        self.call("ui.input", json!({"events": events}))?;
        let deadline = Instant::now() + Duration::from_secs(20);
        loop {
            let state = self.call("ui.state", json!({}))?;
            if state["pending_events"] == 0 {
                std::thread::sleep(Duration::from_millis(120)); // frames to settle after the last event
                return Ok(());
            }
            if Instant::now() > deadline {
                return Err(
                    "the window kept events queued for 20 s (is it drawing frames?)".into(),
                );
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    }

    pub fn state(&self) -> Result<Value, String> {
        self.call("ui.state", json!({}))
    }

    /// Writes a screenshot to `path`; `Err` says why it could not, so a failed scenario does not
    /// print a screenshot that was never taken.
    pub fn screenshot(&self, path: &Path) -> Result<(), String> {
        self.call("app.screenshot", json!({"path": path}))
            .map(|_| ())
            .map_err(|error| format!("screenshot {}: {error}", path.display()))
    }
}

/// Maximum control response size read by the e2e runner (matches `craft-jsonrpc` default).
const MAX_RESPONSE_BYTES: usize = 64 * 1024 * 1024;

/// Runs one control request over `127.0.0.1:port` using the mutual challenge handshake.
fn call_control(port: u16, token: &str, method: &str, params: Value) -> Result<Value, String> {
    let timeout = Duration::from_secs(20);
    let stream = TcpStream::connect(("127.0.0.1", port)).map_err(|e| e.to_string())?;
    let mut writer = stream.try_clone().map_err(|e| e.to_string())?;
    writer
        .set_write_timeout(Some(timeout))
        .map_err(|e| e.to_string())?;
    let mut reader = BufReader::new(AuthDeadlineStream::new(stream, timeout));
    let client_nonce = generate_nonce().map_err(|e| e.to_string())?;

    let send_recv = |writer: &mut TcpStream,
                     reader: &mut BufReader<AuthDeadlineStream>,
                     frame: &Value,
                     max_bytes: usize|
     -> Result<Value, String> {
        writeln!(writer, "{frame}").map_err(|e| e.to_string())?;
        writer.flush().map_err(|e| e.to_string())?;
        let mut reply = String::new();
        match read_bounded_line(reader, &mut reply, max_bytes).map_err(|e| e.to_string())? {
            LineRead::Line => {
                serde_json::from_str(reply.trim_end()).map_err(|e| format!("{e}: {reply}"))
            }
            LineRead::TooLong => Err("control reply exceeded size limit".into()),
            LineRead::Eof => Err("control socket closed without replying".into()),
        }
    };

    let challenge = send_recv(
        &mut writer,
        &mut reader,
        &json!({"id": 0, "method": CHALLENGE_METHOD, "params": {"clientNonce": client_nonce}}),
        MAX_REQUEST_BYTES,
    )?;
    if challenge.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(format!(
            "the app refused the control challenge: {challenge}"
        ));
    }
    let server_nonce = challenge["result"]["serverNonce"].as_str().unwrap_or("");
    let server_proof = challenge["result"]["serverProof"].as_str().unwrap_or("");
    if !proof_matches(
        token,
        ProofRole::Server,
        &client_nonce,
        server_nonce,
        server_proof,
    ) {
        return Err("the app did not prove it holds the control token".into());
    }
    let proof = handshake_proof(token, ProofRole::Client, &client_nonce, server_nonce)
        .map_err(|e| e.to_string())?;
    let auth = send_recv(
        &mut writer,
        &mut reader,
        &json!({"id": 0, "method": AUTH_METHOD, "params": {"proof": proof}}),
        MAX_REQUEST_BYTES,
    )?;
    if auth.get("ok").and_then(Value::as_bool) != Some(true) {
        return Err(format!("the app refused the control token: {auth}"));
    }
    reader
        .get_mut()
        .authenticated()
        .map_err(|e| e.to_string())?;
    writer
        .set_read_timeout(Some(timeout))
        .map_err(|e| e.to_string())?;

    let reply = send_recv(
        &mut writer,
        &mut reader,
        &json!({"id": 1, "method": method, "params": params}),
        MAX_RESPONSE_BYTES,
    )?;
    if reply.get("ok").and_then(Value::as_bool) == Some(true) {
        Ok(reply.get("result").cloned().unwrap_or(Value::Null))
    } else {
        Err(reply
            .get("error")
            .and_then(Value::as_str)
            .map_or_else(|| reply.to_string(), str::to_owned))
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.app.kill();
        let _ = self.app.wait();
        let _ = self.weston.kill();
        let _ = self.weston.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &str =
        r#"{"board":{"width_mm":100.0,"height_mm":150.0},"layers":[{},{}],"operations":[{}]}"#;

    #[test]
    fn the_summary_of_the_named_document_is_accepted() {
        let summary = json!({"board": [100.0, 150.0], "layers": 2, "operations": 1});
        assert_eq!(document_not_loaded(FILE, &summary), None);
    }

    #[test]
    fn an_omitted_operations_vector_is_an_empty_one() {
        let file = r#"{"board": {"width_mm": 100.0, "height_mm": 150.0}, "layers": [{}, {}]}"#;
        let empty = json!({"board": [100.0, 150.0], "layers": 2, "operations": 0});
        assert_eq!(document_not_loaded(file, &empty), None);
        let one = json!({"board": [100.0, 150.0], "layers": 2, "operations": 1});
        assert!(document_not_loaded(file, &one).is_some());
        let malformed = r#"{"board": {"width_mm": 100.0, "height_mm": 150.0}, "layers": [{}, {}], "operations": 3}"#;
        assert!(document_not_loaded(malformed, &empty).is_some());
    }

    #[cfg(unix)]
    fn probe_fake_app(version: &str) -> Result<(), Unavailable> {
        use std::os::unix::fs::PermissionsExt;
        // A concurrent fork can inherit the other script's open writer until
        // exec, making that script fail to launch with ETXTBSY on Linux.
        static PROBE: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = PROBE.lock().unwrap();
        let dir = tempfile::tempdir().unwrap();
        let bin = dir.path().join("app");
        std::fs::write(&bin, format!("#!/bin/sh\necho '{version}'\n")).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        refuse_nightly(&bin)
    }

    #[test]
    #[cfg(unix)]
    fn a_nightly_binary_is_refused_before_launch() {
        let nightly = probe_fake_app("StencilCraft 0.1.0 (nightly-v1)");
        let Err(Unavailable::Failed(message)) = nightly else {
            panic!("a nightly build must be refused");
        };
        assert!(message.contains("is a nightly build"), "{message}");
    }

    #[test]
    #[cfg(unix)]
    fn a_stable_binary_is_not_refused() {
        probe_fake_app("StencilCraft 0.1.0").expect("stable version probe");
        assert!(!is_nightly_version_line("StencilCraft 0.1.0"));
    }

    #[test]
    fn the_default_document_is_not_the_named_one() {
        let summary = json!({"board": [300.0, 200.0], "layers": 1, "operations": 0});
        assert!(document_not_loaded(FILE, &summary).is_some());
        let same_board = json!({"board": [100.0, 150.0], "layers": 1, "operations": 1});
        assert!(document_not_loaded(FILE, &same_board).is_some());
    }

    #[test]
    fn call_control_uses_mutual_challenge_handshake() {
        use craft_automation::security::{AuthStep, ServerHandshake};
        use std::io::BufRead;

        const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            for response in [
                json!({"id": 1, "ok": true, "result": {"shapes": 2}}),
                json!({"id": 1, "ok": false, "error": "bad params"}),
            ] {
                let (stream, _) = listener.accept().unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let mut out = stream;
                let mut handshake = ServerHandshake::new();
                let mut line = String::new();
                loop {
                    line.clear();
                    reader.read_line(&mut line).unwrap();
                    let (reply, step) = handshake.reply(line.trim(), TOKEN);
                    writeln!(out, "{reply}").unwrap();
                    match step {
                        AuthStep::Authenticated => break,
                        AuthStep::Challenged => {}
                        AuthStep::Rejected => panic!("unexpected reject: {reply}"),
                    }
                }
                line.clear();
                reader.read_line(&mut line).unwrap();
                writeln!(out, "{response}").unwrap();
            }
            // Third connection: pretend to be an imposter without the token.
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut out = stream;
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let bogus = "cd".repeat(32);
            writeln!(
                out,
                "{}",
                json!({"id": 0, "ok": true, "result": {"serverNonce": bogus, "serverProof": bogus}})
            )
            .unwrap();
        });

        let ok = call_control(port, TOKEN, "doc.summary", json!({})).unwrap();
        assert_eq!(ok["shapes"], 2);
        let err = call_control(port, TOKEN, "doc.summary", json!({})).unwrap_err();
        assert_eq!(err, "bad params");
        let imposter = call_control(port, TOKEN, "doc.summary", json!({})).unwrap_err();
        assert!(imposter.contains("did not prove"), "{imposter}");
        server.join().unwrap();
    }
}
