//! The `--control` methods an end-to-end run needs to drive the real window like a user.
//!
//! `ui.input` queues pointer and key events that reach egui through [`StencilApp::feed_synthetic_event`]
//! in gesture order, so the canvas, the selection box and every widget do their own hit-testing. `ui.state`
//! reports what is on screen in window points, so a test aims at a handle it was told about rather
//! than at a guess. See `docs/adr/0004-weston-end-to-end-gate.md`.

use eframe::egui;
use serde_json::{Value, json};

use crate::StencilApp;

/// The most events one `ui.input` request may queue.
const MAX_EVENTS: usize = 512;

/// The most events that may wait for egui at once across requests: the app removes at least one per frame,
/// so a client that sends faster than it draws must be refused rather than grow the queue.
const MAX_PENDING: usize = 4096;

/// Frames drawn after the last queued event reached egui.
const SETTLE_FRAMES: u8 = 4;

/// Only the release of an explicit click has a synthetic interval. A
/// client's separate down, motion and up events keep the window clock.
pub enum QueuedInput {
    Event(egui::Event),
    ClickRelease(egui::Event),
}

fn reply(id: &Value, result: Result<Value, String>) -> String {
    match result {
        Ok(result) => json!({"id": id, "ok": true, "result": result}),
        Err(error) => json!({"id": id, "ok": false, "error": error}),
    }
    .to_string()
}

fn number(event: &Value, key: &str) -> Result<f32, String> {
    let value = event
        .get(key)
        .and_then(Value::as_f64)
        .filter(|v| v.is_finite())
        .ok_or_else(|| format!("`{key}` must be a finite number"))?;
    // A finite f64 can still be past f32's range, and the cast would make it an infinity egui
    // would happily hit-test with.
    let value = value as f32;
    if value.is_finite() {
        Ok(value)
    } else {
        Err(format!("`{key}` is too large for a point"))
    }
}

impl StencilApp {
    /// Answers `ui.input` and `ui.state`; `None` for any other method (`ui.find` is
    /// `craft-automation`'s, see `control_access`).
    pub(crate) fn e2e_request(&mut self, line: &str) -> Option<String> {
        let value: Value = serde_json::from_str(line).ok()?;
        let method = value.get("method")?.as_str()?;
        if !["ui.input", "ui.state"].contains(&method) {
            return None;
        }
        let id = value.get("id").cloned().unwrap_or(Value::Null);
        let result = match method {
            "ui.input" => self.queue_input(value.pointer("/params/events")),
            _ => self.ui_state(),
        };
        if is_notification(&value) {
            // A JSON-RPC notification has no id and takes no answer, but it still applies.
            return Some(String::new());
        }
        Some(reply(&id, result))
    }

    /// `events`: `{"t":"move","x","y"}`, `{"t":"down"}`, `{"t":"up"}`, `{"t":"click","x","y"}` (a move,
    /// a press and a release, back to back) and `{"t":"key","key":"A","ctrl":true}`. Points are the
    /// window's, in egui points. The whole list is checked before any event is queued.
    fn queue_input(&mut self, events: Option<&Value>) -> Result<Value, String> {
        let events = events
            .and_then(Value::as_array)
            .ok_or("params.events must be a list")?;
        if events.len() > MAX_EVENTS {
            return Err(format!("more than {MAX_EVENTS} events"));
        }
        let mut pos = self.synthetic_pos;
        let mut queued = Vec::new();
        for event in events {
            let kind = event
                .get("t")
                .and_then(Value::as_str)
                .ok_or("each event needs `t`")?;
            let button = |pos: Option<egui::Pos2>, pressed| {
                pos.map(|pos| egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: egui::Modifiers::default(),
                })
                .ok_or_else(|| "a press needs a pointer position: move first".to_string())
            };
            match kind {
                "move" | "click" => {
                    let at = egui::pos2(number(event, "x")?, number(event, "y")?);
                    pos = Some(at);
                    queued.push(QueuedInput::Event(egui::Event::PointerMoved(at)));
                    if kind == "click" {
                        queued.push(QueuedInput::Event(button(pos, true)?));
                        queued.push(QueuedInput::ClickRelease(button(pos, false)?));
                    }
                }
                "down" | "up" => queued.push(QueuedInput::Event(button(pos, kind == "down")?)),
                "key" => {
                    let name = event
                        .get("key")
                        .and_then(Value::as_str)
                        .ok_or("`key` must be a name")?;
                    let key = egui::Key::from_name(name)
                        .ok_or_else(|| format!("unknown key `{name}`"))?;
                    let ctrl = event.get("ctrl").and_then(Value::as_bool).unwrap_or(false);
                    let shift = event.get("shift").and_then(Value::as_bool).unwrap_or(false);
                    let alt = event.get("alt").and_then(Value::as_bool).unwrap_or(false);
                    let modifiers = key_modifiers(ctrl, shift, alt, cfg!(target_os = "macos"));
                    for pressed in [true, false] {
                        queued.push(QueuedInput::Event(egui::Event::Key {
                            key,
                            physical_key: Some(key),
                            pressed,
                            repeat: false,
                            modifiers,
                        }));
                    }
                }
                other => return Err(format!("unknown event type `{other}`")),
            }
        }
        let count = queued.len();
        if self.synthetic_events.len() + count > MAX_PENDING {
            return Err(format!(
                "more than {MAX_PENDING} events are already waiting for the window"
            ));
        }
        self.synthetic_pos = pos;
        self.synthetic_events.extend(queued);
        Ok(json!({"queued": count}))
    }

    /// Feed one queued event into egui for this frame.
    pub(crate) fn feed_synthetic_event(
        &mut self,
        ctx: &egui::Context,
        raw_input: &mut egui::RawInput,
    ) {
        if let Some(event) = self.synthetic_events.pop_front() {
            raw_input.events.push(match event {
                QueuedInput::Event(event) => event,
                QueuedInput::ClickRelease(event) => {
                    // Use egui's predicted frame interval after the press.
                    // Drawing a frame in software can outlast the click timeout.
                    raw_input.time = None;
                    event
                }
            });
            self.synthetic_settle = SETTLE_FRAMES;
            craft_ui::runtime::frame::request_repaint(ctx);
        } else if self.synthetic_settle > 0 {
            // egui hands a widget's click and drag results back a frame late and an idle window draws
            // nothing: keep drawing a few frames so the last event's effect is on screen and in `ui.state`.
            self.synthetic_settle -= 1;
            craft_ui::runtime::frame::request_repaint(ctx);
        }
    }

    /// What a test needs to aim: the placed images with their corners in window points, the
    /// picks, the queue length (zero once every event reached egui) and the view.
    ///
    /// `Err` while the canvas still holds the previous document's view: `doc.open` swaps the
    /// document in the drain loop, and the corners of the new one are only real once the canvas has
    /// fitted it. A client asks again instead of clicking a stale position.
    fn ui_state(&self) -> Result<Value, String> {
        if !self.view_initialized {
            return Err("the canvas has not fitted this document yet: ask again".into());
        }
        let corner = |p: craft_behavior::kurbo::Point| {
            let at = self
                .view
                .world_to_screen(stencilcraft_geom::Point::new(p.x, p.y));
            json!([at.x, at.y])
        };
        let images: Vec<Value> = self
            .engine
            .doc
            .images
            .iter()
            .map(|image| {
                json!({
                    "id": image.id,
                    "x_mm": image.x_mm,
                    "y_mm": image.y_mm,
                    "width_mm": image.width_mm,
                    "height_mm": image.height_mm,
                    "rotation_deg": image.rotation_deg,
                    "corners": image.corners().map(corner),
                })
            })
            .collect();
        Ok(json!({
            "images": images,
            "selected_image": self.selected_image,
            "selected_images": self.selected_images,
            "selected_shapes": self.selected_shapes,
            "box_part": format!("{:?}", self.box_part),
            "pending_events": self.synthetic_events.len() + usize::from(self.synthetic_settle),
            "view": {"zoom": self.view.zoom, "pan_mm": [self.view.pan_mm.x, self.view.pan_mm.y]},
        }))
    }
}

/// Map the control bridge's `ctrl`/`shift`/`alt` flags to platform-correct egui modifiers:
/// on macOS, `"ctrl": true` represents the primary Command modifier (`mac_cmd + command`)
/// without setting `ctrl` (which would turn `Cmd+Z` into `Cmd+Ctrl+Z`).
fn key_modifiers(cmd: bool, shift: bool, alt: bool, is_mac: bool) -> egui::Modifiers {
    egui::Modifiers {
        alt,
        ctrl: !is_mac && cmd,
        shift,
        mac_cmd: is_mac && cmd,
        command: cmd,
    }
}

/// Whether `line`'s object is a JSON-RPC notification: it names a version and carries no `id`.
fn is_notification(value: &Value) -> bool {
    value.get("jsonrpc").is_some() && value.get("id").is_none()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_slow_renderer_does_not_turn_a_synthetic_click_into_a_long_press() {
        let mut app = StencilApp::new(None);
        let ctx = egui::Context::default();
        app.queue_input(Some(&json!([
            {"t":"click","x":10,"y":12},
            {"t":"down"}, {"t":"move","x":25,"y":27}, {"t":"up"}
        ])))
        .unwrap();
        let mut window_time = 0.0;
        let mut feed = || {
            window_time += 2.0;
            let mut input = egui::RawInput {
                time: Some(window_time),
                ..Default::default()
            };
            app.feed_synthetic_event(&ctx, &mut input);
            let mut result = (false, false);
            let mut output = ctx.run_ui(input, |ui| {
                result = ui.input(|i| (i.pointer.primary_clicked(), i.pointer.primary_down()));
            });
            output.textures_delta.clear();
            result
        };
        feed(); // hover
        assert!(feed().1, "the click presses first");
        assert!(feed().0, "the next frame releases as a click");
        assert!(feed().1, "the drag starts with a separate press");
        assert!(feed().1, "the button stays down during motion");
        assert_eq!(feed(), (false, false), "a drag ends without a click");
    }

    #[test]
    fn a_point_past_f32_is_refused() {
        let huge = json!({"x": 1e100, "y": 10.0});
        assert!(super::number(&huge, "x").is_err());
        assert_eq!(super::number(&huge, "y"), Ok(10.0));
        let ordinary = json!({"x": -12.5, "y": 800.0});
        assert_eq!(super::number(&ordinary, "x"), Ok(-12.5));
    }

    #[test]
    fn only_a_versioned_line_without_an_id_is_a_notification() {
        assert!(super::is_notification(
            &json!({"jsonrpc": "2.0", "method": "ui.input"})
        ));
        assert!(!super::is_notification(
            &json!({"jsonrpc": "2.0", "id": 1, "method": "ui.input"})
        ));
        assert!(!super::is_notification(&json!({"method": "ui.input"})));
    }

    #[test]
    fn key_modifiers_map_primary_command_cleanly_on_macos_and_other_platforms() {
        let mac = super::key_modifiers(true, true, false, true);
        assert!(mac.command && mac.mac_cmd && !mac.ctrl && mac.shift && !mac.alt);
        let linux = super::key_modifiers(true, false, true, false);
        assert!(linux.command && linux.ctrl && !linux.mac_cmd && !linux.shift && linux.alt);
    }
}
