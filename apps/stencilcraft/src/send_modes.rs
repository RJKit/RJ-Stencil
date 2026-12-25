//! Silhouette's Send modes: Standard sends the whole design with one set of settings; By Line
//! Color, By Fill Color and By Layer list each colour (or layer) as a row with its own action,
//! pressure, speed and passes, and the cut runs the rows one after another, each with only its
//! shapes.

use craft_theme::{ControlSize, TypeRole};
use craft_ui::buttons::Button;
use craft_ui::choice::Checkbox;
use craft_ui::contract::{Bind, Entry, Props as _, Show as _, ShowContainer as _};
use craft_ui::display::{Divider, Text};
use craft_ui::layout_components::Row;
use craft_ui::pickers::Select;
use craft_ui::text::TextField;
use eframe::egui;
use stencilcraft_doc::Document;
use stencilcraft_machine::MakeConnection;

use crate::StencilApp;

/// A saved material (Send › My materials): its cut settings by name.
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct CustomMaterial {
    pub name: String,
    pub pressure: u8,
    pub speed: u8,
    pub passes: u8,
    #[serde(default)]
    pub depth: Option<u8>,
}

/// Most saved materials kept.
pub const MAX_CUSTOM_MATERIALS: usize = 100;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SendMode {
    #[default]
    Standard,
    LineColor,
    FillColor,
    Layer,
}

/// One row of a by-colour or by-layer send.
#[derive(Clone, Debug, PartialEq)]
pub struct SendRow {
    pub key: String,
    pub label: String,
    pub shapes: usize,
    pub enabled: bool,
    pub draw: bool,
    pub pressure: u8,
    pub speed: u8,
    pub passes: u8,
}

/// The group a shape belongs to in `mode`.
fn group_of(
    mode: SendMode,
    layer: usize,
    doc: &Document,
    shape: &stencilcraft_doc::Shape,
) -> (String, String) {
    match mode {
        SendMode::Standard => ("all".into(), "All".into()),
        SendMode::LineColor => match &shape.production.line_color {
            Some(c) => (c.clone(), format!("Line {c}")),
            None => ("".into(), "Default line".into()),
        },
        SendMode::FillColor => match &shape.production.fill_color {
            Some(c) => (c.clone(), format!("Fill {c}")),
            None => ("".into(), "No fill".into()),
        },
        SendMode::Layer => {
            let name = doc
                .layers
                .get(layer)
                .map_or_else(|| format!("Layer {}", layer + 1), |l| l.name.clone());
            (layer.to_string(), name)
        }
    }
}

fn row_speed_range(model: &str) -> std::ops::RangeInclusive<u8> {
    crate::machine_catalog::caps(model)
        .and_then(|caps| caps.speed.as_ref())
        .and_then(|range| {
            let min = u8::try_from(range.min).ok()?;
            let max = u8::try_from(range.max).unwrap_or(u8::MAX);
            (min <= max).then_some(min..=max)
        })
        .unwrap_or(1..=30)
}

/// The rows for `mode`, keeping the settings of rows that already exist.
pub fn rows_for(
    doc: &Document,
    mode: SendMode,
    existing: &[SendRow],
    defaults: (bool, u8, u8, u8),
) -> Vec<SendRow> {
    let mut rows: Vec<SendRow> = Vec::new();
    for (index, layer) in doc.layers.iter().enumerate() {
        if !layer.visible {
            continue;
        }
        for shape in layer
            .members
            .iter()
            .filter_map(|id| doc.get_shape(*id))
            .filter(|s| !s.hidden)
        {
            let (key, label) = group_of(mode, index, doc, shape);
            if let Some(row) = rows.iter_mut().find(|r| r.key == key) {
                row.shapes += 1;
                continue;
            }
            let (draw, pressure, speed, passes) = defaults;
            let mut row = SendRow {
                key: key.clone(),
                label,
                shapes: 1,
                enabled: true,
                draw,
                pressure,
                speed,
                passes,
            };
            if let Some(old) = existing.iter().find(|r| r.key == key) {
                row.enabled = old.enabled;
                row.draw = old.draw;
                row.pressure = old.pressure;
                row.speed = old.speed;
                row.passes = old.passes;
            }
            rows.push(row);
        }
    }
    rows
}

/// `doc` with only the shapes of group `key`.
pub fn row_document(doc: &Document, mode: SendMode, key: &str) -> Document {
    let mut out = doc.clone();
    let source = doc.clone();
    for (index, layer) in out.layers.iter_mut().enumerate() {
        layer.members.retain(|id| {
            source
                .get_shape(*id)
                .is_some_and(|shape| group_of(mode, index, &source, shape).0 == key)
        });
    }
    let layers = &out.layers;
    out.shapes
        .retain(|shape| layers.iter().any(|layer| layer.members.contains(&shape.id)));
    out
}

/// The most jobs the queue holds.
pub const MAX_QUEUE: usize = 100;

/// A design waiting in the job queue: its send jobs as they were when it was added.
#[derive(Clone, Debug)]
pub struct QueuedJob {
    pub name: String,
    pub jobs: Vec<(Document, stencilcraft_engine::HardwareCommand)>,
    pub repeat: u8,
}

impl StencilApp {
    /// The Send mode chooser and, outside Standard, the rows with their settings.
    pub fn send_mode_ui(&mut self, ui: &mut egui::Ui) {
        let mut mode = self.send.mode;
        let _ = Text::new("Send mode").role(TypeRole::Label).show(ui);
        let entries = [
            Entry::new(SendMode::Standard, "Standard"),
            Entry::new(SendMode::LineColor, "Line Color"),
            Entry::new(SendMode::FillColor, "Fill Color"),
            Entry::new(SendMode::Layer, "Layer"),
        ];
        let _ = craft_ui::choice::Segmented::new("Send mode", Bind::bound(&mut mode), &entries)
            .id_salt("send-mode")
            .show(ui);
        self.send.mode = mode;
        if mode == SendMode::Standard {
            return;
        }
        let defaults = (
            self.send.draw,
            self.send.pressure_override,
            self.send.speed_override,
            self.send.passes,
        );
        self.send.rows = rows_for(&self.engine.doc, mode, &self.send.rows, defaults);
        let action_entries = [Entry::new(false, "Cut"), Entry::new(true, "Draw")];
        let speeds = row_speed_range(self.send.model);
        for row in &mut self.send.rows {
            row.speed = row.speed.clamp(*speeds.start(), *speeds.end());
            Row::new().wrap(true).show(ui, |ui, _| {
                let _ = Checkbox::new(Bind::bound(&mut row.enabled))
                    .label(format!("{} ({})", row.label, row.shapes))
                    .id_salt(("send-row-enabled", row.key.as_str()))
                    .show(ui);
                let _ = Select::new("Action", Bind::bound(&mut row.draw), &action_entries)
                    .id_salt(("send-row-action", row.key.as_str()))
                    .show(ui);
                let _ = Text::new("Pressure").role(TypeRole::Label).show(ui);
                crate::panels::number_u8(
                    ui,
                    ("send-row-pressure", row.key.as_str()),
                    "Pressure",
                    &mut row.pressure,
                    1..=33,
                );
                let _ = Text::new("Speed").role(TypeRole::Label).show(ui);
                crate::panels::number_u8(
                    ui,
                    ("send-row-speed", row.key.as_str()),
                    "Speed",
                    &mut row.speed,
                    speeds.clone(),
                );
                let _ = Text::new("Passes").role(TypeRole::Label).show(ui);
                crate::panels::number_u8(
                    ui,
                    ("send-row-passes", row.key.as_str()),
                    "Passes",
                    &mut row.passes,
                    1..=10,
                );
            });
        }
    }

    /// Send › Advanced: cut order, interior first, overcut, weld on cut, track enhancing.
    pub fn send_advanced_ui(&mut self, ui: &mut egui::Ui) {
        let _ = Text::new("Advanced").role(TypeRole::Label).show(ui);
        let order_entries = [
            Entry::new("roller".to_string(), "Least roller movement"),
            Entry::new("speed".to_string(), "Fastest path"),
            Entry::new("none".to_string(), "Document order"),
        ];
        if !matches!(self.send.order.as_str(), "roller" | "speed" | "none") {
            self.send.order = "roller".to_string();
        }
        craft_ui::layout_components::Stack::new()
            .fill_width()
            .show(ui, |ui, _| {
                Row::new().show(ui, |ui, _| {
                    let _ = Text::new("Cut order").role(TypeRole::Label).show(ui);
                    let _ = Select::new(
                        "Cut order",
                        Bind::bound(&mut self.send.order),
                        &order_entries,
                    )
                    .id_salt("send-order")
                    .show(ui);
                });
                let _ = Checkbox::new(Bind::bound(&mut self.send.interior_first))
                    .label("Cut inner contours first")
                    .id_salt("send-interior-first")
                    .show(ui);
                Row::new().show(ui, |ui, _| {
                    let _ = Text::new("Overcut").role(TypeRole::Label).show(ui);
                    crate::panels::length_drag(
                        ui,
                        "send-overcut",
                        "Overcut",
                        &mut self.send.overcut_mm,
                        0.0..=10.0,
                    );
                });
                let _ = Checkbox::new(Bind::bound(&mut self.send.weld))
                    .label("Weld overlapping shapes when cutting")
                    .id_salt("send-weld")
                    .show(ui);
                let _ = Checkbox::new(Bind::bound(&mut self.send.track_enhancing))
                    .label("Track enhancing")
                    .id_salt("send-track-enhancing")
                    .show(ui);
            });
    }

    /// Add the design as it is now to the queue, `times` copies in a row.
    pub fn queue_current(&mut self, times: u8) {
        let room = MAX_QUEUE.saturating_sub(self.send.queue.len());
        if room == 0 {
            self.status = format!("the queue holds at most {MAX_QUEUE} jobs");
            return;
        }
        let name =
            crate::doc_tabs::tab_name(self.open_path.as_deref(), &self.engine.doc.meta.title);
        self.send.queue.push(QueuedJob {
            name: if name.is_empty() {
                "Untitled".to_string()
            } else {
                name
            },
            jobs: self.send_jobs(true),
            repeat: times.clamp(1, 99),
        });
        self.status = format!("{} in the queue", self.send.queue.len());
    }

    /// `jobs` for every recognised USB cutter when Send to all cutters is on (each with its own
    /// location and model), else unchanged.
    pub fn for_all_cutters(
        &self,
        jobs: Vec<(Document, stencilcraft_engine::HardwareCommand)>,
    ) -> Vec<(Document, stencilcraft_engine::HardwareCommand)> {
        if !self.send.all_cutters
            || self.send.connection_mode != MakeConnection::Usb
            || self.send.devices.len() < 2
        {
            return jobs;
        }
        let mut out = Vec::new();
        for (location, model, _) in &self.send.devices {
            for (doc, command) in &jobs {
                let mut command = command.clone();
                if let stencilcraft_engine::HardwareCommand::Cut {
                    location: at,
                    model: m,
                    ..
                } = &mut command
                {
                    at.clone_from(location);
                    m.clone_from(model);
                }
                out.push((doc.clone(), command));
            }
        }
        out
    }

    /// Every queued job in order, each repeated as asked.
    pub fn queue_jobs(&self) -> Vec<(Document, stencilcraft_engine::HardwareCommand)> {
        self.send
            .queue
            .iter()
            .flat_map(|q| (0..q.repeat).flat_map(move |_| q.jobs.iter().cloned()))
            .collect()
    }

    /// The Send tab's job queue: add the open design, see and remove queued ones, send all.
    pub fn send_queue_ui(&mut self, ui: &mut egui::Ui) {
        Divider::horizontal().show(ui);
        let _ = Text::new("Job queue").role(TypeRole::Label).show(ui);
        let numbers = self.locale_numbers.clone();
        Row::new().show(ui, |ui, _| {
            let _ = Text::new("Copies").role(TypeRole::Label).show(ui);
            let mut times = f64::from(self.send.queue_repeat);
            crate::panels::number(
                ui,
                "send-queue-repeat",
                "Copies",
                &mut times,
                1.0..=99.0,
                "{n}",
                &numbers,
            );
            self.send.queue_repeat = times.round().clamp(1.0, 99.0) as u8;
            if Button::new("Add to Queue")
                .size(ControlSize::Sm)
                .id_salt("send-queue-add")
                .show(ui)
                .clicked()
            {
                self.queue_current(self.send.queue_repeat);
            }
        });
        let mut remove = None;
        for (i, job) in self.send.queue.iter().enumerate() {
            Row::new().show(ui, |ui, _| {
                let _ = Text::new(format!("{}. {} × {}", i + 1, job.name, job.repeat)).show(ui);
                if Button::new("Remove")
                    .size(ControlSize::Sm)
                    .id_salt(("send-queue-remove", i))
                    .show(ui)
                    .clicked()
                {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove.filter(|&i| i < self.send.queue.len()) {
            self.send.queue.remove(i);
        }
        let ready = !self.send.queue.is_empty() && !self.send.busy;
        Row::new().show(ui, |ui, _| {
            if Button::new("Send Queue")
                .size(ControlSize::Sm)
                .id_salt("send-queue-send")
                .enabled(ready)
                .show(ui)
                .clicked()
            {
                if self.cutter_chosen() {
                    let jobs = self.for_all_cutters(self.queue_jobs());
                    self.send.queue.clear();
                    self.start_hardware_jobs(jobs, crate::framework::root_wake(ui.ctx()));
                } else {
                    self.status = "choose a cutter in the Send tab first".to_string();
                }
            }
            if Button::new("Clear Queue")
                .size(ControlSize::Sm)
                .id_salt("send-queue-clear")
                .enabled(ready)
                .show(ui)
                .clicked()
            {
                self.send.queue.clear();
            }
        });
    }

    /// Save the current Send settings as a material named `name` (replacing one of that name).
    pub fn save_custom_material(&mut self, name: &str) {
        let name = name.trim();
        if name.is_empty() {
            self.status = "name the material first".to_string();
            return;
        }
        let material = CustomMaterial {
            name: name.to_string(),
            pressure: self.send.pressure_override,
            speed: self.send.speed_override,
            passes: self.send.passes,
            depth: self.send.set_blade_depth.then_some(self.send.blade_depth),
        };
        let list = &mut self.prefs.custom_materials;
        list.retain(|m| m.name != material.name);
        list.push(material);
        if list.len() > MAX_CUSTOM_MATERIALS {
            list.remove(0);
        }
        self.send.custom_material = list.len().checked_sub(1);
        self.save_prefs();
        self.status = format!("saved material {name}");
    }

    /// Use saved material `index`'s settings.
    pub fn apply_custom_material(&mut self, index: usize) {
        let Some(m) = self.prefs.custom_materials.get(index).cloned() else {
            return;
        };
        self.send.pressure_override = m.pressure.clamp(1, 33);
        self.send.speed_override = m.speed.clamp(1, 30);
        self.send.passes = m.passes.clamp(1, 10);
        self.send.set_blade_depth = m.depth.is_some();
        if let Some(depth) = m.depth {
            self.send.blade_depth = depth.min(10);
        }
        self.send.custom_material = Some(index);
        self.status = format!("using material {}", m.name);
    }

    /// Send › My materials: pick, save or delete saved cut settings.
    pub fn custom_materials_ui(&mut self, ui: &mut egui::Ui) {
        let _ = Text::new("My materials").role(TypeRole::Label).show(ui);
        let mut entries: Vec<Entry<Option<usize>>> = vec![Entry::new(None, "Choose…")];
        entries.extend(
            self.prefs
                .custom_materials
                .iter()
                .enumerate()
                .map(|(i, m)| {
                    Entry::new(
                        Some(i),
                        format!(
                            "{} (pressure {}, speed {}, {}×)",
                            m.name, m.pressure, m.speed, m.passes
                        ),
                    )
                }),
        );
        let mut selected = self.send.custom_material;
        let mut picked = None;
        let mut delete = false;
        Row::new().show(ui, |ui, _| {
            let edit = Select::new("My materials", Bind::bound(&mut selected), &entries)
                .id_salt("send-my-material")
                .show(ui);
            if let Some(&Some(i)) = edit.events.committed() {
                picked = Some(i);
            }
            delete = Button::new("Delete")
                .size(ControlSize::Sm)
                .id_salt("send-my-material-delete")
                .enabled(self.send.custom_material.is_some())
                .show(ui)
                .clicked();
        });
        let mut save = false;
        Row::new().show(ui, |ui, _| {
            let _ = TextField::new("Material name", Bind::bound(&mut self.send.custom_name))
                .placeholder("Material name")
                .id_salt("send-my-material-name")
                .show(ui);
            save = Button::new("Save current settings")
                .size(ControlSize::Sm)
                .id_salt("send-my-material-save")
                .show(ui)
                .clicked();
        });
        if let Some(i) = picked {
            self.apply_custom_material(i);
        }
        if save {
            let name = self.send.custom_name.clone();
            self.save_custom_material(&name);
        }
        if delete
            && let Some(i) = self.send.custom_material.take()
            && i < self.prefs.custom_materials.len()
        {
            self.prefs.custom_materials.remove(i);
            self.save_prefs();
        }
    }

    /// The jobs a cut sends: the whole design in Standard mode, else one per enabled row.
    pub fn send_jobs(&self, send: bool) -> Vec<(Document, stencilcraft_engine::HardwareCommand)> {
        self.jobs_for_command(self.cut_command(send))
    }

    pub(crate) fn jobs_for_command(
        &self,
        base: stencilcraft_engine::HardwareCommand,
    ) -> Vec<(Document, stencilcraft_engine::HardwareCommand)> {
        if self.send.mode == SendMode::Standard {
            return vec![(self.engine.doc.clone(), base)];
        }
        self.send
            .rows
            .iter()
            .filter(|row| row.enabled && row.shapes > 0)
            .map(|row| {
                let mut command = base.clone();
                if let stencilcraft_engine::HardwareCommand::Cut {
                    force,
                    speed,
                    passes,
                    draw,
                    ..
                } = &mut command
                {
                    *force = u32::from(row.pressure);
                    *speed = u32::from(row.speed);
                    *passes = row.passes;
                    *draw = row.draw;
                }
                (
                    row_document(&self.engine.doc, self.send.mode, &row.key),
                    command,
                )
            })
            .collect()
    }
}

/// The file extension for plot data in `protocol`: `plt` is the usual name for an HP-GL
/// plot file; the other streams have no common extension.
fn plot_extension(protocol: stencilcraft_machine::ProtocolId) -> &'static str {
    match protocol {
        stencilcraft_machine::ProtocolId::Hpgl => "plt",
        _ => "bin",
    }
}

/// The path of job `index` of `count`: `path` itself for a single job, else `path` with a
/// two-digit number added to its stem (`plot-01.plt`).
fn plot_path(path: &std::path::Path, index: usize, count: usize) -> std::path::PathBuf {
    if count <= 1 {
        return path.to_path_buf();
    }
    let stem = path
        .file_stem()
        .and_then(std::ffi::OsStr::to_str)
        .unwrap_or("plot");
    let mut name = format!("{stem}-{:02}", index + 1);
    if let Some(ext) = path.extension().and_then(std::ffi::OsStr::to_str) {
        name.push('.');
        name.push_str(ext);
    }
    path.with_file_name(name)
}

impl StencilApp {
    /// Count enabled paths without cloning a document per group on every frame.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn plot_data_count(&self) -> usize {
        let doc = &self.engine.doc;
        let enabled: std::collections::HashSet<_> = self
            .send
            .rows
            .iter()
            .filter(|row| row.enabled)
            .map(|row| row.key.as_str())
            .collect();
        doc.layers
            .iter()
            .enumerate()
            .filter(|(_, layer)| layer.visible)
            .flat_map(|(index, layer)| {
                layer
                    .members
                    .iter()
                    .filter_map(move |id| doc.get_shape(*id).map(|shape| (index, shape)))
            })
            .filter(|(index, shape)| {
                !shape.hidden
                    && (self.send.mode == SendMode::Standard
                        || enabled
                            .contains(group_of(self.send.mode, *index, doc, shape).0.as_str()))
                    && stencilcraft_geom::path_to_polylines(
                        &shape.path,
                        stencilcraft_geom::DEFAULT_FLATTEN_STEPS,
                    )
                    .iter()
                    .any(|line| line.points.len() >= 2)
            })
            .count()
    }

    /// Write the Send tab's job as plot data: the byte stream the chosen cutter would
    /// receive, for a plotter that cuts from a storage device. Uses the same encoder and
    /// limits as sending and touches no hardware. A job with a row per colour or layer
    /// writes one numbered file per row, in cutting order. Nothing is written unless every
    /// row encodes.
    pub fn save_plot_data(&mut self) {
        let Some(caps) = crate::machine_catalog::caps(self.send.model).filter(|c| c.encodable())
        else {
            self.send.summary = Some(vec![crate::i18n::t(
                "This machine has no plot data format. Export a file from the File menu.",
            )]);
            return;
        };
        if self.send.mode != SendMode::Standard {
            let defaults = (
                self.send.draw,
                self.send.pressure_override,
                self.send.speed_override,
                self.send.passes,
            );
            self.send.rows = rows_for(&self.engine.doc, self.send.mode, &self.send.rows, defaults);
        }
        // Use the same border and device options as the visible Send controls.
        let mut base = if !crate::machine_catalog::direct(caps)
            && crate::send_network::network_capable(caps)
        {
            self.network_cut_command(false)
        } else {
            self.cut_command(false)
        };
        if !crate::machine_catalog::direct(caps)
            && let stencilcraft_engine::HardwareCommand::Cut {
                track_enhancing, ..
            } = &mut base
        {
            *track_enhancing = false;
        }
        let jobs = self.jobs_for_command(base);
        let mut streams = Vec::with_capacity(jobs.len());
        for (doc, command) in &jobs {
            match stencilcraft_engine::hardware::plot_data(doc, command) {
                Ok(bytes) => streams.push(bytes),
                Err(error) => {
                    self.send.summary = Some(vec![error.to_string()]);
                    return;
                }
            }
        }
        if streams.is_empty() {
            self.send.summary = Some(vec![crate::i18n::t("Nothing to save: no row is on.")]);
            return;
        }
        let ext = plot_extension(caps.protocol);
        let Some(path) = self
            .picker
            .save(&[("Plot data", &[ext])], &format!("plot.{ext}"))
        else {
            return;
        };
        let count = streams.len();
        // The file dialog asked about replacing `path` only: a numbered file that is
        // already there was never offered, so it is not replaced.
        if count > 1
            && let Some(taken) = (0..count)
                .map(|index| plot_path(&path, index, count))
                .find(|file| file.exists())
        {
            self.send.summary = Some(vec![
                crate::i18n::t("{file} already exists. Choose another name or remove it.")
                    .replace("{file}", &taken.display().to_string()),
            ]);
            return;
        }
        let mut lines = Vec::with_capacity(count + 1);
        for (index, bytes) in streams.iter().enumerate() {
            let file = plot_path(&path, index, count);
            let result = if count > 1 {
                craft_atomic::write_new(&file, bytes)
            } else {
                craft_atomic::atomic_write(&file, bytes)
            };
            if let Err(error) = result {
                lines.push(crate::i18n::t("Plot data export incomplete."));
                lines.push(format!("{}: {error}", file.display()));
                self.send.summary = Some(lines);
                return;
            }
            lines.push(format!("{} ({} bytes)", file.display(), bytes.len()));
        }
        lines.insert(
            0,
            crate::i18n::t("Saved plot data for {machine}. Not sent to a cutter.")
                .replace("{machine}", &caps.name),
        );
        if caps.force.is_none() || caps.speed.is_none() {
            lines.push(crate::i18n::t(
                "Force and speed that this machine takes from its panel are not in the file.",
            ));
        }
        self.send.summary = Some(lines);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use stencilcraft_engine::Command;

    #[test]
    fn grouped_speed_uses_the_plotter_limits() {
        let model = "generic-gpgl";
        let limit = crate::machine_catalog::caps(model)
            .unwrap()
            .speed
            .as_ref()
            .unwrap();
        let range = row_speed_range(model);
        assert_eq!(u8::try_from(limit.max).unwrap(), *range.end());
        assert_eq!(u8::try_from(limit.min).unwrap(), *range.start());
    }

    #[test]
    fn saved_plot_data_is_the_stream_the_cut_would_send() {
        let dir = std::env::temp_dir().join(format!("stencilcraft-plot-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("job.plt");
        let mut app = StencilApp::new(None);
        app.send.model = "generic-hpgl";
        app.mat = stencilcraft_machine::Mat::None;
        app.run_command(Command::ShapeAddRect {
            x: 1.0,
            y: 10.0,
            width: 30.0,
            height: 20.0,
        });
        app.send.track_enhancing = true;
        let expected = stencilcraft_engine::hardware::plot_data(
            &app.engine.doc,
            &app.network_cut_command(false),
        )
        .unwrap();
        app.picker = crate::pickers::Picker::scripted([crate::pickers::Pick::Path(path.clone())]);
        app.save_plot_data();
        assert_eq!(std::fs::read(&path).unwrap(), expected);
        assert!(!expected.is_empty());

        // A job that does not encode writes nothing and says why.
        let empty = dir.join("empty.plt");
        let mut app = StencilApp::new(None);
        app.send.model = "generic-hpgl";
        app.picker = crate::pickers::Picker::scripted([crate::pickers::Pick::Path(empty.clone())]);
        app.save_plot_data();
        assert!(!empty.exists());
        assert!(app.send.summary.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_numbered_plot_file_that_exists_is_not_replaced() {
        let dir =
            std::env::temp_dir().join(format!("stencilcraft-plot-rows-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("job.plt");
        let mut app = StencilApp::new(None);
        app.send.model = "generic-hpgl";
        app.mat = stencilcraft_machine::Mat::None;
        for x in [10.0, 60.0] {
            app.run_command(Command::ShapeAddRect {
                x,
                y: 10.0,
                width: 30.0,
                height: 20.0,
            });
        }
        let first = app.engine.doc.shapes().map(|s| s.id).next().unwrap();
        app.set_selection([first]);
        app.set_selection_colour(
            crate::colour_panels::ColourTarget::Line,
            Some("#ff0000".into()),
        );
        app.send.mode = SendMode::LineColor;
        app.send.rows = rows_for(&app.engine.doc, SendMode::LineColor, &[], (false, 10, 5, 1));
        assert!(app.send_jobs(false).len() > 1, "one job per line colour");
        assert_eq!(app.plot_data_count(), 2);
        app.send.rows[0].enabled = false;
        assert_eq!(app.plot_data_count(), 1);
        let network = app.network_jobs(false);
        assert_eq!(network.len(), 1);
        assert!(network[0].0.get_shape(first).is_none());
        app.send.rows[0].enabled = true;
        let second = plot_path(&path, 1, 2);
        std::fs::write(&second, b"keep").unwrap();
        app.picker = crate::pickers::Picker::scripted([crate::pickers::Pick::Path(path.clone())]);
        app.save_plot_data();
        let kept = std::fs::read(&second).unwrap();
        let first_written = plot_path(&path, 0, 2).exists();
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(kept, b"keep");
        assert!(
            !first_written,
            "nothing is written when a destination is taken"
        );
    }

    #[test]
    fn several_rows_get_numbered_plot_files() {
        let path = std::path::Path::new("out/plot.plt");
        assert_eq!(plot_path(path, 0, 1), path);
        let first = plot_path(path, 0, 2);
        let second = plot_path(path, 1, 2);
        assert_ne!(first, second);
        assert_eq!(first.parent(), path.parent());
        assert_eq!(first.extension(), path.extension());
    }

    #[test]
    fn save_plot_data_refreshes_stale_rows_after_document_edits() {
        let dir =
            std::env::temp_dir().join(format!("stencilcraft-plot-refresh-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("job.plt");
        let mut app = StencilApp::new(None);
        app.send.model = "generic-hpgl";
        app.mat = stencilcraft_machine::Mat::None;
        app.run_command(Command::ShapeAddRect {
            x: 10.0,
            y: 10.0,
            width: 30.0,
            height: 20.0,
        });
        let first = app.engine.doc.shapes().map(|s| s.id).next().unwrap();
        app.set_selection([first]);
        app.set_selection_colour(
            crate::colour_panels::ColourTarget::Line,
            Some("#ff0000".into()),
        );
        app.send.mode = SendMode::LineColor;
        app.send.rows = rows_for(&app.engine.doc, SendMode::LineColor, &[], (false, 10, 5, 1));
        assert_eq!(app.send.rows.len(), 1);

        // Add a second shape with a different colour without reopening send_mode_ui.
        app.run_command(Command::ShapeAddRect {
            x: 60.0,
            y: 10.0,
            width: 30.0,
            height: 20.0,
        });
        let second = app.engine.doc.shapes().map(|s| s.id).last().unwrap();
        app.set_selection([second]);
        app.set_selection_colour(
            crate::colour_panels::ColourTarget::Line,
            Some("#0000ff".into()),
        );
        app.picker = crate::pickers::Picker::scripted([crate::pickers::Pick::Path(path.clone())]);
        app.save_plot_data();
        let one = plot_path(&path, 0, 2).exists();
        let two = plot_path(&path, 1, 2).exists();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            one && two,
            "stale rows must refresh to include the new colour"
        );
    }

    #[test]
    fn custom_materials_save_apply_and_replace() {
        let mut app = StencilApp::new(None);
        app.send.pressure_override = 22;
        app.send.speed_override = 3;
        app.send.passes = 2;
        app.save_custom_material("  ");
        assert!(app.prefs.custom_materials.is_empty());
        app.save_custom_material("Kraft board");
        app.send.pressure_override = 5;
        app.save_custom_material("Kraft board");
        assert_eq!(app.prefs.custom_materials.len(), 1, "same name replaces");
        app.send.pressure_override = 30;
        app.apply_custom_material(0);
        assert_eq!(app.send.pressure_override, 5);
        assert_eq!((app.send.speed_override, app.send.passes), (3, 2));
        app.apply_custom_material(99);
        assert_eq!(app.send.custom_material, Some(0));
    }

    #[test]
    fn rows_group_by_colour_and_layer_and_keep_settings() {
        let mut app = StencilApp::new(None);
        for x in [0.0, 30.0, 60.0] {
            app.run_command(Command::ShapeAddRect {
                x,
                y: 0.0,
                width: 20.0,
                height: 20.0,
            });
        }
        let ids: Vec<u64> = app.engine.doc.shapes().map(|s| s.id).collect();
        app.set_selection([ids[0]]);
        app.set_selection_colour(
            crate::colour_panels::ColourTarget::Line,
            Some("#ff0000".into()),
        );
        let defaults = (false, 10, 5, 1);
        let mut rows = rows_for(&app.engine.doc, SendMode::LineColor, &[], defaults);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows.iter().map(|r| r.shapes).sum::<usize>(), 3);
        rows[0].pressure = 25;
        let again = rows_for(&app.engine.doc, SendMode::LineColor, &rows, defaults);
        assert_eq!(again[0].pressure, 25, "settings survive a refresh");
        let red = row_document(&app.engine.doc, SendMode::LineColor, "#ff0000");
        assert_eq!(red.shapes().count(), 1);
        assert_eq!(
            rows_for(&app.engine.doc, SendMode::Layer, &[], defaults).len(),
            1
        );

        app.send.mode = SendMode::LineColor;
        app.send.rows = again;
        let jobs = app.send_jobs(false);
        assert_eq!(jobs.len(), 2);
        assert!(matches!(
            jobs[0].1,
            stencilcraft_engine::HardwareCommand::Cut { force: 25, .. }
        ));
        app.send.rows[1].enabled = false;
        assert_eq!(app.send_jobs(false).len(), 1);
        app.send.mode = SendMode::Standard;
        assert_eq!(app.send_jobs(false).len(), 1);
    }
}

/// The Send view's buttons for the selected lines (Silhouette's cut-preview buttons).
pub const SEND_ASSIGN_BUTTONS: &[(&str, Option<stencilcraft_doc::SendAssign>)] = &[
    (
        "Tool 1: Use all selected lines",
        Some(stencilcraft_doc::SendAssign::Tool1),
    ),
    (
        "Tool 1: Use outline of selection",
        Some(stencilcraft_doc::SendAssign::Tool1Outline),
    ),
    (
        "Tool 2: Use all selected lines",
        Some(stencilcraft_doc::SendAssign::Tool2),
    ),
    (
        "Tool 2: Use outline of selection",
        Some(stencilcraft_doc::SendAssign::Tool2Outline),
    ),
    (
        "Ignore selected lines",
        Some(stencilcraft_doc::SendAssign::Ignore),
    ),
    ("Clear tool choice", None),
];

impl StencilApp {
    /// Assign the selected shapes to a tool holder, their outline only, or nothing (`None`
    /// clears the choice back to the layer's settings).
    pub fn assign_send(&mut self, assign: Option<stencilcraft_doc::SendAssign>) {
        if self.selected_shapes.is_empty() {
            self.status = "select the lines to assign first".to_string();
            return;
        }
        let ids = self.selected_shapes.clone();
        self.run_command(stencilcraft_engine::Command::Production(
            stencilcraft_engine::ProductionCommand::SetProduction {
                ids,
                operation: None,
                line_color: None,
                fill_color: None,
                material: None,
                send: assign,
                clear: if assign.is_none() {
                    vec![stencilcraft_engine::ProductionField::Send]
                } else {
                    Vec::new()
                },
            },
        ));
        if let Some((label, _)) = SEND_ASSIGN_BUTTONS.iter().find(|(_, a)| *a == assign) {
            self.status = format!("{} ({} shapes)", label, self.selected_shapes.len());
        }
    }

    /// The Send view's "selected lines" buttons.
    pub fn send_assign_ui(&mut self, ui: &mut egui::Ui) {
        let _ = Text::new("Selected lines").role(TypeRole::Label).show(ui);
        let any = !self.selected_shapes.is_empty();
        let mut chosen = None;
        Row::new().wrap(true).show(ui, |ui, _| {
            for (label, assign) in SEND_ASSIGN_BUTTONS {
                if crate::panels::button(ui, label, any) {
                    chosen = Some(*assign);
                }
            }
        });
        if let Some(assign) = chosen {
            self.assign_send(assign);
        }
    }
}

#[cfg(test)]
mod send_assign_tests {

    #[test]
    fn send_to_all_cutters_repeats_each_job_per_cutter() {
        let mut app = StencilApp::new(None);
        app.send.devices = vec![
            ("1-1".into(), "cameo4".into(), "Cameo 4".into()),
            ("1-2".into(), "portrait3".into(), "Portrait 3".into()),
        ];
        let jobs = app.send_jobs(true);
        assert_eq!(
            app.for_all_cutters(jobs.clone()).len(),
            jobs.len(),
            "off: unchanged"
        );
        app.send.all_cutters = true;
        let all = app.for_all_cutters(jobs.clone());
        assert_eq!(all.len(), jobs.len() * 2);
        let targets: Vec<_> = all
            .iter()
            .filter_map(|(_, c)| match c {
                stencilcraft_engine::HardwareCommand::Cut {
                    location, model, ..
                } => Some((location.clone(), model.clone())),
                _ => None,
            })
            .collect();
        assert_eq!(
            targets,
            vec![
                ("1-1".into(), "cameo4".into()),
                ("1-2".into(), "portrait3".into())
            ]
        );
    }

    #[test]
    fn the_job_queue_keeps_designs_in_order_with_their_copies() {
        let mut app = StencilApp::new(None);
        app.queue_current(2);
        app.engine.doc.meta.title = "Second".into();
        app.queue_current(0);
        assert_eq!(app.send.queue.len(), 2);
        assert_eq!(app.send.queue[1].repeat, 1, "at least one copy");
        assert_eq!(app.send.queue[1].name, "Second");
        assert_eq!(app.queue_jobs().len(), 3);
        app.send.queue = vec![app.send.queue[0].clone(); MAX_QUEUE];
        app.queue_current(1);
        assert_eq!(
            app.send.queue.len(),
            MAX_QUEUE,
            "a full queue takes no more"
        );
    }

    use super::*;

    #[test]
    fn selected_lines_go_to_a_tool_or_are_ignored() {
        let mut app = StencilApp::new(None);
        app.run_command(stencilcraft_engine::Command::ShapeAddRect {
            x: 0.0,
            y: 0.0,
            width: 10.0,
            height: 10.0,
        });
        app.assign_send(Some(stencilcraft_doc::SendAssign::Tool2));
        assert!(app.status.contains("select"), "nothing selected");
        app.select_latest_shape();
        let id = app.selected_shapes[0];
        let send = |app: &StencilApp| app.engine.doc.get_shape(id).and_then(|s| s.production.send);
        app.assign_send(Some(stencilcraft_doc::SendAssign::Tool2Outline));
        assert_eq!(send(&app), Some(stencilcraft_doc::SendAssign::Tool2Outline));
        app.assign_send(Some(stencilcraft_doc::SendAssign::Ignore));
        assert_eq!(send(&app), Some(stencilcraft_doc::SendAssign::Ignore));
        app.assign_send(None);
        assert_eq!(send(&app), None, "cleared");
        assert!(app.engine.undo());
        assert_eq!(
            send(&app),
            Some(stencilcraft_doc::SendAssign::Ignore),
            "one undo step each"
        );
    }
}
