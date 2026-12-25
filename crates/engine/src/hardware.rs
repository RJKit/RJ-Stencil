//! Explicit hardware commands, separate from document history.
use crate::{Effect, EngineError};
use serde::{Deserialize, Serialize};
use std::sync::atomic::AtomicBool;
use stencilcraft_machine as machine;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "command", content = "params")]
pub enum HardwareCommand {
    /// Enumerate USB descriptors without opening or moving a cutter.
    #[serde(rename = "hardware.devices")]
    Devices,
    /// Discover Bluetooth LE cutters: the paired ones on Linux, the ones advertising nearby
    /// on macOS (which takes a few seconds). Nothing is sent to a cutter.
    #[serde(rename = "hardware.bluetooth_devices")]
    BluetoothDevices,
    /// List paired Linux Classic serial cutters without opening a connection.
    #[serde(rename = "hardware.bluetooth_classic_devices")]
    BluetoothClassicDevices,
    /// Ask the USB cutter at `location` whether it is ready, busy or without media, and for its
    /// firmware version. Nothing moves.
    #[serde(rename = "hardware.status")]
    Status { location: String },
    /// Validate the current visible document; only send when `send` is true.
    #[serde(rename = "hardware.cut")]
    Cut {
        model: String,
        /// A `location` from discovery, or `tcp://HOST:PORT` (also `tcp:HOST:PORT`) for a
        /// plotter on the network.
        location: String,
        mat: machine::Mat,
        force: u32,
        speed: u32,
        /// Optional AutoBlade depth (0–10); omitted leaves blade adjustment to the user.
        #[serde(default)]
        depth: Option<u8>,
        /// Tool installed in the selected holder; omitted uses the loaded tool.
        #[serde(default)]
        tool: Option<machine::ToolKind>,
        /// Use a pen to draw rather than a blade to cut.
        #[serde(default)]
        draw: bool,
        /// One-based holder number and number of passes.
        #[serde(default = "one")]
        holder: u8,
        #[serde(default = "one")]
        passes: u8,
        /// Mirror about the material width.
        #[serde(default)]
        mirror: bool,
        /// Optional Bluetooth endpoint: an LE cutter from `hardware.bluetooth_devices`, or
        /// (Linux only) a Classic RFCOMM device paired outside the app.
        #[serde(default)]
        bluetooth: Option<BluetoothTarget>,
        #[serde(default)]
        send: bool,
        /// Path order: `roller` (default), `speed` or `none` (document order).
        #[serde(default)]
        order: Option<String>,
        /// Cut contours inside a closed path before it (default on).
        #[serde(default = "yes")]
        interior_first: bool,
        /// Extend each closed contour past its start (mm; 0 = off).
        #[serde(default)]
        overcut_mm: f64,
        /// Unite overlapping closed contours before cutting.
        #[serde(default)]
        weld: bool,
        /// Roller track enhancing.
        #[serde(default)]
        track_enhancing: bool,
        /// Bytes per write to the machine (Silhouette's packet size); omitted is Auto, 1000.
        #[serde(default)]
        packet_bytes: Option<usize>,
        /// Cut only inside the cut border, this far inside the page (mm), as Silhouette
        /// does: lines are clipped there and the parts outside are not cut. Omitted cuts all.
        #[serde(default)]
        clip_inset_mm: Option<f64>,
    },
}

/// A Bluetooth endpoint. For LE, `address` is the `location` discovery returned. For Classic
/// (Linux only), the RFCOMM channel comes from the device's service record.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BluetoothTarget {
    pub address: String,
    #[serde(default = "one")]
    pub channel: u8,
    /// Use Bluetooth LE instead of Classic RFCOMM.
    #[serde(default)]
    pub ble: bool,
}

fn one() -> u8 {
    1
}

fn yes() -> bool {
    true
}

pub fn run(
    doc: &stencilcraft_doc::Document,
    command: &HardwareCommand,
) -> Result<Effect, EngineError> {
    run_cancellable(doc, command, &AtomicBool::new(false))
}

/// Check cancellation before starting work and before handing the program to the
/// driver. Once sent, cancellation stops the wait without promising a physical stop.
pub fn run_cancellable(
    doc: &stencilcraft_doc::Document,
    command: &HardwareCommand,
    cancel: &AtomicBool,
) -> Result<Effect, EngineError> {
    execute(doc, command, cancel)
        .map(Effect::Hardware)
        .map_err(|e| EngineError::Invalid(e.to_string()))
}

fn check_cancellation(cancel: &AtomicBool) -> Result<(), machine::MachineError> {
    if cancel.load(std::sync::atomic::Ordering::Relaxed) {
        return Err(machine::MachineError::Transport(
            "Cutter request cancelled before sending.".into(),
        ));
    }
    Ok(())
}

fn execute(
    doc: &stencilcraft_doc::Document,
    command: &HardwareCommand,
    cancel: &AtomicBool,
) -> Result<serde_json::Value, machine::MachineError> {
    check_cancellation(cancel)?;
    if matches!(command, HardwareCommand::BluetoothDevices) {
        return bluetooth_devices();
    }
    if matches!(command, HardwareCommand::BluetoothClassicDevices) {
        #[cfg(all(feature = "bluetooth", target_os = "linux"))]
        return Ok(bluetooth_list(machine::list_classic_devices()?));
        #[cfg(not(all(feature = "bluetooth", target_os = "linux")))]
        return Err(machine::MachineError::Config(
            "Bluetooth Classic requires a Linux build with Bluetooth enabled".into(),
        ));
    }
    if let HardwareCommand::Status { location } = command {
        return usb_status(location);
    }
    let HardwareCommand::Cut {
        model,
        location,
        bluetooth,
        send,
        packet_bytes,
        ..
    } = command
    else {
        return devices();
    };
    let (caps, job, program) = cut_program(doc, command)?;
    // The address and the model are checked in a dry run too; only a send connects.
    let network = machine::network_address(location)?;
    if network.is_some() && bluetooth.is_some() {
        return Err(machine::MachineError::Config(
            "Give a network address or a Bluetooth target, not both".into(),
        ));
    }
    if network.is_some() && !machine::network_capable(caps) {
        return Err(machine::MachineError::Config(
            "Network sends are for GP-GL, HP-GL and DMPL plotters".into(),
        ));
    }
    if !send {
        let mut reply =
            serde_json::json!({"model":model,"bytes":program.to_stream().len(),"sent":false});
        note_not_sent(caps, &mut reply);
        return Ok(reply);
    }
    if let Some(address) = network {
        send_network(caps, address, &job, cancel)
    } else if let Some(target) = bluetooth {
        send_bluetooth(caps, target, &job, cancel)
    } else {
        send_usb(
            caps,
            location,
            &job,
            packet_bytes.unwrap_or(machine::AUTO_PACKET_BYTES),
            cancel,
        )
    }
}

/// The byte stream the cutter would receive for a `hardware.cut` command, built with the
/// same checks and limits as sending it. Touches no hardware: the caller writes it to a
/// file for a plotter that cuts from storage.
pub fn plot_data(
    doc: &stencilcraft_doc::Document,
    command: &HardwareCommand,
) -> Result<Vec<u8>, EngineError> {
    cut_program(doc, command)
        .map(|(_, _, program)| program.to_stream())
        .map_err(|e| EngineError::Invalid(e.to_string()))
}

/// Validate a cut command against the model's limits and encode its program.
fn cut_program(
    doc: &stencilcraft_doc::Document,
    command: &HardwareCommand,
) -> Result<
    (
        &'static machine::Capabilities,
        machine::CutJob,
        machine::CutProgram,
    ),
    machine::MachineError,
> {
    let HardwareCommand::Cut {
        model,
        mat,
        force,
        speed,
        depth,
        tool,
        draw,
        holder,
        passes,
        mirror,
        order,
        interior_first,
        overcut_mm,
        weld,
        track_enhancing,
        clip_inset_mm,
        ..
    } = command
    else {
        return Err(machine::MachineError::Config(
            "Only a cut command has plot data".into(),
        ));
    };
    let order = match order.as_deref() {
        None => machine::CutOrder::default(),
        Some(name) => machine::CutOrder::parse(name)
            .ok_or_else(|| machine::MachineError::Config(format!("Unknown cut order {name}")))?,
    };
    if !(overcut_mm.is_finite() && (0.0..=10.0).contains(overcut_mm)) {
        return Err(machine::MachineError::Config(
            "Overcut must be 0 to 10 mm".into(),
        ));
    }
    let caps = machine::DeviceRegistry::builtin()
        .by_id(model)
        .ok_or_else(|| machine::MachineError::Config(format!("Unknown cutter {model}")))?;
    let clip = match clip_inset_mm {
        None => None,
        Some(inset) if inset.is_finite() && *inset >= 0.0 => {
            let (w, h) = (doc.board.width_mm, doc.board.height_mm);
            if !(w.is_finite() && h.is_finite()) || inset * 2.0 >= w.min(h) {
                return Err(machine::MachineError::Config(
                    "The cut border leaves no room on the page".into(),
                ));
            }
            Some([*inset, *inset, w - inset, h - inset])
        }
        Some(_) => {
            return Err(machine::MachineError::Config(
                "The cut border inset must be a positive number".into(),
            ));
        }
    };
    let mut paths = Vec::new();
    for layer in doc.layers.iter().filter(|l| l.visible) {
        for shape in layer
            .members
            .iter()
            .filter_map(|id| doc.get_shape(*id))
            .filter(|s| !s.hidden)
        {
            for line in stencilcraft_geom::path_to_polylines(
                &shape.path,
                stencilcraft_geom::DEFAULT_FLATTEN_STEPS,
            ) {
                let mut points: Vec<_> = line.points.iter().map(|p| (p.x, p.y)).collect();
                if points.len() < 2 {
                    continue;
                }
                if line.closed
                    && let Some(first) = points.first().copied()
                {
                    points.push(first);
                }
                match clip {
                    Some(rect) => paths.extend(clip_polyline(&points, line.closed, rect)),
                    None => paths.push(points),
                }
            }
        }
    }
    if paths.is_empty() {
        return Err(machine::MachineError::Config(
            "No visible paths to cut".into(),
        ));
    }
    let tool = tool.or_else(|| depth.map(|_| machine::ToolKind::AutoBlade));
    if *draw && tool.is_some_and(|t| t != machine::ToolKind::Pen) {
        return Err(machine::MachineError::Config(
            "Draw requires a pen or an unspecified tool".into(),
        ));
    }
    if !*draw && tool == Some(machine::ToolKind::Pen) {
        return Err(machine::MachineError::Config(
            "Select Draw when using a pen".into(),
        ));
    }
    if depth.is_some() && tool != Some(machine::ToolKind::AutoBlade) {
        return Err(machine::MachineError::Config(
            "Blade depth can only be set for AutoBlade".into(),
        ));
    }
    let job = machine::CutJob {
        mat: *mat,
        mirror: *mirror,
        media_size_mm: (*mat == machine::Mat::None)
            .then_some((doc.board.width_mm, doc.board.height_mm)),
        operations: vec![machine::Operation {
            holder: *holder,
            kind: if *draw {
                machine::OpKind::Draw
            } else {
                machine::OpKind::Cut
            },
            tool,
            paths,
            // A machine with no documented range takes force or speed from its own
            // panel: the command's value is not sent (the encoder would refuse it).
            settings: machine::OpSettings {
                force: caps.force.is_some().then_some(*force),
                speed: caps.speed.is_some().then_some(*speed),
                depth: *depth,
                passes: *passes,
                ..Default::default()
            },
            ..Default::default()
        }],
        order,
        interior_first: *interior_first,
        closed_overcut_mm: *overcut_mm,
        weld: *weld,
        track_enhancing: *track_enhancing,
        ..Default::default()
    };
    let program = machine::dry_run(caps, &job)?;
    Ok((caps, job, program))
}

/// Send `job` to the plotter at `address` (`HOST:PORT`). The driver gives up after five
/// seconds without an answer, both while connecting and on each write.
fn send_network(
    caps: &machine::Capabilities,
    address: &str,
    job: &machine::CutJob,
    cancel: &AtomicBool,
) -> Result<serde_json::Value, machine::MachineError> {
    let transport = machine::TransportSpec::Tcp(address.to_string())
        .open()
        .map_err(|e| {
            // The inner text, so the message does not say "transport" twice.
            let reason = match e {
                machine::MachineError::Transport(reason) => reason,
                other => other.to_string(),
            };
            machine::MachineError::Transport(format!(
                "No connection to the plotter at {address}. Check the address, and that the \
                 plotter is on and on the same network. ({reason})"
            ))
        })?;
    let mut driver = machine::MachineDriver::new(caps.clone(), transport);
    check_cancellation(cancel)?;
    let report = driver
        .send(job, &mut machine::NoHooks)
        .map_err(|e| match e {
            machine::MachineError::Transport(reason) => machine::MachineError::Transport(format!(
                "{reason}. Part of the job may already be in the plotter: check it before \
                 sending again."
            )),
            other => other,
        })?;
    let mut reply = serde_json::json!({"sent":true,"bytes":report.bytes,"firmware":report.version});
    note_not_sent(caps, &mut reply);
    Ok(reply)
}

/// Add `not_sent` to `reply` when the machine takes force or speed from its own panel, so
/// the command's value was left out. Every machine with a USB or Bluetooth connection has
/// both ranges.
fn note_not_sent(caps: &machine::Capabilities, reply: &mut serde_json::Value) {
    let panel: Vec<&str> = [("force", &caps.force), ("speed", &caps.speed)]
        .into_iter()
        .filter(|(_, range)| range.is_none())
        .map(|(name, _)| name)
        .collect();
    if !panel.is_empty()
        && let Some(fields) = reply.as_object_mut()
    {
        fields.insert("not_sent".into(), panel.into());
    }
}

/// Whether this build can offer Bluetooth LE in the Send tab.
pub fn bluetooth_le_available() -> bool {
    cfg!(all(
        feature = "bluetooth",
        any(
            target_os = "linux",
            target_os = "macos",
            target_os = "windows"
        )
    )) && check_ble_preview().is_ok()
}

fn check_ble_preview() -> Result<(), machine::MachineError> {
    let opt_in = if cfg!(windows) {
        std::env::var_os("STENCILCRAFT_WINDOWS_BLE_PREVIEW")
    } else {
        None
    };
    windows_ble_preview(cfg!(windows), opt_in.as_deref())
}

fn windows_ble_preview(
    windows: bool,
    opt_in: Option<&std::ffi::OsStr>,
) -> Result<(), machine::MachineError> {
    if !windows || opt_in == Some(std::ffi::OsStr::new("1")) {
        return Ok(());
    }
    Err(machine::MachineError::Config(
        "Windows Bluetooth LE is a preview. Set STENCILCRAFT_WINDOWS_BLE_PREVIEW=1 before starting StencilCraft to enable it.".into(),
    ))
}

#[cfg(all(
    feature = "usb",
    not(any(target_arch = "wasm32", target_os = "freebsd"))
))]
fn devices() -> Result<serde_json::Value, machine::MachineError> {
    Ok(serde_json::Value::Array(machine::list_usb_devices()?.into_iter().map(|d| {
        let caps = machine::DeviceRegistry::builtin().by_usb(d.vendor_id, d.product_id);
        serde_json::json!({"location":d.location,"product":d.product,"model":caps.map(|c| &c.id),"name":caps.map(|c| &c.name)})
    }).collect()))
}
#[cfg(not(all(
    feature = "usb",
    not(any(target_arch = "wasm32", target_os = "freebsd"))
)))]
fn devices() -> Result<serde_json::Value, machine::MachineError> {
    Err(machine::MachineError::Config(
        "USB support is disabled in this build".into(),
    ))
}
/// The parts of `points` inside `rect` (x0, y0, x1, y1), as open runs; a closed line wholly
/// inside comes back unchanged, and one cut across its start is joined back into one run.
pub fn clip_polyline(points: &[(f64, f64)], closed: bool, rect: [f64; 4]) -> Vec<Vec<(f64, f64)>> {
    let [x0, y0, x1, y1] = rect;
    let inside = |p: &(f64, f64)| p.0 >= x0 && p.0 <= x1 && p.1 >= y0 && p.1 <= y1;
    if points.iter().all(inside) {
        return vec![points.to_vec()];
    }
    let mut runs: Vec<Vec<(f64, f64)>> = Vec::new();
    let mut open = false;
    for pair in points.windows(2) {
        let (Some(&a), Some(&b)) = (pair.first(), pair.get(1)) else {
            continue;
        };
        // Liang–Barsky: the part of a→b inside the rectangle, as parameters t0..t1.
        let (dx, dy) = (b.0 - a.0, b.1 - a.1);
        let (mut t0, mut t1) = (0.0f64, 1.0f64);
        let mut keep = true;
        for (p, q) in [
            (-dx, a.0 - x0),
            (dx, x1 - a.0),
            (-dy, a.1 - y0),
            (dy, y1 - a.1),
        ] {
            if p == 0.0 {
                if q < 0.0 {
                    keep = false;
                }
            } else {
                let r = q / p;
                if p < 0.0 {
                    t0 = t0.max(r);
                } else {
                    t1 = t1.min(r);
                }
            }
        }
        if !keep || t0 > t1 {
            open = false;
            continue;
        }
        let at = |t: f64| (a.0 + t * dx, a.1 + t * dy);
        let (s, e) = (at(t0), at(t1));
        match runs.last_mut() {
            Some(run) if open && t0 == 0.0 => run.push(e),
            _ => runs.push(vec![s, e]),
        }
        // The run goes on only when this piece reaches the segment's end.
        open = t1 == 1.0;
    }
    if closed && runs.len() > 1 {
        let joins = matches!((runs.first().and_then(|r| r.first()), points.first()), (Some(s), Some(p)) if s == p)
            && matches!((runs.last().and_then(|r| r.last()), points.last()), (Some(e), Some(p)) if e == p);
        if joins {
            let first = runs.remove(0);
            if let Some(last) = runs.last_mut() {
                last.extend(first.into_iter().skip(1));
            }
        }
    }
    runs.retain(|r| r.len() >= 2);
    runs
}

/// A device status as the Send tab shows it.
pub fn status_label(status: &machine::DeviceStatus) -> String {
    match status {
        machine::DeviceStatus::Ready => "ready".to_string(),
        machine::DeviceStatus::Moving => "busy".to_string(),
        machine::DeviceStatus::Unloaded => "no media loaded".to_string(),
        machine::DeviceStatus::Unknown(byte) => format!("unknown (status byte {byte})"),
    }
}

#[cfg(all(
    feature = "usb",
    not(any(target_arch = "wasm32", target_os = "freebsd"))
))]
fn usb_status(location: &str) -> Result<serde_json::Value, machine::MachineError> {
    let mut transport = machine::UsbTransport::open(Some(location))?;
    use machine::Transport as _;
    transport.write(machine::ESC_INIT.as_bytes())?;
    let status = machine::query_status(&mut transport)?;
    let firmware = machine::query_version(&mut transport).ok();
    Ok(serde_json::json!({"status": status_label(&status), "firmware": firmware}))
}
#[cfg(not(all(
    feature = "usb",
    not(any(target_arch = "wasm32", target_os = "freebsd"))
)))]
fn usb_status(_: &str) -> Result<serde_json::Value, machine::MachineError> {
    devices()
}

#[cfg(all(
    feature = "usb",
    not(any(target_arch = "wasm32", target_os = "freebsd"))
))]
fn send_usb(
    caps: &machine::Capabilities,
    location: &str,
    job: &machine::CutJob,
    packet: usize,
    cancel: &AtomicBool,
) -> Result<serde_json::Value, machine::MachineError> {
    let devices = machine::list_usb_devices()?;
    let device = devices
        .iter()
        .find(|d| d.location == location)
        .ok_or_else(|| {
            machine::MachineError::Config("Selected cutter disconnected; refresh devices".into())
        })?;
    if machine::DeviceRegistry::builtin().by_usb(device.vendor_id, device.product_id) != Some(caps)
    {
        return Err(machine::MachineError::Config(
            "Selected USB device does not match the job model".into(),
        ));
    }
    let transport =
        machine::PacketTransport::new(machine::UsbTransport::open(Some(location))?, packet);
    let mut driver = machine::MachineDriver::new(caps.clone(), Box::new(transport));
    check_cancellation(cancel)?;
    let report = driver.send(job, &mut machine::NoHooks)?;
    Ok(serde_json::json!({"sent":true,"bytes":report.bytes,"firmware":report.version}))
}
#[cfg(not(all(
    feature = "usb",
    not(any(target_arch = "wasm32", target_os = "freebsd"))
)))]
fn send_usb(
    _: &machine::Capabilities,
    _: &str,
    _: &machine::CutJob,
    _: usize,
    _: &AtomicBool,
) -> Result<serde_json::Value, machine::MachineError> {
    devices()
}

#[cfg(all(
    feature = "bluetooth",
    any(target_os = "linux", target_os = "macos", target_os = "windows")
))]
fn bluetooth_devices() -> Result<serde_json::Value, machine::MachineError> {
    check_ble_preview()?;
    Ok(bluetooth_list(machine::list_ble_devices()?))
}

#[cfg(all(
    feature = "bluetooth",
    any(target_os = "linux", target_os = "macos", target_os = "windows")
))]
fn bluetooth_list(devices: Vec<(String, String, String)>) -> serde_json::Value {
    serde_json::json!({"bluetooth_devices": devices.into_iter().map(|(address, model, name)| serde_json::json!({"location":address,"model":model,"name":name})).collect::<Vec<_>>()})
}
#[cfg(not(all(
    feature = "bluetooth",
    any(target_os = "linux", target_os = "macos", target_os = "windows")
)))]
fn bluetooth_devices() -> Result<serde_json::Value, machine::MachineError> {
    Err(machine::MachineError::Config(
        "Bluetooth LE requires a Linux, macOS, or Windows build with Bluetooth enabled".into(),
    ))
}

#[cfg(all(
    feature = "bluetooth",
    any(target_os = "linux", target_os = "macos", target_os = "windows")
))]
fn send_bluetooth(
    caps: &machine::Capabilities,
    target: &BluetoothTarget,
    job: &machine::CutJob,
    cancel: &AtomicBool,
) -> Result<serde_json::Value, machine::MachineError> {
    if target.ble {
        check_ble_preview()?;
    }
    if caps.bluetooth != Some(true) {
        return Err(machine::MachineError::Config(
            "Bluetooth support is not documented for this model".into(),
        ));
    }
    let mut transport: Box<dyn machine::Transport> = if target.ble {
        Box::new(machine::BleTransport::open(&target.address)?)
    } else {
        classic_transport(target)?
    };
    transport.write(machine::ESC_INIT.as_bytes())?;
    let version = machine::query_version(transport.as_mut())?;
    if machine::DeviceRegistry::builtin().by_firmware(&version) != Some(caps) {
        return Err(machine::MachineError::Protocol(format!(
            "Bluetooth firmware {version:?} does not identify the selected model {}",
            caps.id
        )));
    }
    let mut driver = machine::MachineDriver::new(caps.clone(), transport);
    check_cancellation(cancel)?;
    let report = driver.send(job, &mut machine::NoHooks)?;
    let mut result =
        serde_json::json!({"sent":true,"bytes":report.bytes,"firmware":report.version});
    // On macOS a BLE link lasts only while this process holds it, and the cutter stops
    // the job when the link drops: keep it until the cutter has worked through the job.
    if cfg!(any(target_os = "macos", target_os = "windows"))
        && target.ble
        && let Some(fields) = result.as_object_mut()
    {
        let hard_limit =
            cfg!(target_os = "windows").then_some(std::time::Duration::from_secs(15 * 60));
        let completion =
            wait_until_idle(&mut driver, JOB_POLL, UNSETTLED_LIMIT, hard_limit, cancel);
        fields.insert("finished".into(), completion.is_ok().into());
        if let Err(reason) = completion {
            fields.insert("completion_error".into(), reason.into());
        }
    }
    Ok(result)
}

/// How often a running Bluetooth job is asked for its status, and how long the cutter may
/// go without a busy answer before the wait gives up. A cutter that says it is busy is
/// waited for however long the job takes.
#[cfg(all(
    feature = "bluetooth",
    any(target_os = "linux", target_os = "macos", target_os = "windows")
))]
const JOB_POLL: std::time::Duration = std::time::Duration::from_millis(500);
#[cfg(all(
    feature = "bluetooth",
    any(target_os = "linux", target_os = "macos", target_os = "windows")
))]
const UNSETTLED_LIMIT: std::time::Duration = std::time::Duration::from_secs(30);
/// Consecutive answers that settle it: the job is over, not at a pause between moves.
#[cfg(any(
    test,
    all(
        feature = "bluetooth",
        any(target_os = "linux", target_os = "macos", target_os = "windows")
    )
))]
const SETTLED_POLLS: u32 = 3;
/// Require motion before sustained Ready replies can confirm completion. A short
/// job may finish between polls, but its replies cannot prove it ever started.
#[cfg(any(
    test,
    all(
        feature = "bluetooth",
        any(target_os = "linux", target_os = "macos", target_os = "windows")
    )
))]
fn wait_until_idle(
    driver: &mut machine::MachineDriver,
    poll: std::time::Duration,
    unsettled: std::time::Duration,
    hard_limit: Option<std::time::Duration>,
    cancel: &AtomicBool,
) -> Result<(), String> {
    let started = std::time::Instant::now();
    let mut last_busy = started;
    let mut seen_busy = false;
    let (mut ready, mut unloaded) = (0, 0);
    while last_busy.elapsed() < unsettled
        && hard_limit.is_none_or(|limit| started.elapsed() < limit)
    {
        std::thread::sleep(poll);
        if cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return Err("Stopped waiting. Check the cutter before sending again.".into());
        }
        match driver.status() {
            Ok(machine::MachineStatus::Ready) => {
                unloaded = 0;
                if seen_busy {
                    ready += 1;
                    if ready >= SETTLED_POLLS {
                        return Ok(());
                    }
                }
            }
            // Not busy, so the link can go, but a job that ends without media did not finish.
            Ok(machine::MachineStatus::MediaUnloaded) => {
                unloaded += 1;
                ready = 0;
                if unloaded >= SETTLED_POLLS {
                    return Err("Media unloaded before completion was confirmed.".into());
                }
            }
            Ok(machine::MachineStatus::Busy | machine::MachineStatus::Paused) => {
                (ready, unloaded) = (0, 0);
                seen_busy = true;
                last_busy = std::time::Instant::now();
            }
            // No reply, or one that does not say: it counts towards nothing, and the wait
            // goes on until `unsettled` runs out.
            Ok(machine::MachineStatus::Unknown(_)) => {
                (ready, unloaded) = (0, 0);
            }
            Ok(machine::MachineStatus::Error(message)) => return Err(message),
            Err(error) => return Err(error.to_string()),
        }
    }
    Err("Timed out waiting for cutter activity or completion.".into())
}
#[cfg(all(feature = "bluetooth", target_os = "linux"))]
fn classic_transport(
    target: &BluetoothTarget,
) -> Result<Box<dyn machine::Transport>, machine::MachineError> {
    Ok(Box::new(machine::BluetoothTransport::open(
        &target.address,
        target.channel,
    )?))
}
#[cfg(all(feature = "bluetooth", any(target_os = "macos", target_os = "windows")))]
fn classic_transport(
    _: &BluetoothTarget,
) -> Result<Box<dyn machine::Transport>, machine::MachineError> {
    Err(machine::MachineError::Config(
        "Bluetooth Classic requires a Linux build; use Bluetooth LE".into(),
    ))
}
#[cfg(not(all(
    feature = "bluetooth",
    any(target_os = "linux", target_os = "macos", target_os = "windows")
)))]
fn send_bluetooth(
    _: &machine::Capabilities,
    _: &BluetoothTarget,
    _: &machine::CutJob,
    _: &AtomicBool,
) -> Result<serde_json::Value, machine::MachineError> {
    Err(machine::MachineError::Config(
        "Bluetooth requires a Linux, macOS, or Windows build with Bluetooth enabled".into(),
    ))
}

#[cfg(test)]
mod tests {

    #[test]
    fn lines_are_clipped_to_the_cut_border() {
        let rect = [0.0, 0.0, 10.0, 10.0];
        // A square crossing the left edge: what is inside stays, as one open run.
        let square = vec![
            (-5.0, 2.0),
            (5.0, 2.0),
            (5.0, 8.0),
            (-5.0, 8.0),
            (-5.0, 2.0),
        ];
        let runs = clip_polyline(&square, true, rect);
        assert_eq!(
            runs,
            vec![vec![(0.0, 2.0), (5.0, 2.0), (5.0, 8.0), (0.0, 8.0)]]
        );
        // Starting inside, the run cut across the start joins back up.
        let inside_start = vec![(5.0, 2.0), (5.0, 8.0), (-5.0, 8.0), (-5.0, 2.0), (5.0, 2.0)];
        assert_eq!(
            clip_polyline(&inside_start, true, rect),
            vec![vec![(0.0, 2.0), (5.0, 2.0), (5.0, 8.0), (0.0, 8.0)]]
        );
        // Wholly outside: nothing; wholly inside: unchanged.
        assert!(clip_polyline(&[(20.0, 20.0), (30.0, 30.0)], false, rect).is_empty());
        let inner = vec![(1.0, 1.0), (2.0, 2.0)];
        assert_eq!(clip_polyline(&inner, false, rect), vec![inner.clone()]);
        // A line through the page in and out leaves only the middle.
        assert_eq!(
            clip_polyline(&[(-5.0, 5.0), (15.0, 5.0)], false, rect),
            vec![vec![(0.0, 5.0), (10.0, 5.0)]]
        );
    }

    #[test]
    fn statuses_read_as_words_and_the_command_round_trips() {
        assert_eq!(status_label(&machine::DeviceStatus::Ready), "ready");
        assert_eq!(status_label(&machine::DeviceStatus::Moving), "busy");
        assert_eq!(
            status_label(&machine::DeviceStatus::Unloaded),
            "no media loaded"
        );
        assert!(status_label(&machine::DeviceStatus::Unknown(9)).contains('9'));
        let command = HardwareCommand::Status {
            location: "1-2".into(),
        };
        let json = serde_json::to_string(&command).unwrap();
        assert!(json.contains("hardware.status"), "{json}");
        assert_eq!(
            serde_json::from_str::<HardwareCommand>(&json).unwrap(),
            command
        );
    }

    use super::*;
    #[test]
    fn empty_cut_refused_before_usb() {
        let command = HardwareCommand::Cut {
            model: "cameo-4-pro".into(),
            location: "missing".into(),
            mat: machine::Mat::None,
            force: 10,
            speed: 5,
            depth: None,
            tool: None,
            draw: false,
            holder: 1,
            passes: 1,
            mirror: false,
            bluetooth: None,
            send: true,
            order: None,
            interior_first: true,
            overcut_mm: 0.0,
            weld: false,
            track_enhancing: false,
            packet_bytes: None,
            clip_inset_mm: None,
        };
        assert!(run(&stencilcraft_doc::Document::default(), &command).is_err());
    }
    #[test]
    fn validates_limits_without_opening_usb() -> Result<(), Box<dyn std::error::Error>> {
        let mut engine = crate::Engine::new(stencilcraft_doc::Document::default());
        engine.run(crate::Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 10.0,
            height: 10.0,
        })?;
        let mut command = HardwareCommand::Cut {
            model: "cameo-4".into(),
            location: "not-connected".into(),
            mat: machine::Mat::Cameo12x12,
            force: 10,
            speed: 5,
            depth: None,
            tool: None,
            draw: false,
            holder: 1,
            passes: 1,
            mirror: false,
            bluetooth: None,
            send: false,
            order: None,
            interior_first: true,
            overcut_mm: 0.0,
            weld: false,
            track_enhancing: false,
            packet_bytes: None,
            clip_inset_mm: None,
        };
        assert!(run(&engine.doc, &command).is_ok());
        if let HardwareCommand::Cut { force, .. } = &mut command {
            *force = 1000;
        }
        assert!(run(&engine.doc, &command).is_err());
        // The advanced job settings reach the job, and bad values are refused.
        if let HardwareCommand::Cut {
            force,
            order,
            overcut_mm,
            weld,
            ..
        } = &mut command
        {
            *force = 10;
            *order = Some("speed".into());
            *overcut_mm = 0.5;
            *weld = true;
        }
        assert!(run(&engine.doc, &command).is_ok());
        if let HardwareCommand::Cut { order, .. } = &mut command {
            *order = Some("sideways".into());
        }
        assert!(run(&engine.doc, &command).is_err());
        if let HardwareCommand::Cut {
            order, overcut_mm, ..
        } = &mut command
        {
            *order = None;
            *overcut_mm = 20.0;
        }
        assert!(run(&engine.doc, &command).is_err());
        Ok(())
    }
    #[test]
    fn matless_media_and_autoblade_depth_are_validated() -> Result<(), Box<dyn std::error::Error>> {
        let mut engine = crate::Engine::new(stencilcraft_doc::Document::default());
        engine.run(crate::Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 20.0,
            height: 20.0,
        })?;
        engine.run(crate::Command::DocumentSetBoard {
            width_mm: 25.0,
            height_mm: 50.0,
        })?;
        let mut command = HardwareCommand::Cut {
            model: "cameo-4".into(),
            location: "unused".into(),
            mat: machine::Mat::None,
            force: 10,
            speed: 5,
            depth: None,
            tool: None,
            draw: false,
            holder: 1,
            passes: 1,
            mirror: false,
            bluetooth: None,
            send: false,
            order: None,
            interior_first: true,
            overcut_mm: 0.0,
            weld: false,
            track_enhancing: false,
            packet_bytes: None,
            clip_inset_mm: None,
        };
        assert!(run(&engine.doc, &command).is_err());
        engine.run(crate::Command::DocumentSetBoard {
            width_mm: 50.0,
            height_mm: 50.0,
        })?;
        if let HardwareCommand::Cut { depth, .. } = &mut command {
            *depth = Some(11);
        }
        assert!(run(&engine.doc, &command).is_err());
        if let HardwareCommand::Cut { depth, .. } = &mut command {
            *depth = Some(1);
        }
        assert!(run(&engine.doc, &command).is_ok());
        Ok(())
    }

    #[test]
    fn hardware_settings_validate_tool_and_passes() -> Result<(), Box<dyn std::error::Error>> {
        let mut engine = crate::Engine::new(stencilcraft_doc::Document::default());
        engine.run(crate::Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 10.0,
            height: 10.0,
        })?;
        let mut command = HardwareCommand::Cut {
            model: "cameo-4".into(),
            location: "unused".into(),
            mat: machine::Mat::Cameo12x12,
            force: 10,
            speed: 5,
            depth: None,
            tool: Some(machine::ToolKind::Pen),
            draw: true,
            holder: 1,
            passes: 1,
            mirror: false,
            bluetooth: None,
            send: false,
            order: None,
            interior_first: true,
            overcut_mm: 0.0,
            weld: false,
            track_enhancing: false,
            packet_bytes: None,
            clip_inset_mm: None,
        };
        let first = execute(&engine.doc, &command, &AtomicBool::new(false))?;
        if let HardwareCommand::Cut { passes, .. } = &mut command {
            *passes = 2;
        }
        let second = execute(&engine.doc, &command, &AtomicBool::new(false))?;
        assert!(second["bytes"].as_u64() > first["bytes"].as_u64());
        if let HardwareCommand::Cut { draw, .. } = &mut command {
            *draw = false;
        }
        assert!(execute(&engine.doc, &command, &AtomicBool::new(false)).is_err());
        if let HardwareCommand::Cut { draw, passes, .. } = &mut command {
            *draw = true;
            *passes = 11;
        }
        assert!(execute(&engine.doc, &command, &AtomicBool::new(false)).is_err());
        Ok(())
    }

    #[test]
    fn a_bluetooth_job_is_finished_only_when_the_cutter_says_so() {
        let wait = |replies: &[&[u8]], unsettled: std::time::Duration| {
            let caps = machine::DeviceRegistry::builtin()
                .by_id("cameo-5")
                .cloned()
                .expect("cameo-5 is in the catalog");
            let transport = machine::MockTransport::with_replies(replies);
            let mut driver = machine::MachineDriver::new(caps, Box::new(transport));
            super::wait_until_idle(
                &mut driver,
                std::time::Duration::ZERO,
                unsettled,
                None,
                &AtomicBool::new(false),
            )
        };
        // A script the cutter's answers settle gets a limit no slow machine reaches; only
        // the scripts that must run out of answers get one short enough to wait for.
        let settles = |replies: &[&[u8]]| wait(replies, std::time::Duration::from_secs(600));
        let runs_out = |replies: &[&[u8]]| wait(replies, std::time::Duration::from_millis(40));
        let (busy, ready): (&[u8], &[u8]) = (b"1\x03", b"0\x03");
        // Ready between two moves is not the end; ready that lasts is.
        assert!(settles(&[busy, ready, busy, ready, ready, ready]).is_ok());
        // A cutter that goes quiet while busy has not finished, and a few unclear answers
        // followed by ready that lasts are not the end of the wait.
        assert!(runs_out(&[busy, busy]).is_err());
        assert!(settles(&[busy, b"", b"", b"", ready, ready, ready]).is_ok());
        // Ready answers with unreadable ones between them are not ready that lasts.
        assert!(runs_out(&[busy, ready, b"", ready, b"", ready]).is_err());
        // A cutter never seen busy may not have started: a few ready answers are not enough.
        assert!(runs_out(&[ready, ready, ready]).is_err());
        assert!(runs_out(&[ready; 12]).is_err());
        // A job that ends with no media loaded did not finish.
        assert!(
            settles(&[busy, b"2\x03", b"2\x03", b"2\x03"])
                .unwrap_err()
                .contains("Media unloaded")
        );
    }

    #[test]
    fn windows_ble_preview_requires_explicit_opt_in() {
        use std::ffi::OsStr;

        assert!(windows_ble_preview(false, None).is_ok());
        assert!(windows_ble_preview(true, Some(OsStr::new("1"))).is_ok());
        for unset in [None, Some(OsStr::new("0")), Some(OsStr::new("true"))] {
            let error = windows_ble_preview(true, unset).unwrap_err();
            assert!(
                error
                    .to_string()
                    .contains("STENCILCRAFT_WINDOWS_BLE_PREVIEW=1")
            );
        }
    }

    #[test]
    fn cancel_interrupts_the_completion_wait() {
        use std::time::Duration;
        let caps = machine::DeviceRegistry::builtin()
            .by_id("cameo-5")
            .cloned()
            .unwrap();
        let mut driver = machine::MachineDriver::new(
            caps,
            Box::new(machine::MockTransport::with_replies(&[b"1\x03"])),
        );
        let result = super::wait_until_idle(
            &mut driver,
            Duration::ZERO,
            Duration::from_secs(1),
            None,
            &AtomicBool::new(true),
        );
        assert!(result.unwrap_err().contains("Stopped waiting"));
    }

    #[test]
    fn completion_wait_reports_a_lost_link() {
        use std::time::Duration;
        let caps = machine::DeviceRegistry::builtin()
            .by_id("cameo-5")
            .cloned()
            .unwrap();
        let link = machine::MockTransport {
            closed: true,
            ..Default::default()
        };
        let mut driver = machine::MachineDriver::new(caps, Box::new(link));
        let result = super::wait_until_idle(
            &mut driver,
            Duration::ZERO,
            Duration::from_secs(1),
            None,
            &AtomicBool::new(false),
        );
        assert!(result.unwrap_err().contains("mock: closed"));
    }

    #[test]
    fn bounded_ble_wait_needs_motion_evidence() {
        use std::time::Duration;
        let caps = machine::DeviceRegistry::builtin()
            .by_id("cameo-5")
            .cloned()
            .unwrap();
        let ready: &[u8] = b"0\x03";
        let busy: &[u8] = b"1\x03";
        let wait = |replies: &[&[u8]], limit| {
            let mut driver = machine::MachineDriver::new(
                caps.clone(),
                Box::new(machine::MockTransport::with_replies(replies)),
            );
            super::wait_until_idle(
                &mut driver,
                Duration::ZERO,
                Duration::from_secs(1),
                Some(limit),
                &AtomicBool::new(false),
            )
            .is_ok()
        };
        assert!(!wait(&[ready; 12], Duration::from_millis(40)));
        assert!(wait(&[busy, ready, ready, ready], Duration::from_secs(600)));
    }

    #[test]
    fn bluetooth_command_is_serializable_without_sending() -> Result<(), Box<dyn std::error::Error>>
    {
        let command: HardwareCommand = serde_json::from_str(
            r#"{"command":"hardware.cut","params":{"model":"cameo-4","location":"","mat":"none","force":10,"speed":5,"bluetooth":{"address":"00:11:22:33:44:55","ble":true}}}"#,
        )?;
        assert!(matches!(
            command,
            HardwareCommand::Cut {
                send: false,
                bluetooth: Some(BluetoothTarget {
                    channel: 1,
                    ble: true,
                    ..
                }),
                ..
            }
        ));
        let discover: HardwareCommand =
            serde_json::from_str(r#"{"command":"hardware.bluetooth_devices"}"#)?;
        assert!(matches!(discover, HardwareCommand::BluetoothDevices));
        Ok(())
    }

    #[test]
    fn send_defaults_to_false() -> Result<(), Box<dyn std::error::Error>> {
        let command: HardwareCommand = serde_json::from_str(
            r#"{"command":"hardware.cut","params":{"model":"cameo-4-pro","location":"1-2","mat":"none","force":10,"speed":5}}"#,
        )?;
        assert!(matches!(command, HardwareCommand::Cut { send: false, .. }));
        Ok(())
    }

    #[test]
    fn network_and_bluetooth_conflict_even_during_validation()
    -> Result<(), Box<dyn std::error::Error>> {
        let mut engine = crate::Engine::new(stencilcraft_doc::Document::default());
        engine.run(crate::Command::ShapeAddRect {
            x: 10.,
            y: 10.,
            width: 10.,
            height: 10.,
        })?;
        for send in [false, true] {
            let command: HardwareCommand = serde_json::from_value(serde_json::json!({
                "command":"hardware.cut",
                "params":{"model":"generic-hpgl", "location":"tcp://127.0.0.1:9100",
                    "mat":"none", "force":10, "speed":5, "send":send,
                    "bluetooth":{"address":"00:11:22:33:44:55"}}
            }))?;
            let result = execute(&engine.doc, &command, &AtomicBool::new(false));
            assert!(
                matches!(result, Err(machine::MachineError::Config(reason)) if reason.contains("Bluetooth"))
            );
        }
        Ok(())
    }

    #[test]
    fn a_network_location_sends_the_job_to_that_address() -> Result<(), Box<dyn std::error::Error>>
    {
        use std::io::Read as _;
        let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
        let mut engine = crate::Engine::new(stencilcraft_doc::Document::default());
        engine.run(crate::Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 10.0,
            height: 10.0,
        })?;
        // A panel-only plotter: the force and speed in the command must not stop the send.
        let command: HardwareCommand = serde_json::from_value(serde_json::json!({
            "command": "hardware.cut",
            "params": {
                "model": "generic-hpgl",
                "location": format!("tcp://{}", listener.local_addr()?),
                "mat": "none",
                "force": 10,
                "speed": 5,
                "send": true
            }
        }))?;
        let sent = execute(&engine.doc, &command, &AtomicBool::new(false))?;
        // The connection closed with the driver, so this reads the whole job.
        let mut received = Vec::new();
        listener.accept()?.0.read_to_end(&mut received)?;
        assert!(!received.is_empty());
        assert_eq!(sent["bytes"].as_u64(), Some(received.len() as u64));
        assert_eq!(sent["not_sent"], serde_json::json!(["force", "speed"]));
        Ok(())
    }
}
