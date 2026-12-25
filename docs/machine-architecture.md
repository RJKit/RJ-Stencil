# Machine driver architecture

StencilCraft drives cutters from any manufacturer through one vendor-neutral
pipeline in the shared `craft-machine` crate. The driver source files below live
in craft-libs under `crates/machine`. StencilCraft’s `stencilcraft-machine` crate
adapts document polylines, forwards transport features and hosts the browser
diagnostic. The driver turns each job into bytes on the wire.

```
CutJob ──validate(Capabilities)──▶ Protocol::encode ──▶ CutProgram ──▶ Protocol::send ──▶ Transport
   ▲                                                       │ (dry run stops here)
 CLI / MCP / desktop                                  transcript / --out file
```

`MachineDriver = Capabilities + Protocol + Transport`. Nothing reaches a
transport without passing `validate`; encoding never touches hardware.

## Parts

### `CutJob` (`job.rs`)

Ordered `Operation`s, each with:

- `paths` — polylines in mm, `(x right, y down)`, origin at the media's top-left;
- `kind` — `Cut`, `Draw`, `Score`, `Perforate`, `Emboss`, `Engrave`, `Foil`;
- `tool` (`ToolKind`, or `None` = whatever is loaded) and `holder` (1-based);
- `settings` — `force`, `speed` (in the machine's own units), `passes`, `depth`
  (AutoBlade), `overcut_mm`, `blade_offset_mm`, corner sharpening.

Job-level fields: origin offset, end feed, orientation (`landscape`), loaded
`media_size_mm`, `mat`, `registration` (print & cut), `track_enhancing`,
`media_id`, `bbox_only` (placement preview). `CutSettings::to_job` builds the
single-operation job the desktop app and the first CLI used.

### `Capabilities` (`capabilities.rs`, data in `crates/machine/machines.toml`)

One row per machine: `protocol`, desktop setup/Make metadata (`stock_surface`:
`sheet` (default) / `roller-carrier` / `work-area`; optional `preparation_mat_group`
naming a group in `crates/layout/mat-groups.toml`; `make_export`: `vector` (default)
/ `gcode`; `make_connections`: direct desktop transports, default none), `support`
(`supported` / `experimental` / `export-only` / `unsupported`), USB `vvvv:pppp`,
`firmware` reply needle, cut width/length, media width, `roll_feed` (mat-free),
`mats`, `tool_holders`, `tools`, `force`/`speed` ranges **with units** (`steps`,
`mm/min`, laser `S`), `max_force_gf`, `bluetooth`, `regmarks`, `quad_regmarks`,
`overcut`, `multi_pass`, `notes`. For hardware limits and identity fields, an absent
value means *not publicly documented*; the validator treats it as "refuse"
(force/speed → "set it on the panel"; cut width → "pass the media size"), never as
"guess".

Add a built-in model as a `[[machine]]` row in craft-libs, then update the
craft-libs pin and copy the matching `machines.toml` to StencilCraft’s
`crates/machine/`. The Linux USB access script reads that copy without Cargo.
A test checks it against the catalog embedded in the driver.

Users can add models without rebuilding. `--machines my.toml`
(CLI) loads a file of the same shape on top of the built-in table; rows with an
existing id replace it (e.g. tighter limits for a worn machine). Tables are
checked on load (unique ids, hex USB ids, ordered ranges, positive dimensions)
and a bad table is an error, never a panic.

Tool ids: `autoblade`, `ratchet`, `deep-cut`, `kraft`, `rotary`, `punch`, `pen`,
`emboss`, `deboss`, `etch`, `drag-blade`, `knife-blade`, `foil`, `score`,
`perforate`, `engrave`, `laser`.

### `Protocol` (`protocol/`)

The command languages are `craft-plotter` (GP-GL incl. the Silhouette dialect, HP-GL, DMPL:
encoders, device queries, reply parsers) and shared `craft-gcode` (G-code lines,
Grbl real-time commands and replies). Each implementation below maps the job and the
machine onto them and runs the session over the transport.

```rust
trait Protocol {
    fn id(&self) -> ProtocolId;
    fn encode(&self, caps: &Capabilities, job: &CutJob) -> Result<CutProgram, MachineError>;
    fn status(&self, t: &mut dyn Transport) -> Result<MachineStatus, _>; // default: Unsupported
    fn pause / resume / cancel(&self, t) -> Result<(), _>;              // default: Unsupported
    fn send(&self, t, caps, program, hooks) -> Result<SendReport, _>;   // default: stream
}
```

| `protocol` id | Implementation | Machines | Session |
|---|---|---|---|
| `silhouette-legacy`, `silhouette-cameo3`, `silhouette-cameo4` | `SilhouetteProtocol` (GP-GL) | Silhouette, Craft Robo | init, firmware check (a different known model aborts), ready poll, registration-mark wait; `ESC ENQ` status |
| `gpgl` | `GpglProtocol` | Graphtec CE, generic GP-GL | stream |
| `hpgl` | `HpglProtocol` (HP-GL / HP-GL/2 `IN SP PU PD` subset) | Roland, USCutter, Vinyl Express, many Chinese plotters | stream |
| `dmpl` | `DmplProtocol` (experimental) | DMPL cutters | stream |
| `gcode` | `GcodeProtocol` (Grbl) | lasers, knife/pen CNCs | send-response with `ok` acks, error → `M5` + abort; `?` status, `!`/`~` pause/resume, `0x18` cancel |
| `export-only`, `unsupported` | `UnsupportedProtocol` | Curio, Cricut | never encodes or sends |

Placeholders for further languages (Roland CAMM-GL III extensions, Summa DM/PL,
Mimaki, Brother ScanNCut) are added the same way: a new `ProtocolId`, an
implementation, and rows in the table.

### Laser output strategies (`stencilcraft-gcode`)

A laser operation is a tool plus a strategy. `Line` traces each member contour. `Fill`
sweeps the member regions into scan lines: an interval-anchored family at the operation's
angle, optional cross hatch, serpentine direction, and overscan runs with the beam off
(`S0`). `Raster` samples each member image's luminance at an SVG-independent millimetre
interval into per-pixel power, with grayscale, threshold or dithering. The strategy is
chosen per operation; an Engrave defaults to Fill and may store a Raster override with
its own settings. Hostile parameters and work bounds are rejected before any bytes are
written.

### `Transport` (`transport/`)

```rust
trait Transport {
    fn write(&mut self, data: &[u8]) -> Result<usize, _>;
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, _>;          // Ok(0) = nothing arrived
    fn read_timeout(&mut self, buf, timeout) -> Result<usize, _>;
    fn interactive(&self) -> bool;  // false for spools: sessions skip the handshake
    fn is_open(&self) -> bool;
    fn close(&mut self) -> Result<(), _>;
    fn describe(&self) -> String;
}
```

Opening is by constructor or by `TransportSpec::parse(..).open()`; opening
never sends a byte.

| Spec | Type | Feature | Notes |
|---|---|---|---|
| `usb`, `usb:BUS-ADDR` | `UsbTransport` | `usb` | `nusb` 0.2 (MIT OR Apache-2.0): bulk OUT/IN on interface 0, kernel driver detached, 5 s timeouts. Not yet exercised on hardware. |
| `/dev/ttyUSB0[@BAUD]`, `serial:COM3` | `SerialTransport` | `serial` | USB-CDC (Grbl/Marlin boards, many plotters), RS-232, OS-paired Bluetooth RFCOMM ports |
| `tcp:HOST:PORT`, `tcp://HOST:PORT` (StencilCraft's `transport_spec`) | `TcpTransport` | — | raw sockets (port 9100 print servers, serial-to-Ethernet bridges, Grbl over Wi-Fi) |
| `file:PATH`, `stdout` | `FileTransport` | — | spool; not interactive |
| — | `MockTransport`, `RecordingTransport` | — | scripted replies / dry-run capture for tests |

**Bluetooth.** The Bluetooth transports are behind the `bluetooth` feature and
are opened by constructor, not by `TransportSpec`. Windows has none (issue #210).

| Type | Platform | Notes |
|---|---|---|
| `BleTransport` (`ble.rs`) | Linux | BlueZ through `bluer`. Lists and opens cutters paired in the system settings, by Bluetooth address. |
| `BleTransport` (`ble_central.rs`) | macOS | CoreBluetooth through `btleplug`. Finds cutters by scanning for advertisements; a cutter is named by the UUID macOS gives it. |
| `BluetoothTransport` (`bluetooth.rs`) | Linux | Bluetooth Classic RFCOMM to a paired device, by address and channel. |

Both `BleTransport` backends carry the Silhouette cutter GATT service;
`ble_gatt.rs` holds its layout and the public source it comes from. An OS-paired
RFCOMM port also works through the serial transport. What has been verified on
hardware is in [machine.md](machine.md).

### Check a cutter in the browser

Install Trunk and the Rust `wasm32-unknown-unknown` target. Start this standalone
diagnostic from the repository root and open the local URL in a browser that
supports the connection. Keep the page on localhost or HTTPS.

```sh
cd crates/machine
CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS="--cfg=web_sys_unstable_apis" \
  trunk serve cutter-check.html --locked
```

Close other applications using the cutter. For USB, select the matching model,
choose **Check USB** and grant the device in the browser chooser. A successful
check claims and releases the interface. It does not query firmware or verify
data transfer. For **Check Bluetooth LE**, select a supported advertising cutter.
The default filter requires the cutter service and model to avoid same-named
Classic entries. If the browser does not yet know the service, try **Model name only**.
Both modes open the same service before querying firmware.
The page reports the validated firmware and readiness, then disconnects.
For **Check Bluetooth Classic**, pair the cutter in system settings, select its
model, then choose the cutter by name in the browser. Use a desktop browser with
[Web Serial over Bluetooth](https://developer.chrome.com/blog/serial-over-bluetooth).
The serial port chooser can include unrelated paired devices. Choose only your
cutter. This path requires the Serial Port Profile (SPP) and works independently
of LE service discovery. The browser handles addresses and channels. The
`web-bluetooth` feature exposes `probe_silhouette_classic` alongside the LE check.
It reads firmware, checks the model before requesting readiness, then closes
the port. A timeout means the result is unknown. No check sends a job. Record the model, browser, OS and result when
validating hardware. Do not include serial numbers or device addresses.

**Browser transport foundation.** The optional `webusb` feature provides an
awaitable byte pipe backed by `nusb` WebUSB. It is not wired to the browser UI
or to the synchronous desktop job runner. The browser caller must start the
permission chooser from a user gesture in a browser with WebUSB on a secure
origin. The chooser is filtered to one exact built-in Silhouette USB profile;
opening and claiming the interface sends no cutter protocol commands. No
browser/device combination is hardware-verified here.

The opt-in WebAssembly check (ordinary builds do not need this flag):

```sh
CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS="--cfg=web_sys_unstable_apis" \
  cargo check --locked -p stencilcraft-machine --target wasm32-unknown-unknown --features webusb
```

WebUSB cannot cancel individual in-flight transfers. A dropped or failed
transfer invalidates this connection, rather than letting a subsequent read
consume stale data. A future browser session should reconnect explicitly after
such a failure. Browser transfer boundaries are not protocol message boundaries.

**Browser Bluetooth LE preview API.** The optional `web-bluetooth` feature uses
the same async transport boundary and GATT profile to identify supported built-in
Silhouette BLE profiles and read firmware and readiness. The chooser accepts
built-in model names and names with a hyphen followed by a hexadecimal unit identifier.
A complete firmware reply must identify the
same model before readiness is queried. It requires Chrome with Web Bluetooth on a
secure origin and a user-initiated chooser. It does not connect without
permission or expose motion/cut commands. Classic uses the separate Web Serial check above. The LE API
reports unsupported browsers and exits on timeout or disconnect; file export
remains available independently. The browser app is not wired to this API
yet. A Linux Cameo 4 test could open the Classic serial port intermittently,
but the LE check could not find the cutter GATT service.

Compile it with the scoped flag above and `--features web-bluetooth`.
On Linux with BlueZ 5.88 and a Cameo 4, Chromium found the suffixed name.
The service filter isolated the LE entry when BlueZ knew the service UUID.
BlueZ reported services resolved but exposed no GATT service objects, and
Chromium could not open the service. The LE check shows the browser's error
when available. See [desktop BLE verification](machine.md#bluetooth-le-on-linux)
for the native transport.

### `DeviceRegistry` (`registry.rs`)

The built-in table (`DeviceRegistry::builtin()`), user overrides
(`with_overrides`), and discovery:

- `by_id`, `by_usb(vid, pid)`, `by_firmware("CAMEO 4 PRO V1.02")` (longest needle wins);
- `match_usb(enumerated)` — with `list_usb_devices()` (feature `usb`) for USB discovery;
- `probe(transport)` — sends the read-only GP-GL `ESC EOT` + `FG` and identifies
  the answer, over serial, TCP or USB;
- manual selection by id (`--model ID`).

### Status and events

`MachineStatus`: `Ready`, `Busy`, `Paused`, `MediaUnloaded`, `Error`, `Unknown`.
A send reports `DriverEvent`s (`Identified`, `Status`, `Waiting`, `Sent`,
`Done`) through `SessionHooks`, which also supplies the pause between polls.
Pause/cancel exist where the protocol defines them (Grbl); elsewhere they
return `MachineError::Unsupported` rather than pretending.

## Safety

- Dry run is the default everywhere. MCP has no send method at all. The desktop's
  Machine › Dry Run (G-code) shows the laser program the exporter writes (the same
  `export_report` as Export and the preview); the Send tab's dry run shows only the
  cutter protocol transcript.
- `MachineDriver::send` validates against the capabilities before any byte goes
  out; the CLI's `--device` is the only deliberate real-send step.
- The Silhouette session refuses to cut if the firmware names another known
  model, if media is unloaded, if the device never reports ready, or if
  registration marks are not found.
- Undocumented limits are refused, not guessed; caps on points (2 000 000),
  operations (64), passes (10) and overcut (2 mm) bound untrusted documents.

## Cricut

Registry rows exist for Joy, Joy Xtra, Explore Air 2, Explore 3, Maker, Maker 3
and Venture with capabilities from public product pages (unverified), all with
`protocol = "unsupported"`. They are listed and inspectable; validation rejects
every job with the export workaround. Implementing the protocol is not
approved: it is proprietary, reportedly encrypted and tied to the vendor's
cloud app, and needs an owner decision and legal review first.

## Surfaces

- CLI: `stencilcraft-cli machines [--json] [--machines FILE] [show ID]`,
  `devices [--status] [--probe DEV]`, `cut --model ID [--machines FILE] [--out FILE] [--device DEV] …`.
- MCP: `machines_list`, `machine_capabilities`, `machine_dry_run` (`docs/mcp.md`).
- Desktop: the existing `Model` enum + `encode_cut` preview keep working; UI
  wiring for the registry is left to the UI owner (command names above).
