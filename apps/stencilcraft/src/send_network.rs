//! Send › Network plotter: a plotter, print server or serial-to-Ethernet bridge at a typed
//! `HOST:PORT`, for machines the Send tab has no USB or Bluetooth connection to.

use craft_theme::TypeRole;
use craft_ui::buttons::Button;
use craft_ui::choice::Checkbox;
use craft_ui::contract::{Bind, Entry, Props as _, Show as _};
use craft_ui::display::{Divider, Text};
use craft_ui::pickers::Select;
use craft_ui::text::TextField;
use eframe::egui;
use stencilcraft_engine::HardwareCommand;
use stencilcraft_machine::{Capabilities, Mat};

use crate::{StencilApp, i18n};

/// Whether the Send tab shows the network section: the engine's rule, and not in a browser,
/// which has no raw sockets.
pub fn network_capable(caps: &Capabilities) -> bool {
    !cfg!(target_arch = "wasm32") && stencilcraft_machine::network_capable(caps)
}

impl StencilApp {
    /// The network cut (or validation, when `send` is false) of the whole design.
    pub fn network_cut_command(&self, send: bool) -> HardwareCommand {
        let mut command = self.cut_command(send);
        if let HardwareCommand::Cut {
            location,
            mat,
            bluetooth,
            depth,
            tool,
            holder,
            order,
            interior_first,
            overcut_mm,
            weld,
            track_enhancing,
            clip_inset_mm,
            ..
        } = &mut command
        {
            let typed = self.send.network_address.trim();
            *location = if typed.starts_with("tcp:") {
                typed.to_owned()
            } else {
                format!("tcp://{typed}")
            };
            // This section offers none of these, so nothing left over from another cutter
            // applies. These machines show no cut border, so nothing is clipped either.
            *mat = Mat::None;
            *bluetooth = None;
            *depth = None;
            *tool = None;
            *holder = 1;
            *order = None;
            *interior_first = true;
            *overcut_mm = 0.0;
            *weld = false;
            *track_enhancing = false;
            *clip_inset_mm = None;
        }
        command
    }

    pub(crate) fn network_jobs(
        &self,
        send: bool,
    ) -> Vec<(stencilcraft_doc::Document, HardwareCommand)> {
        self.jobs_for_command(self.network_cut_command(send))
    }

    /// The address, the settings `caps` takes from the app, and the validate and send buttons.
    pub fn network_send_ui(&mut self, ui: &mut egui::Ui, caps: &Capabilities) {
        Divider::horizontal().show(ui);
        let _ = Text::new(i18n::t("Network plotter"))
            .role(TypeRole::BodyStrong)
            .show(ui);
        let label = i18n::t("Plotter address (host:port)");
        let _ = Text::new(label.clone()).role(TypeRole::Label).show(ui);
        let _ = TextField::new(label, Bind::bound(&mut self.send.network_address))
            .placeholder("192.168.1.20:9100")
            .id_salt("send-network-address")
            .show(ui);

        let actions = [
            Entry::new(false, i18n::t("Cut")),
            Entry::new(true, i18n::t("Draw with pen")),
        ];
        let action = i18n::t("Action");
        let _ = Text::new(action.clone()).role(TypeRole::Label).show(ui);
        let _ = Select::new(action, Bind::bound(&mut self.send.draw), &actions)
            .id_salt("send-network-action")
            .show(ui);
        for (label, id, range, value) in [
            (
                "Pressure",
                "send-network-pressure",
                caps.force.as_ref(),
                &mut self.send.pressure_override,
            ),
            (
                "Speed",
                "send-network-speed",
                caps.speed.as_ref(),
                &mut self.send.speed_override,
            ),
        ] {
            let Some(range) = range else { continue };
            let Ok(min) = u8::try_from(range.min) else {
                continue;
            };
            let max = u8::try_from(range.max).unwrap_or(u8::MAX);
            *value = (*value).clamp(min, max);
            let label = i18n::t(label);
            let _ = Text::new(label.clone()).role(TypeRole::Label).show(ui);
            crate::panels::number_u8(ui, id, &label, value, min..=max);
        }
        let panel_only = match (caps.force.is_some(), caps.speed.is_some()) {
            (false, false) => {
                Some("Set force and speed on the plotter's panel; they are not sent.")
            }
            (false, true) => Some("Set force on the plotter's panel; it is not sent."),
            (true, false) => Some("Set speed on the plotter's panel; it is not sent."),
            (true, true) => None,
        };
        if let Some(note) = panel_only {
            let _ = Text::new(i18n::t(note)).show(ui);
        }
        let max_passes = if caps.multi_pass { 10 } else { 1 };
        self.send.passes = self.send.passes.clamp(1, max_passes);
        let passes = i18n::t("Passes");
        let _ = Text::new(passes.clone()).role(TypeRole::Label).show(ui);
        crate::panels::number_u8(
            ui,
            "send-network-passes",
            &passes,
            &mut self.send.passes,
            1..=max_passes,
        );
        let _ = Checkbox::new(Bind::bound(&mut self.send.mirror))
            .label(i18n::t("Mirror on material"))
            .id_salt("send-network-mirror")
            .show(ui);

        let grouped = self.send.mode != crate::send_modes::SendMode::Standard;
        let _ = Text::new(i18n::t(if grouped {
            "Load the material and selected tool. Only enabled rows will be sent, using each row’s settings."
        } else {
            "Load the material and selected tool. The action applies to all visible paths."
        })).show(ui);
        let (included, total) = crate::machine_catalog::make_export_counts(&self.engine.doc);
        if included < total {
            let _ = Text::new(i18n::t(
                "The network cut can include paths that Export leaves out.",
            ))
            .show(ui);
        }
        let ready = !self.send.network_address.trim().is_empty()
            && (!grouped
                || self
                    .send
                    .rows
                    .iter()
                    .any(|row| row.enabled && row.shapes > 0));
        for (label, send) in [
            ("Validate network cut", false),
            ("Send cut over network", true),
        ] {
            if Button::new(i18n::t(label))
                .enabled(ready)
                .id_salt(("send-network", send))
                .show(ui)
                .clicked()
            {
                let jobs = self.network_jobs(send);
                self.start_hardware_jobs(jobs, crate::framework::root_wake(ui.ctx()));
            }
        }
    }
}
