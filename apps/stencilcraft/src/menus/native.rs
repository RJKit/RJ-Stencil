//! The shared Craft menu model and native macOS driver, backed by the same actions as the
//! in-window bar. AppKit key equivalents return through the framework's window input filter.

use craft_keymap::CommandRef;
use craft_menu::{
    Gate, Item, ItemRole, Layout, LayoutOptions, Menu, MenuBar, MenuRole, NativeMenu, Node, mac,
    mac_layout,
};
use eframe::egui;
use serde_json::json;

use super::{Mark, MenuEntry, MenuItem};
use crate::{StencilApp, TopMenuAction as A, WorkspacePanel as P};

pub struct State {
    menu: NativeMenu,
    pending: Vec<CommandRef>,
}

impl State {
    pub fn install(app: &StencilApp, ctx: &egui::Context) -> Option<Self> {
        let (bar, _) = model(app, text_active(app, ctx));
        #[cfg(target_os = "macos")]
        let mut menu = mac::install_with(
            ctx,
            &layout(&bar).bar,
            mac::MacOptions::default().window_list(false),
        )?;
        #[cfg(not(target_os = "macos"))]
        let mut menu = mac::install(ctx, &layout(&bar).bar)?;
        menu.set_gate(gate(app, ctx));
        Some(Self {
            menu,
            pending: Vec::new(),
        })
    }

    #[cfg(test)]
    pub fn with_backend(
        app: &StencilApp,
        ctx: &egui::Context,
        backend: Box<dyn craft_menu::Backend>,
    ) -> Self {
        let mut menu = NativeMenu::new(backend);
        menu.set_gate(gate(app, ctx));
        let (bar, _) = model(app, text_active(app, ctx));
        let _ = menu.sync_with(&bar, || layout(&bar));
        Self {
            menu,
            pending: Vec::new(),
        }
    }

    pub fn poll(&mut self, app: &StencilApp, ctx: &egui::Context, input: &mut egui::RawInput) {
        self.menu.poll(ctx);
        self.menu.set_gate(gate(app, ctx));
        let (_, actions) = model(app, text_active(app, ctx));
        for command in self.menu.take_clicks(ctx) {
            let Some((_, action)) = actions.iter().find(|(key, _)| key == &command) else {
                continue;
            };
            if (crate::framework::editing_text(ctx) || app.text_session.is_some())
                && text_edit(*action, ctx, input)
            {
                continue;
            }
            self.pending.push(command);
        }
    }

    pub fn run(&mut self, app: &mut StencilApp, ctx: &egui::Context) {
        for command in std::mem::take(&mut self.pending) {
            // Resolve again after earlier commands (or control requests) may have moved the
            // recent files, layers, or current selection. Never run a disabled/stale row.
            if gate(app, ctx).modal {
                break;
            }
            let (_, actions) = model(app, false);
            if let Some((_, action)) = actions.into_iter().find(|(key, _)| key == &command) {
                app.handle_menu_action(action);
            }
        }
    }

    pub fn sync(&mut self, app: &StencilApp, ctx: &egui::Context) {
        self.menu.set_gate(gate(app, ctx));
        let (bar, _) = model(app, text_active(app, ctx));
        let _ = self.menu.sync_with(&bar, || layout(&bar));
    }
}

fn text_active(app: &StencilApp, ctx: &egui::Context) -> bool {
    crate::framework::editing_text(ctx) || app.text_session.is_some()
}

pub(crate) fn canvas_editing(app: &StencilApp, ctx: &egui::Context) -> bool {
    let gate = gate(app, ctx);
    !app.send_mode && !app.home.shown && !gate.text_editing && !gate.modal
}

fn gate(app: &StencilApp, ctx: &egui::Context) -> Gate {
    Gate::default()
        .modal(app.modal_open())
        .text_editing(text_active(app, ctx))
}

fn layout(bar: &MenuBar) -> Layout {
    let name = if crate::launch_profile::current().is_nightly() {
        "StencilCraft Nightly"
    } else {
        "StencilCraft"
    };
    mac_layout(bar, &LayoutOptions::new(name).label(&crate::i18n::t))
}

// Edit commands invoked via a native click must stay with the focused editor, just as key
// equivalents do. Sending events keeps even canvas text on its existing editing path.
fn text_edit(action: A, ctx: &egui::Context, input: &mut egui::RawInput) -> bool {
    use craft_keymap::{Chord, Key, Mods};
    use egui::Event;
    let cmd_shift = Mods {
        shift: true,
        ..Mods::CMD
    };
    let (mods, key) = match action {
        A::Copy => {
            input.events.push(Event::Copy);
            return true;
        }
        A::Cut => {
            input.events.push(Event::Cut);
            return true;
        }
        A::Paste(stencilcraft_engine::document::PasteMode::Offset) => {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestPaste);
            return true;
        }
        A::Undo => (Mods::CMD, Key::Z),
        A::Redo => (cmd_shift, Key::Z),
        A::SelectAll if crate::framework::editing_text(ctx) => (Mods::CMD, Key::A),
        A::Delete => (Mods::NONE, Key::Delete),
        _ => return false,
    };
    let platform = craft_keymap::egui::platform(ctx);
    let (key, modifiers) = Chord::new(mods, key).to_egui_input(platform);
    for pressed in [true, false] {
        input.events.push(Event::Key {
            key,
            physical_key: Some(key),
            pressed,
            repeat: false,
            modifiers,
        });
    }
    true
}

fn model(app: &StencilApp, text_editing: bool) -> (MenuBar, Vec<(CommandRef, A)>) {
    let mut actions = Vec::new();
    let menus = super::build(app)
        .iter()
        .map(|menu| {
            let role = match menu.label.as_str() {
                "File" => MenuRole::File,
                "Edit" => MenuRole::Edit,
                "View" => MenuRole::View,
                "Panels" | "Window" => MenuRole::Window,
                "Help" => MenuRole::Help,
                _ => MenuRole::Other,
            };
            Menu::new(
                label(menu),
                nodes(
                    app,
                    menu.children().unwrap_or_default(),
                    text_editing,
                    &mut actions,
                ),
            )
            .role(role)
        })
        .collect();
    (MenuBar::new(menus), actions)
}

fn label(item: &MenuItem<A>) -> String {
    // The in-window label doubles ampersands for mnemonic parsing. AppKit uses literal text.
    item.shown_label().replace("&&", "&")
}

fn nodes(
    app: &StencilApp,
    entries: &[MenuEntry<A>],
    text_editing: bool,
    actions: &mut Vec<(CommandRef, A)>,
) -> Vec<Node> {
    entries
        .iter()
        .filter_map(|entry| {
            let MenuEntry::Item(row) = entry else {
                return Some(Node::Separator);
            };
            if let Some(children) = &row.children {
                return Some(
                    Node::submenu(label(row), nodes(app, children, text_editing, actions))
                        .enabled(row.enabled),
                );
            }
            let action = row.command?;
            let enabled = row.enabled
                || (text_editing
                    && matches!(
                        action,
                        A::Undo | A::Redo | A::Cut | A::Copy | A::SelectAll | A::Delete
                    ));
            // Include the current target for dynamic rows so a queued click cannot select a new
            // file/layer just because the slot was reused. The debug string is an internal enum tag,
            // not parsed, exposed as a shortcut command, or used as a persistence format.
            let target = match action {
                A::OpenRecent(index) => app.recent_files.get(index).cloned(),
                A::SendToLayer(index) => app
                    .engine
                    .doc
                    .layers
                    .get(index)
                    .map(|layer| format!("{}:{index}:{}", app.tabs.active, layer.name)),
                _ => None,
            };
            let command = CommandRef::with_params(
                "stencil.menu",
                json!({"action": format!("{action:?}"), "target": target}),
            );
            if enabled && action != A::NotYet {
                actions.push((command.clone(), action));
            }
            let mut item = Item::new(command, label(row)).enabled(enabled);
            if let Some(shortcut) = row.shortcut
                && action != A::ShowPanel(P::Preferences)
            {
                item = item.shortcut(shortcut);
            }
            item = match row.mark {
                Some(Mark::Check(on)) => item.check(on),
                Some(Mark::Radio(on)) => item.radio(on),
                None => item,
            };
            if let Some(tip) = &row.tooltip {
                item = item.tooltip(crate::i18n::t(tip));
            }
            item = match action {
                A::Quit => item.role(ItemRole::Quit),
                A::HelpAbout => item.role(ItemRole::About),
                A::ShowPanel(P::Preferences) => item.role(ItemRole::Settings),
                _ => item,
            };
            Some(Node::Item(item))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_layout_has_application_and_window_menus_and_keeps_edit_actions() {
        let app = StencilApp::new(None);
        let (bar, actions) = model(&app, false);
        let laid = layout(&bar).bar;
        for role in [
            MenuRole::App,
            MenuRole::File,
            MenuRole::Edit,
            MenuRole::Window,
            MenuRole::Help,
        ] {
            assert!(laid.menu(role).is_some(), "missing {role:?}");
        }
        assert!(
            laid.items()
                .iter()
                .any(|row| row.role == Some(ItemRole::About))
        );
        assert!(
            laid.items()
                .iter()
                .any(|row| row.role == Some(ItemRole::Settings))
        );
        assert!(
            laid.items()
                .iter()
                .any(|row| row.role == Some(ItemRole::Quit))
        );
        assert!(actions.iter().any(|(_, action)| *action == A::NewDoc));
        assert!(!actions.iter().any(|(_, action)| *action == A::NotYet));
        assert!(!actions.iter().any(|(_, action)| *action == A::Delete));
        let (_, editing) = model(&app, true);
        assert!(editing.iter().any(|(_, action)| *action == A::Copy));
    }

    #[test]
    fn recent_file_commands_follow_the_menu_target_not_a_reused_slot() {
        let mut app = StencilApp::new(None);
        app.recent_files = vec!["first.stencilcraft".into()];
        let (_, actions) = model(&app, false);
        let first = actions
            .iter()
            .find(|(_, action)| *action == A::OpenRecent(0))
            .unwrap()
            .0
            .clone();
        app.recent_files = vec!["second.stencilcraft".into()];
        let (_, actions) = model(&app, false);
        assert!(!actions.iter().any(|(command, _)| command == &first));
    }
}
