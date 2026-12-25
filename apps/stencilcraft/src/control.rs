//! The desktop app's control channel: JSON lines on `127.0.0.1:PORT`, one line
//! per request, one line per response — the same session core the CLI's `mcp`
//! mode uses (`crates/mcp`). Agents drive the running app without window tricks.
//!
//! Classic inventory is document-independent and runs on the connection thread.
//! Standalone hardware requests obtain a live document snapshot from the UI
//! before the frame deadline and execute on the connection thread. The client
//! then receives the actual result, even if a cut lasts longer than the deadline.
//! Other requests are queued for the UI
//! thread, which runs it against the engine backing the visible canvas and hands
//! the response back. That way an agent edits the document the user is looking at,
//! undo history and all, instead of a private copy.
//!
//! With the screen locked or the window hidden no frames run, so the socket thread
//! waits at most [`REQUEST_TIMEOUT`] and then answers with [`NO_FRAMES_ERROR`];
//! `app.screenshot` instead falls back to rendering the last document the window
//! published ([`Jobs::publish`]), which needs no presented frame.

#[cfg(test)]
use std::io::BufRead;
#[cfg(not(target_arch = "wasm32"))]
use std::io::{BufReader, Write};
#[cfg(not(target_arch = "wasm32"))]
use std::net::{TcpListener, TcpStream};
#[cfg(not(target_arch = "wasm32"))]
use std::sync::mpsc;
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

#[cfg(not(target_arch = "wasm32"))]
use craft_automation::security::{
    AUTH_DEADLINE, AuthDeadlineStream, AuthStep, ConnectionLimiter, IO_TIMEOUT, MAX_CONNECTIONS,
    MAX_REQUEST_BYTES, ServerHandshake, repeat_auth_reply,
};
use stencilcraft_doc::Document;

/// How long the socket thread waits for the UI thread before giving up.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

/// The error a request gets when the UI thread does not pick it up in time.
pub const NO_FRAMES_ERROR: &str = "the window is not drawing frames (screen locked, minimized or covered); try again when it is visible";

/// Resolution of the headless `app.screenshot` fallback render.
const FALLBACK_DPI: f64 = 96.0;

/// The document and cancellation flag for a hardware request accepted by the editor.
pub struct HardwareWork {
    pub doc: Document,
    pub cancel: Arc<std::sync::atomic::AtomicBool>,
    /// Dropping this releases the editor's busy state on its next frame.
    pub done: Sender<()>,
}

/// One control request waiting for the UI thread.
pub struct Job {
    pub line: String,
    pub reply: Sender<String>,
    pub hardware: Option<Sender<Result<HardwareWork, String>>>,
    /// After this the socket thread has already answered with a timeout.
    deadline: Instant,
}

/// The receiving half of the control queue, drained once per frame by the app.
pub struct Jobs {
    rx: Receiver<Job>,
    /// The port actually bound (useful when the caller asked for `0`).
    port: u16,
    /// The document as of the last frame, for the headless screenshot fallback.
    snapshot: Arc<Mutex<Document>>,
}

impl Jobs {
    /// Next queued request, if any. Never blocks: the UI thread has a window to
    /// keep responsive. Requests the socket thread already timed out are dropped,
    /// so a late edit is not applied after the agent was told it failed.
    pub fn try_recv(&self) -> Option<Job> {
        loop {
            let job = self.rx.try_recv().ok()?;
            if Instant::now() < job.deadline {
                return Some(job);
            }
        }
    }

    /// Record the document on screen for the screenshot fallback (only clones
    /// when it changed since the last call).
    pub fn publish(&self, doc: &Document) {
        if let Ok(mut snapshot) = self.snapshot.lock()
            && *snapshot != *doc
        {
            *snapshot = doc.clone();
        }
    }

    /// The listening port.
    pub fn port(&self) -> u16 {
        self.port
    }
}

/// Serve the control port in background threads for the life of the process.
/// Failures to bind are reported to stderr (the app keeps running; agents read
/// the message and pick another port, matching the Crafting Apps convention).
///
/// `notify` is called whenever a request is queued, so an idle app wakes up and
/// applies it.
///
/// Every connection must authenticate with `token` (see
/// `craft_automation::security::ServerHandshake`) before any request is read as a
/// control request: the port is on loopback, but any local process and any web page
/// the user opens can reach it, and the control methods read and write files and drive
/// the cutter. At most [`MAX_CONNECTIONS`] connections are served at once.
#[cfg(not(target_arch = "wasm32"))]
pub fn serve(port: u16, token: String, notify: impl Fn() + Send + Sync + 'static) -> Option<Jobs> {
    serve_with_deadlines(port, token, REQUEST_TIMEOUT, AUTH_DEADLINE, notify)
}

/// [`serve`] with a chosen wait for the UI thread (tests use a short one).
#[cfg(all(test, not(target_arch = "wasm32")))]
fn serve_with_timeout(
    port: u16,
    token: String,
    timeout: Duration,
    notify: impl Fn() + Send + Sync + 'static,
) -> Option<Jobs> {
    serve_with_deadlines(port, token, timeout, AUTH_DEADLINE, notify)
}

/// [`serve`] with chosen UI-wait and handshake deadlines.
#[cfg(not(target_arch = "wasm32"))]
fn serve_with_deadlines(
    port: u16,
    token: String,
    timeout: Duration,
    auth_deadline: Duration,
    notify: impl Fn() + Send + Sync + 'static,
) -> Option<Jobs> {
    let address = format!("127.0.0.1:{port}");
    let listener = match TcpListener::bind(&address) {
        Ok(l) => l,
        Err(e) => {
            eprintln!("control: could not bind {address}: {e} (pick another port)");
            return None;
        }
    };
    let port = listener.local_addr().map(|a| a.port()).unwrap_or(port);
    eprintln!("control: listening on 127.0.0.1:{port}");
    let (tx, rx) = mpsc::channel();
    let notify: Arc<dyn Fn() + Send + Sync> = Arc::new(notify);
    let snapshot = Arc::new(Mutex::new(Document::default()));
    let shared = Arc::clone(&snapshot);
    let token: Arc<str> = Arc::from(token);
    let limiter = ConnectionLimiter::new(MAX_CONNECTIONS);
    std::thread::spawn(move || {
        for incoming in listener.incoming() {
            match incoming {
                Ok(mut stream) => {
                    let Some(permit) = limiter.try_acquire() else {
                        let _ = stream.set_write_timeout(Some(auth_deadline.min(IO_TIMEOUT)));
                        let _ = writeln!(
                            stream,
                            "{}",
                            serde_json::json!({"id": null, "ok": false, "error": "connection limit reached"})
                        );
                        continue;
                    };
                    handle_connection(
                        stream,
                        tx.clone(),
                        Arc::clone(&notify),
                        Arc::clone(&shared),
                        Arc::clone(&token),
                        permit,
                        timeout,
                        auth_deadline,
                    );
                }
                Err(e) => {
                    eprintln!("control: accept failed: {e}");
                    return;
                }
            }
        }
    });
    Some(Jobs { rx, port, snapshot })
}

/// The browser build has no sockets: the control server only exists on desktop.
#[cfg(target_arch = "wasm32")]
pub fn serve(
    _port: u16,
    _token: String,
    _notify: impl Fn() + Send + Sync + 'static,
) -> Option<Jobs> {
    None
}

fn hardware_command(value: &serde_json::Value) -> Option<&str> {
    let params = &value["params"];
    let command = match value["method"].as_str()? {
        "command.execute" => &params["command"],
        "tools/call" if params["name"] == "command_execute" => &params["arguments"]["command"],
        _ => return None,
    };
    command
        .as_str()
        .filter(|name| name.starts_with("hardware."))
}

fn classic_inventory(value: &serde_json::Value) -> bool {
    hardware_command(value) == Some("hardware.bluetooth_classic_devices")
}

/// Reads frames until the connection has authenticated with `token`. Nothing but the
/// handshake is answered before that, a line is capped at [`MAX_REQUEST_BYTES`], and the
/// whole sign-in must finish before `reader`'s [`AuthDeadlineStream`] deadline expires, even
/// if the client trickles bytes slowly. `false`: the connection must close.
#[cfg(not(target_arch = "wasm32"))]
fn authenticate(
    reader: &mut BufReader<AuthDeadlineStream>,
    out: &mut TcpStream,
    token: &str,
) -> bool {
    let mut handshake = ServerHandshake::new();
    let mut line = String::new();
    loop {
        match craft_automation::security::read_bounded_line(reader, &mut line, MAX_REQUEST_BYTES) {
            Ok(craft_automation::security::LineRead::Line) => {}
            _ => return false,
        }
        let (reply, step) = handshake.reply(line.trim_end(), token);
        if writeln!(out, "{reply}").is_err() {
            return false;
        }
        match step {
            AuthStep::Authenticated => {
                return reader.get_mut().authenticated().is_ok()
                    && out.set_write_timeout(Some(IO_TIMEOUT)).is_ok();
            }
            AuthStep::Challenged => {}
            AuthStep::Rejected => return false,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::too_many_arguments)]
fn handle_connection(
    stream: TcpStream,
    jobs: Sender<Job>,
    notify: Arc<dyn Fn() + Send + Sync>,
    snapshot: Arc<Mutex<Document>>,
    token: Arc<str>,
    permit: craft_automation::security::ConnectionPermit,
    timeout: Duration,
    auth_deadline: Duration,
) {
    std::thread::spawn(move || {
        // Held for the life of the connection: dropping it frees the slot.
        let _permit = permit;
        let mut reader = BufReader::new(match stream.try_clone() {
            Ok(s) => AuthDeadlineStream::new(s, auth_deadline),
            Err(e) => {
                eprintln!("control: clone failed: {e}");
                return;
            }
        });
        let mut out = stream;
        if out
            .set_write_timeout(Some(auth_deadline.min(IO_TIMEOUT)))
            .is_err()
        {
            return;
        }
        if !authenticate(&mut reader, &mut out, &token) {
            return;
        }
        loop {
            let bytes = match craft_jsonrpc::read_line(
                &mut reader,
                craft_jsonrpc::Limits::default().max_message_bytes,
            ) {
                Ok(None) => return,
                Ok(Some(bytes)) => bytes,
                Err(craft_jsonrpc::LineError::TooLong) => {
                    let error = craft_jsonrpc::error_response(
                        serde_json::Value::Null,
                        craft_jsonrpc::RpcError::new(-32600, "Invalid Request"),
                    );
                    let _ = writeln!(out, "{error}");
                    return;
                }
                Err(e) => {
                    eprintln!("control: read failed: {e}");
                    return;
                }
            };
            let line = match String::from_utf8(bytes) {
                Ok(line) => line,
                Err(_) => {
                    if writeln!(out, "{}", craft_jsonrpc::parse_error_response()).is_err() {
                        return;
                    }
                    continue;
                }
            };
            if line.trim().is_empty() {
                continue;
            }
            if let Some(reply) = repeat_auth_reply(&line) {
                if writeln!(out, "{reply}").is_err() {
                    return;
                }
                continue;
            }
            let (reply, answered) = mpsc::channel();
            let request = line;
            let value = serde_json::from_str::<serde_json::Value>(&request).ok();
            // BlueZ may block. Only standalone discovery is independent of editor state.
            if value.as_ref().is_some_and(classic_inventory) {
                match stencilcraft_mcp::Session::new().handle_stdio_line(&request) {
                    Ok(Some(response)) => {
                        if writeln!(out, "{response}").is_err() {
                            return;
                        }
                    }
                    Ok(None) => {}
                    Err(_) => return,
                }
                continue;
            }
            let hardware = value.as_ref().and_then(hardware_command).is_some();
            // The UI must never wait for notify() to finish on the socket thread.
            let (offer, accepted) = mpsc::channel();
            if jobs
                .send(Job {
                    hardware: hardware.then_some(offer),
                    line: request.clone(),
                    reply,
                    deadline: Instant::now() + timeout,
                })
                .is_err()
            {
                eprintln!("control: the app is no longer accepting requests");
                return;
            }
            notify();
            let response = if hardware {
                match accepted.recv_timeout(timeout) {
                    Ok(Ok(work)) => {
                        let engine = stencilcraft_engine::Engine::new(work.doc);
                        let mut session = stencilcraft_mcp::Session::with_engine(engine)
                            .with_hardware_cancel(work.cancel);
                        let result = session.handle_stdio_line(&request);
                        drop(work.done);
                        notify();
                        match result {
                            Ok(response) => response.unwrap_or_default(),
                            Err(_) => return,
                        }
                    }
                    Ok(Err(error)) => error,
                    Err(_) => {
                        // Discard even a racing snapshot before answering the caller.
                        // Wake the editor to release its busy flag if it already sent one.
                        drop(accepted);
                        notify();
                        no_frame_answer(value.as_ref(), &snapshot)
                    }
                }
            } else {
                match answered.recv_timeout(timeout) {
                    Ok(response) => response,
                    Err(mpsc::RecvTimeoutError::Timeout) => {
                        no_frame_answer(value.as_ref(), &snapshot)
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            };
            if response.is_empty() {
                continue;
            }
            if let Err(e) = writeln!(out, "{response}") {
                eprintln!("control: write failed: {e}");
                return;
            }
        }
    });
}

fn rpc_error(value: &serde_json::Value, message: &str) -> String {
    craft_jsonrpc::process(
        value,
        stencilcraft_mcp::rpc_limits(),
        |_| Err(craft_jsonrpc::RpcError::new(-32000, message)),
        |_| {},
    )
    .unwrap_or_else(|_| {
        Some(craft_jsonrpc::error_response(
            serde_json::Value::Null,
            craft_jsonrpc::RpcError::new(-32600, "Invalid Request"),
        ))
    })
    .map(|reply| reply.to_string())
    .unwrap_or_default()
}

pub(super) fn hardware_busy(line: &str) -> String {
    let message = "A cutter job is in progress.";
    if let Ok(value) = serde_json::from_str::<serde_json::Value>(line)
        && value.get("jsonrpc").is_some()
    {
        return rpc_error(&value, message);
    }
    super::control_document_error(line, message)
}

/// The answer to a request the UI thread did not pick up in time: `app.screenshot`
/// renders the last published document headlessly, everything else gets
/// [`NO_FRAMES_ERROR`].
fn no_frame_answer(request: Option<&serde_json::Value>, snapshot: &Mutex<Document>) -> String {
    let screenshot = request
        .filter(|v| v.get("method").and_then(|m| m.as_str()) == Some("app.screenshot"))
        .filter(|v| {
            v.get("jsonrpc").is_none()
                || craft_jsonrpc::request(v, stencilcraft_mcp::rpc_limits()).is_some_and(
                    |request| {
                        request.id.is_some()
                            && request.params.is_none_or(serde_json::Value::is_object)
                    },
                )
        })
        .and_then(|v| v.pointer("/params/path"))
        .and_then(|p| p.as_str());
    if let Some(value) = request
        && (value.is_array() || value.get("jsonrpc").is_some())
        && screenshot.is_none()
    {
        return rpc_error(value, NO_FRAMES_ERROR);
    }
    let id = request
        .and_then(|v| v.get("id"))
        .cloned()
        .unwrap_or_default();
    let Some(path) = screenshot else {
        return serde_json::json!({"id": id, "ok": false, "error": NO_FRAMES_ERROR}).to_string();
    };
    let doc = match snapshot.lock() {
        Ok(doc) => doc.clone(),
        Err(poisoned) => poisoned.into_inner().clone(),
    };
    let rendered = stencilcraft_import::render(&doc, FALLBACK_DPI)
        .map_err(|e| e.to_string())
        .and_then(|img| {
            let size = [img.width(), img.height()];
            craft_raster_codecs::common::encode_for_path(path, &img)
                .map_err(|e| format!("screenshot: {path}: {e}"))
                .and_then(|bytes| {
                    std::fs::write(path, bytes).map_err(|e| format!("screenshot: {path}: {e}"))
                })
                .map(|()| size)
        });
    match rendered {
        Ok(size) => serde_json::json!({"id": id, "ok": true, "result": {
            "path": path, "size": size, "source": "render", "dpi": FALLBACK_DPI,
        }}),
        Err(e) => serde_json::json!({"id": id, "ok": false,
            "error": format!("{NO_FRAMES_ERROR}; headless render failed: {e}")}),
    }
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    /// A connection that has signed in with the one-frame `auth`, and its reader.
    fn signed_in(port: u16) -> (TcpStream, BufReader<TcpStream>) {
        let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("connect");
        let mut reader = BufReader::new(stream.try_clone().expect("clone"));
        writeln!(
            stream,
            r#"{{"id":0,"method":"auth","params":{{"token":"{TOKEN}"}}}}"#
        )
        .expect("write auth");
        let mut ack = String::new();
        reader.read_line(&mut ack).expect("auth reply");
        assert!(ack.contains("\"authenticated\":true"), "auth reply: {ack}");
        (stream, reader)
    }

    fn ask(port: u16, request: &str) -> String {
        let (mut stream, mut reader) = signed_in(port);
        writeln!(stream, "{request}").expect("write");
        let bytes = craft_jsonrpc::read_line(
            &mut reader,
            craft_jsonrpc::Limits::default().max_message_bytes,
        )
        .expect("bounded control reply")
        .expect("server replied");
        String::from_utf8(bytes).expect("UTF-8 reply")
    }

    #[test]
    fn a_connection_without_the_token_gets_no_control_method() {
        let jobs = serve(0, TOKEN.into(), || {}).expect("bind");
        for first in [
            r#"{"id":1,"method":"doc.summary"}"#.to_string(),
            r#"{"id":1,"method":"auth","params":{"token":"ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff"}}"#.to_string(),
        ] {
            let mut stream = TcpStream::connect(("127.0.0.1", jobs.port())).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            // Pipeline the two lines in one write before the server closes.
            let second = r#"{"id":2,"method":"doc.summary"}"#;
            stream.write_all(format!("{first}\n{second}\n").as_bytes()).unwrap();
            let mut reader = BufReader::new(stream);
            let mut reply = String::new();
            reader.read_line(&mut reply).unwrap();
            assert!(reply.contains("authentication required"), "reply: {reply}");
            let mut rest = String::new();
            // A close with unread pipelined bytes may produce RST instead of FIN.
            let end = reader.read_line(&mut rest);
            assert!(rest.is_empty() && (matches!(end, Ok(0)) ||
                matches!(&end, Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset)),
                "expected connection close, got {end:?}: {rest}");
        }
        assert!(
            jobs.try_recv().is_none(),
            "an unauthenticated line reached the editor"
        );
    }

    #[test]
    fn a_http_post_from_a_web_page_cannot_reach_the_editor() {
        let jobs = serve(0, TOKEN.into(), || {}).expect("bind");
        let mut stream = TcpStream::connect(("127.0.0.1", jobs.port())).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let body = r#"{"id":1,"method":"doc.save","params":{"path":"/tmp/x"}}"#;
        write!(
            stream,
            "POST / HTTP/1.1\r\nHost: 127.0.0.1\r\nContent-Length: {}\r\n\r\n{body}\n",
            body.len()
        )
        .unwrap();
        let mut sink = String::new();
        let _ = BufReader::new(stream).read_line(&mut sink);
        assert!(jobs.try_recv().is_none());
    }

    #[test]
    fn hardware_is_run_by_the_connection_after_receiving_the_visible_document() {
        let (notice, queued) = mpsc::channel();
        let jobs = serve(0, TOKEN.into(), move || {
            let _ = notice.send(());
        })
        .unwrap();
        let port = jobs.port();
        let mut app = crate::StencilApp::new(None);
        app.send.model = "cameo-5";
        app.mat = stencilcraft_machine::Mat::Cameo12x24;
        let command = app.cut_command(false);
        let request = serde_json::json!({"id":42,"method":"command.execute","params":command});
        let client = std::thread::spawn(move || ask(port, &request.to_string()));
        queued.recv_timeout(Duration::from_secs(5)).unwrap();
        let job = jobs.try_recv().unwrap();
        let (done, finished) = mpsc::channel();
        let doc = crate::machine_menu::test_cut_document((304.8, 304.8)).unwrap();
        let work = HardwareWork {
            doc,
            cancel: Arc::default(),
            done,
        };
        assert!(job.hardware.unwrap().send(Ok(work)).is_ok());
        let reply: serde_json::Value = serde_json::from_str(&client.join().unwrap()).unwrap();
        assert_eq!(reply["id"], 42);
        assert_eq!(reply["result"]["Hardware"]["sent"], false, "{reply}");
        assert!(matches!(
            finished.try_recv(),
            Err(mpsc::TryRecvError::Disconnected)
        ));
    }

    #[test]
    fn editor_reserves_the_cutter_until_the_connection_finishes() {
        let (notice, queued) = mpsc::channel();
        let jobs = serve(0, TOKEN.into(), move || {
            let _ = notice.send(());
        })
        .unwrap();
        let port = jobs.port();
        let mut app = crate::StencilApp::new(None);
        app.control_jobs = Some(jobs);
        app.send.model = "cameo-5";
        app.mat = stencilcraft_machine::Mat::Cameo12x24;
        app.engine.doc = crate::machine_menu::test_cut_document((304.8, 304.8)).unwrap();
        let request =
            serde_json::json!({"id":42,"method":"command.execute","params":app.cut_command(false)});
        let client = std::thread::spawn(move || ask(port, &request.to_string()));
        queued.recv_timeout(Duration::from_secs(5)).unwrap();
        let ctx = crate::egui::Context::default();
        app.drain_control_requests(&ctx);
        assert!(app.send.busy);
        let reply: serde_json::Value = serde_json::from_str(&client.join().unwrap()).unwrap();
        assert_eq!(reply["result"]["Hardware"]["sent"], false, "{reply}");
        app.drain_control_requests(&ctx);
        assert!(!app.send.busy);
    }

    #[test]
    fn mcp_cut_uses_the_worker_and_is_rejected_inside_an_editor_batch() {
        let mut app = crate::StencilApp::new(None);
        app.send.model = "cameo-5";
        app.mat = stencilcraft_machine::Mat::Cameo12x24;
        let request = serde_json::json!({
            "jsonrpc":"2.0", "method":"tools/call", "id":42,
            "params":{"name":"command_execute","arguments":app.cut_command(false)}
        });
        assert_eq!(hardware_command(&request), Some("hardware.cut"));
        let doc = crate::machine_menu::test_cut_document((304.8, 304.8)).unwrap();
        let cancel = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let mut worker =
            stencilcraft_mcp::Session::with_engine(stencilcraft_engine::Engine::new(doc))
                .with_hardware_cancel(cancel.clone());
        let reply = worker
            .handle_stdio_line(&request.to_string())
            .unwrap()
            .unwrap();
        let result: serde_json::Value = serde_json::from_str(&reply).unwrap();
        assert_eq!(result["result"]["isError"], false, "{reply}");
        cancel.store(true, std::sync::atomic::Ordering::Relaxed);
        let cancelled = worker
            .handle_stdio_line(&request.to_string())
            .unwrap()
            .unwrap();
        let result: serde_json::Value = serde_json::from_str(&cancelled).unwrap();
        assert_eq!(result["result"]["isError"], true, "{cancelled}");
        assert!(
            cancelled.contains("cancelled before sending"),
            "{cancelled}"
        );
        let mut editor = stencilcraft_mcp::Session::new().on_editor_thread();
        let batch = serde_json::json!([request,{"id":43,"jsonrpc":"2.0","method":"ping"}]);
        let reply = editor
            .handle_stdio_line(&batch.to_string())
            .unwrap()
            .unwrap();
        let result: serde_json::Value = serde_json::from_str(&reply).unwrap();
        assert!(
            result[0].to_string().contains("standalone requests"),
            "{reply}"
        );
        assert_eq!(result[1]["result"], serde_json::json!({}));
    }

    #[test]
    fn busy_cutter_rejects_calls_but_keeps_notifications_silent() {
        let mut request = serde_json::json!({"jsonrpc":"2.0", "method":"tools/call",
            "params":{"name":"command_execute","arguments":{"command":"hardware.cut"}}});
        assert!(hardware_busy(&request.to_string()).is_empty());
        request["id"] = serde_json::json!(87);
        let reply: serde_json::Value =
            serde_json::from_str(&hardware_busy(&request.to_string())).unwrap();
        assert_eq!(reply["id"], 87);
        assert!(reply["error"]["message"].is_string());
    }

    #[test]
    fn expired_hardware_request_cannot_take_a_snapshot_later() {
        let (notice, queued) = mpsc::channel();
        let jobs = serve_with_timeout(0, TOKEN.into(), Duration::from_millis(100), move || {
            let _ = notice.send(());
        })
        .unwrap();
        let port = jobs.port();
        let client = std::thread::spawn(move || {
            ask(
                port,
                r#"{"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"command_execute","arguments":{"command":"hardware.cut"}}}"#,
            )
        });
        queued.recv_timeout(Duration::from_secs(5)).unwrap();
        let job = jobs.rx.recv().unwrap();
        let reply = client.join().unwrap();
        assert!(reply.contains(NO_FRAMES_ERROR));
        assert!(job.hardware.unwrap().send(Err("too late".into())).is_err());
    }

    #[test]
    fn classic_inventory_answers_without_an_editor_frame() {
        let jobs = serve(0, TOKEN.into(), || {}).expect("bind");
        let response = ask(
            jobs.port(),
            r#"{"id":"paired","method":"command.execute","params":{"command":"hardware.bluetooth_classic_devices"}}"#,
        );
        let value: serde_json::Value = serde_json::from_str(&response).expect("json");
        assert_eq!(value["id"], "paired");
        // A host without Bluetooth can return a backend error, but never a UI timeout.
        assert_ne!(value["error"], NO_FRAMES_ERROR);
        assert!(
            value["result"]["Hardware"]["bluetooth_devices"].is_array()
                || value["error"].is_string()
        );
        assert!(!classic_inventory(
            &serde_json::json!({"method":"tools/call","params":{"name":"command_execute","arguments":{"command":"hardware.cut"}}})
        ));
    }

    #[test]
    fn unanswered_requests_time_out_with_their_id() {
        let jobs =
            serve_with_timeout(0, TOKEN.into(), Duration::from_millis(200), || {}).expect("bind");
        let started = Instant::now();
        let response = ask(jobs.port(), r#"{"id":"q7","method":"doc.summary"}"#);
        let waited = started.elapsed();
        assert!(waited >= Duration::from_millis(200), "{waited:?}");
        assert!(waited < Duration::from_secs(5), "{waited:?}");
        let value: serde_json::Value = serde_json::from_str(&response).expect("json");
        assert_eq!(value["id"], "q7");
        assert_eq!(value["ok"], false);
        assert_eq!(value["error"], NO_FRAMES_ERROR);
        // The stale request is not handed to a UI thread that wakes up late.
        assert!(jobs.try_recv().is_none());
    }

    #[test]
    fn timed_out_jsonrpc_batches_keep_ids_and_omit_notifications() {
        let snapshot = Mutex::new(Document::default());
        let batch = serde_json::json!([
            {"jsonrpc":"2.0", "id":"a", "method":"ping"},
            {"jsonrpc":"2.0", "method":"notifications/initialized"},
            {"jsonrpc":"2.0", "id":2, "method":"ping"}
        ]);
        let reply: serde_json::Value =
            serde_json::from_str(&no_frame_answer(Some(&batch), &snapshot)).unwrap();
        assert_eq!(reply.as_array().unwrap().len(), 2);
        assert_eq!(reply[0]["id"], "a");
        assert_eq!(reply[1]["id"], 2);
        assert_eq!(reply[0]["error"]["code"], -32000);
        let notification =
            serde_json::json!({"jsonrpc":"2.0", "method":"notifications/initialized"});
        assert!(no_frame_answer(Some(&notification), &snapshot).is_empty());
    }

    #[test]
    fn notification_does_not_add_a_blank_socket_response() {
        let jobs = serve(0, TOKEN.into(), || {}).unwrap();
        let (mut stream, mut reader) = signed_in(jobs.port());
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        writeln!(
            stream,
            r#"{{"jsonrpc":"2.0","method":"notifications/initialized"}}"#
        )
        .unwrap();
        writeln!(stream, r#"{{"jsonrpc":"2.0","id":1,"method":"ping"}}"#).unwrap();
        let next = || {
            let deadline = Instant::now() + Duration::from_secs(5);
            loop {
                if let Some(job) = jobs.try_recv() {
                    break job;
                }
                assert!(Instant::now() < deadline, "control job was not queued");
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        next().reply.send(String::new()).unwrap();
        next()
            .reply
            .send(r#"{"jsonrpc":"2.0","id":1,"result":{}}"#.to_string())
            .unwrap();
        let mut response = String::new();
        reader.read_line(&mut response).unwrap();
        let reply: serde_json::Value = serde_json::from_str(&response).unwrap();
        assert_eq!(reply["id"], 1);
        assert_eq!(reply["result"], serde_json::json!({}));
    }

    #[test]
    fn screenshots_fall_back_to_a_headless_render() {
        let jobs =
            serve_with_timeout(0, TOKEN.into(), Duration::from_millis(200), || {}).expect("bind");
        let mut doc = Document::default();
        doc.board.width_mm = 25.4;
        doc.board.height_mm = 50.8;
        jobs.publish(&doc);
        let dir = std::env::temp_dir().join(format!("stencilcraft-ctl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join("shot.png");
        let request =
            serde_json::json!({"id": 3, "method": "app.screenshot", "params": {"path": path}});
        let response = ask(jobs.port(), &request.to_string());
        let value: serde_json::Value = serde_json::from_str(&response).expect("json");
        assert_eq!(value["ok"], true, "{response}");
        assert_eq!(value["id"], 3);
        assert_eq!(value["result"]["source"], "render");
        let bytes = std::fs::read(&path).expect("png written");
        let img = craft_raster_codecs::common::decode_rgba(
            &bytes,
            craft_raster_codecs::common::DecodeLimits::default(),
        )
        .expect("png decodes");
        assert_eq!((img.width(), img.height()), (96, 192));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn requests_reach_the_queue_and_answers_come_back() {
        let jobs = serve(0, TOKEN.into(), || {}).expect("bind an ephemeral port");
        let port = jobs.port();
        let client = std::thread::spawn(move || ask(port, r#"{"id":1}"#));

        // Play the UI thread: pick the request up off the queue and answer it.
        let deadline = Instant::now() + Duration::from_secs(5);
        let job = loop {
            if let Some(job) = jobs.try_recv() {
                break job;
            }
            assert!(Instant::now() < deadline, "no request reached the queue");
            std::thread::sleep(Duration::from_millis(5));
        };
        let received = job.line.clone();
        job.reply
            .send(r#"{"id":1,"ok":true}"#.to_string())
            .expect("send the answer");

        assert!(received.contains("\"id\""), "request line: {received}");
        let response = client.join().expect("client thread");
        assert!(response.contains("\"ok\":true"), "response: {response}");
    }

    #[test]
    fn challenge_handshake_authenticates_and_rejects_repeat_auth() {
        use craft_automation::security::{
            AUTH_METHOD, CHALLENGE_METHOD, ProofRole, generate_nonce, handshake_proof,
            proof_matches,
        };
        let jobs = serve(0, TOKEN.into(), || {}).expect("bind");
        let mut stream = TcpStream::connect(("127.0.0.1", jobs.port())).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());

        let client_nonce = generate_nonce().unwrap();
        writeln!(
            stream,
            "{}",
            serde_json::json!({"id": 1, "method": CHALLENGE_METHOD, "params": {"clientNonce": client_nonce}})
        )
        .unwrap();
        let bytes = craft_jsonrpc::read_line(&mut reader, MAX_REQUEST_BYTES)
            .expect("bounded challenge")
            .expect("challenge reply");
        let challenge: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(challenge["ok"], true, "{challenge}");
        let mut reply = String::new();
        let server_nonce = challenge["result"]["serverNonce"].as_str().unwrap();
        let server_proof = challenge["result"]["serverProof"].as_str().unwrap();
        assert!(proof_matches(
            TOKEN,
            ProofRole::Server,
            &client_nonce,
            server_nonce,
            server_proof
        ));

        let proof = handshake_proof(TOKEN, ProofRole::Client, &client_nonce, server_nonce).unwrap();
        writeln!(
            stream,
            "{}",
            serde_json::json!({"id": 2, "method": AUTH_METHOD, "params": {"proof": proof}})
        )
        .unwrap();
        reply.clear();
        reader.read_line(&mut reply).unwrap();
        assert!(reply.contains("\"authenticated\":true"), "{reply}");

        // A repeat auth or challenge after sign-in gets "already authenticated" without reaching the editor.
        writeln!(
            stream,
            r#"{{"id":3,"method":"auth","params":{{"token":"{TOKEN}"}}}}"#
        )
        .unwrap();
        reply.clear();
        reader.read_line(&mut reply).unwrap();
        assert!(reply.contains("already authenticated"), "{reply}");
        assert!(jobs.try_recv().is_none());

        // Normal requests still work on the same connection afterward.
        writeln!(stream, r#"{{"id":4,"method":"doc.summary"}}"#).unwrap();
        let deadline = Instant::now() + Duration::from_secs(5);
        let job = loop {
            if let Some(job) = jobs.try_recv() {
                break job;
            }
            assert!(Instant::now() < deadline, "request was not queued");
            std::thread::sleep(Duration::from_millis(5));
        };
        job.reply
            .send(r#"{"id":4,"ok":true,"result":{}}"#.to_string())
            .unwrap();
        reply.clear();
        reader.read_line(&mut reply).unwrap();
        assert!(reply.contains("\"id\":4"), "{reply}");
    }

    #[test]
    fn slow_trickle_handshake_closes_at_auth_deadline() {
        let auth_deadline = Duration::from_millis(150);
        let jobs = serve_with_deadlines(0, TOKEN.into(), REQUEST_TIMEOUT, auth_deadline, || {})
            .expect("bind");
        let started = Instant::now();
        let mut stream = TcpStream::connect(("127.0.0.1", jobs.port())).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let mut reader = BufReader::new(stream.try_clone().unwrap());

        // Trickle one byte every 35 ms without a newline so a per-read timeout would keep resetting.
        let writer = std::thread::spawn(move || {
            for _ in 0..100 {
                if stream.write_all(b"{").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(35));
            }
        });

        let mut reply = String::new();
        let read_result = reader.read_line(&mut reply);
        let elapsed = started.elapsed();
        let _ = writer.join();
        assert!(
            reply.is_empty()
                && (matches!(read_result, Ok(0))
                    || matches!(&read_result, Err(e) if e.kind() == std::io::ErrorKind::ConnectionReset)),
            "trickling client must be disconnected: {read_result:?}, {reply:?}"
        );
        assert!(
            elapsed < Duration::from_secs(2),
            "trickling client held slot past auth deadline: {elapsed:?}"
        );
        assert!(jobs.try_recv().is_none());
    }

    #[test]
    fn connection_limit_rejects_excess_and_recovers_when_slot_frees() {
        let jobs = serve(0, TOKEN.into(), || {}).expect("bind");
        let port = jobs.port();
        let mut held: Vec<(TcpStream, BufReader<TcpStream>)> =
            (0..MAX_CONNECTIONS).map(|_| signed_in(port)).collect();

        // The next connection past MAX_CONNECTIONS is refused immediately.
        let excess = TcpStream::connect(("127.0.0.1", port)).unwrap();
        excess
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut excess_reader = BufReader::new(excess);
        let mut reply = String::new();
        excess_reader.read_line(&mut reply).unwrap();
        assert!(reply.contains("connection limit reached"), "{reply}");
        let mut eof = String::new();
        assert_eq!(excess_reader.read_line(&mut eof).unwrap(), 0);

        // Dropping one held connection releases its permit so a new client can sign in.
        held.pop();
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            let mut stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let _ = writeln!(
                stream,
                r#"{{"id":0,"method":"auth","params":{{"token":"{TOKEN}"}}}}"#
            );
            let mut ack = String::new();
            let _ = reader.read_line(&mut ack);
            if ack.contains("\"authenticated\":true") {
                break;
            }
            assert!(
                Instant::now() < deadline,
                "freed connection slot never became available: {ack}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        drop(held);
    }
}
