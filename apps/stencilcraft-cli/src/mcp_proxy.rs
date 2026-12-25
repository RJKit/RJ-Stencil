//! MCP stdio server that drives the running desktop app.
//!
//! MCP clients speak to a child process over stdin/stdout, so a desktop window can
//! never be the server itself. With `--control PORT` this mode relays: every line
//! from the client goes to the app's control socket (which runs it against the open
//! document) and the reply comes back on stdout. Without it, `mcp` keeps its own
//! headless session.

use std::io::{BufReader, Write};
use std::net::TcpStream;
use std::time::Duration;

use craft_automation::security::{
    AUTH_METHOD, AuthDeadlineStream, CHALLENGE_METHOD, IO_TIMEOUT, LineRead, MAX_REQUEST_BYTES,
    ProofRole, generate_nonce, handshake_proof, proof_matches, read_bounded_line,
};

/// How long the app has to answer the sign-in.
const SIGN_IN_TIMEOUT: Duration = Duration::from_secs(10);

/// Relay stdin/stdout to the desktop control socket on `127.0.0.1:port`, signing in with
/// `token` (the app prints it at start).
pub fn run(port: u16, token: &str) -> Result<(), String> {
    use std::io::BufWriter;
    let stdin = std::io::stdin();
    let stdout = std::io::stdout();
    let mut out = BufWriter::new(stdout.lock());
    let mut input = stdin.lock();
    while let Some(line) = crate::read_mcp_line(&mut input, &mut out)? {
        if line.trim().is_empty() {
            continue;
        }
        let wants_response = expects_response(&line);
        match forward(port, token, &line, wants_response) {
            Ok(Some(response)) => {
                writeln!(out, "{response}").map_err(|e| format!("mcp: write: {e}"))?;
                out.flush().map_err(|e| format!("mcp: flush: {e}"))?;
            }
            Ok(None) => {}
            Err(e) => {
                // A client that asked a question must still get an answer: report the
                // broken link as a protocol error instead of hanging.
                if wants_response {
                    writeln!(out, "{}", error_line(&line, &e))
                        .map_err(|write| format!("mcp: write: {write}"))?;
                    out.flush()
                        .map_err(|write| format!("mcp: flush: {write}"))?;
                }
            }
        }
    }
    Ok(())
}

/// Send one request and, when the client expects an answer, read one reply.
///
/// Each request gets its own connection: the app keeps one session per connection
/// and a proxy restart should not leave half-open state behind.
fn forward(
    port: u16,
    token: &str,
    line: &str,
    want_response: bool,
) -> Result<Option<String>, String> {
    let stream = TcpStream::connect(("127.0.0.1", port)).map_err(|e| {
        format!(
            "desktop control socket 127.0.0.1:{port} is not reachable: {e} (start the app with --control {port})"
        )
    })?;
    let mut writer = stream
        .try_clone()
        .map_err(|e| format!("desktop control socket: {e}"))?;
    let mut reader = BufReader::new(AuthDeadlineStream::new(stream, SIGN_IN_TIMEOUT));
    sign_in(&mut writer, &mut reader, token)?;
    writer
        .write_all(format!("{line}\n").as_bytes())
        .map_err(|e| format!("desktop control socket: {e}"))?;
    writer
        .flush()
        .map_err(|e| format!("desktop control socket: {e}"))?;
    if !want_response {
        return Ok(None);
    }
    let bytes = craft_jsonrpc::read_line(
        &mut reader,
        craft_jsonrpc::Limits::default().max_message_bytes,
    )
    .map_err(|e| format!("desktop control socket: {e}"))?
    .unwrap_or_default();
    let response = String::from_utf8(bytes).map_err(|e| format!("desktop control socket: {e}"))?;
    if response.trim().is_empty() {
        return Err("the app closed the control connection without answering".to_string());
    }
    Ok(Some(response.trim_end().to_string()))
}

/// The challenge handshake: the token never crosses the socket, and the app proves it holds
/// the token before the proof of ours is sent, so a process that merely took the port learns
/// nothing. Both rounds share the [`SIGN_IN_TIMEOUT`] deadline via [`AuthDeadlineStream`] and
/// bound each reply to [`MAX_REQUEST_BYTES`].
fn sign_in(
    writer: &mut TcpStream,
    reader: &mut BufReader<AuthDeadlineStream>,
    token: &str,
) -> Result<(), String> {
    let io = |e: std::io::Error| format!("desktop control socket: {e}");
    writer
        .set_write_timeout(Some(SIGN_IN_TIMEOUT))
        .map_err(io)?;
    let client_nonce = generate_nonce().map_err(|e| e.to_string())?;
    let mut round_trip = |method: &str,
                          params: serde_json::Value|
     -> Result<serde_json::Value, String> {
        let request = serde_json::json!({"id": 1, "method": method, "params": params});
        writeln!(writer, "{request}").map_err(io)?;
        writer.flush().map_err(io)?;
        let mut reply = String::new();
        match read_bounded_line(reader, &mut reply, MAX_REQUEST_BYTES).map_err(io)? {
            LineRead::Line => {}
            LineRead::TooLong => {
                return Err("desktop control socket: sign-in reply exceeded the size limit".into());
            }
            LineRead::Eof => {
                return Err("desktop control socket: the app did not answer the sign-in".into());
            }
        }
        let reply: serde_json::Value = serde_json::from_str(reply.trim_end()).map_err(|_| {
            "desktop control socket: the app did not answer the sign-in".to_string()
        })?;
        if reply.get("ok").and_then(serde_json::Value::as_bool) == Some(true) {
            Ok(reply.get("result").cloned().unwrap_or_default())
        } else {
            let why = reply.get("error").and_then(serde_json::Value::as_str);
            let reason = why.unwrap_or("no reason given");
            if why == Some("authentication required") {
                Err(format!(
                    "desktop control socket refused the sign-in: {reason} (pass the generated token printed at app start, the supplied token, or the token file via --control-token / --control-token-file)"
                ))
            } else {
                Err(format!(
                    "desktop control socket refused the sign-in: {reason}"
                ))
            }
        }
    };
    let challenge = round_trip(
        CHALLENGE_METHOD,
        serde_json::json!({"clientNonce": client_nonce}),
    )?;
    let field = |name: &str| {
        challenge
            .get(name)
            .and_then(|v| v.as_str())
            .unwrap_or_default()
            .to_owned()
    };
    let (server_nonce, server_proof) = (field("serverNonce"), field("serverProof"));
    if !proof_matches(
        token,
        ProofRole::Server,
        &client_nonce,
        &server_nonce,
        &server_proof,
    ) {
        return Err("desktop control socket did not prove it holds the control token".into());
    }
    let proof = handshake_proof(token, ProofRole::Client, &client_nonce, &server_nonce)
        .map_err(|e| e.to_string())?;
    round_trip(AUTH_METHOD, serde_json::json!({"proof": proof}))?;
    // Lift the sign-in deadline; tool requests (e.g. hardware cuts) wait for the app's own deadline.
    reader.get_mut().authenticated().map_err(io)?;
    writer.set_read_timeout(None).map_err(io)?;
    writer.set_write_timeout(Some(IO_TIMEOUT)).map_err(io)?;
    Ok(())
}

/// Does this line need a reply? JSON-RPC requests carry an `id`; notifications do
/// not. Anything unparseable gets an answer so the client is never left waiting.
fn expects_response(line: &str) -> bool {
    let limits = stencilcraft_mcp::rpc_limits();
    let Ok(value) = craft_jsonrpc::parse_json(line.as_bytes(), limits) else {
        return true;
    };
    if value.is_object() && value.get("jsonrpc").is_none() {
        return true;
    }
    craft_jsonrpc::process(&value, limits, |_| Ok(serde_json::Value::Null), |_| {})
        .map_or(true, |response| response.is_some())
}

/// Build the protocol-appropriate error for a request that could not be forwarded.
fn error_line(request: &str, message: &str) -> String {
    let limits = stencilcraft_mcp::rpc_limits();
    let value = match craft_jsonrpc::parse_json(request.as_bytes(), limits) {
        Ok(value) => value,
        Err(craft_jsonrpc::ParseError::InvalidJson) => {
            return craft_jsonrpc::parse_error_response().to_string();
        }
        Err(_) => {
            return craft_jsonrpc::error_response(
                serde_json::Value::Null,
                craft_jsonrpc::RpcError::new(-32600, "Invalid Request"),
            )
            .to_string();
        }
    };
    if value.is_object() && value.get("jsonrpc").is_none() {
        let id = value.get("id").cloned().unwrap_or(serde_json::Value::Null);
        return serde_json::json!({ "id": id, "ok": false, "error": message }).to_string();
    }
    craft_jsonrpc::process(
        &value,
        limits,
        |_| Err(craft_jsonrpc::RpcError::new(-32000, message)),
        |_| {},
    )
    .ok()
    .flatten()
    .unwrap_or_else(|| {
        craft_jsonrpc::error_response(
            serde_json::Value::Null,
            craft_jsonrpc::RpcError::new(-32600, "Invalid Request"),
        )
    })
    .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_utf8_gets_parse_error_and_next_line_is_read() {
        let mut input = BufReader::with_capacity(2, std::io::Cursor::new(b"\xff\n{}\n"));
        let mut output = Vec::new();
        assert_eq!(
            crate::read_mcp_line(&mut input, &mut output)
                .unwrap()
                .as_deref(),
            Some("{}")
        );
        let reply: serde_json::Value = serde_json::from_slice(&output).unwrap();
        assert_eq!(reply["error"]["code"], -32700);
        assert!(
            crate::read_mcp_line(&mut input, &mut output)
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn requests_need_answers_and_notifications_do_not() {
        assert!(expects_response(
            r#"{"jsonrpc":"2.0","id":1,"method":"ping"}"#
        ));
        assert!(expects_response(
            r#"{"jsonrpc":"2.0","id":"abc","method":"tools/list"}"#
        ));
        assert!(!expects_response(
            r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#
        ));
        assert!(expects_response(r#"{"id":3,"method":"doc.summary"}"#));
        assert!(
            expects_response("not json"),
            "unparseable input still answers"
        );
        assert!(expects_response(
            r#"[{"jsonrpc":"2.0","method":"notifications/initialized"},{"jsonrpc":"2.0","id":9,"method":"ping"}]"#
        ));
        assert!(expects_response(
            r#"[{"jsonrpc":"2.0","method":"notifications/initialized"},42]"#
        ));
        assert!(
            expects_response(r#"{"method":"doc.summary"}"#),
            "legacy calls always get a reply"
        );
        assert!(!expects_response(
            r#"[{"jsonrpc":"2.0","method":"notifications/initialized"}]"#
        ));
    }

    #[test]
    fn errors_match_the_envelope_style() {
        let rpc = error_line(r#"{"jsonrpc":"2.0","id":4,"method":"ping"}"#, "down");
        let value: serde_json::Value = serde_json::from_str(&rpc).unwrap();
        assert_eq!(value["id"], 4);
        assert_eq!(value["error"]["code"], -32000);
        assert_eq!(value["error"]["message"], "down");

        let legacy = error_line(r#"{"id":7,"method":"doc.summary"}"#, "down");
        let value: serde_json::Value = serde_json::from_str(&legacy).unwrap();
        assert_eq!(value["id"], 7);
        assert_eq!(value["ok"], false);
        assert_eq!(value["error"], "down");

        let batch = error_line(
            r#"[{"jsonrpc":"2.0","id":"a","method":"ping"},{"jsonrpc":"2.0","method":"notifications/initialized"},{"jsonrpc":"2.0","id":2,"method":"ping"}]"#,
            "down",
        );
        let value: serde_json::Value = serde_json::from_str(&batch).unwrap();
        assert_eq!(value.as_array().unwrap().len(), 2);
        assert_eq!(value[0]["id"], "a");
        assert_eq!(value[1]["id"], 2);
        assert_eq!(value[0]["error"]["code"], -32000);
    }

    const TEST_TOKEN: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn run_sign_in_against(
        deadline: Duration,
        responder: impl FnOnce(TcpStream) + Send + 'static,
    ) -> Result<(), String> {
        use std::io::BufRead;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            // Drain the client's challenge frame first so closing the socket sends FIN, not RST.
            let mut incoming = BufReader::new(stream.try_clone().unwrap());
            let mut req = String::new();
            let _ = incoming.read_line(&mut req);
            responder(stream);
        });
        let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        let mut writer = stream.try_clone().unwrap();
        let mut reader = BufReader::new(AuthDeadlineStream::new(stream, deadline));
        let result = sign_in(&mut writer, &mut reader, TEST_TOKEN);
        drop(writer);
        drop(reader);
        let _ = server.join();
        result
    }

    #[test]
    fn sign_in_rejects_oversized_reply_without_unbounded_allocation() {
        let err = run_sign_in_against(Duration::from_secs(5), |mut stream| {
            let chunk = vec![b'a'; 64 * 1024];
            let mut sent = 0;
            while sent <= MAX_REQUEST_BYTES + chunk.len() {
                if stream.write_all(&chunk).is_err() {
                    break;
                }
                sent += chunk.len();
            }
            let _ = stream.flush();
            let _ = stream.shutdown(std::net::Shutdown::Write);
            // Keep the socket alive until the client drops it after observing TooLong.
            let mut sink = [0u8; 16];
            let _ = std::io::Read::read(&mut stream, &mut sink);
        })
        .unwrap_err();
        assert!(err.contains("exceeded the size limit"), "{err}");
    }

    #[test]
    fn sign_in_refusal_hints_token_only_on_authentication_required() {
        let limit_err = run_sign_in_against(Duration::from_secs(5), |mut stream| {
            let _ = writeln!(
                stream,
                r#"{{"id":null,"ok":false,"error":"connection limit reached"}}"#
            );
        })
        .unwrap_err();
        assert!(
            limit_err.contains("connection limit reached"),
            "{limit_err}"
        );
        assert!(
            !limit_err.contains("--control-token"),
            "non-auth refusal must not suggest token flags: {limit_err}"
        );

        let auth_err = run_sign_in_against(Duration::from_secs(5), |mut stream| {
            let _ = writeln!(
                stream,
                r#"{{"id":1,"ok":false,"error":"authentication required"}}"#
            );
        })
        .unwrap_err();
        assert!(auth_err.contains("authentication required"), "{auth_err}");
        assert!(auth_err.contains("--control-token"), "{auth_err}");
    }

    #[test]
    fn sign_in_reports_eof_and_enforces_deadline_across_trickle() {
        let eof_err = run_sign_in_against(Duration::from_secs(5), |stream| {
            drop(stream);
        })
        .unwrap_err();
        assert!(eof_err.contains("did not answer the sign-in"), "{eof_err}");

        let started = std::time::Instant::now();
        let trickle_err = run_sign_in_against(Duration::from_millis(150), |mut stream| {
            for _ in 0..100 {
                if stream.write_all(b"{").is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(35));
            }
        })
        .unwrap_err();
        assert!(
            started.elapsed() < Duration::from_secs(2),
            "sign-in trickle exceeded deadline: {:?}",
            started.elapsed()
        );
        assert!(
            trickle_err.contains("desktop control socket"),
            "{trickle_err}"
        );
    }
}
