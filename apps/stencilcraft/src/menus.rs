//! The menu bar follows VectorCraft’s shared editing hierarchy, retaining fabrication-specific
//! actions in their relevant menus and the Machine menu. Applicable unimplemented items are
//! explicitly disabled rather than dispatching a substitute (`docs/menu-map.md`).

pub mod native;

use std::cell::Cell;

use crate::framework::{CMD_ALT, CMD_SHIFT, SHIFT_ALT};
use craft_keymap::{Chord, Key, Mods};
use craft_ui::contract::{Props as _, Show as _, TooltipSpec};
use craft_ui::display::Divider;
use craft_ui::menu::{Menu, MenuBar, MenuTitle};
use eframe::egui;
use stencilcraft_doc::CutStyle;
use stencilcraft_engine::document::{ArrangeOrder, PasteMode};
use stencilcraft_engine::{
    Alignment, BooleanOperation, DistributionAnchor, DistributionAxis, NodeAxis,
};

use crate::panels::{EditAction as E, ScreenSide};
use crate::{StencilApp, TopMenuAction as A, WorkspacePanel as P};

/// Every real menu item with a keyboard shortcut, formatted for `platform`, in menu order.
pub fn collect_shortcuts(
    app: &StencilApp,
    platform: craft_keymap::Platform,
) -> Vec<(String, String)> {
    fn walk_entries(
        prefix: &str,
        entries: &[MenuEntry<A>],
        platform: craft_keymap::Platform,
        out: &mut Vec<(String, String)>,
    ) {
        for entry in entries {
            let MenuEntry::Item(item) = entry else {
                continue;
            };
            let name = item.shown_label();
            let path = if prefix.is_empty() {
                name
            } else {
                format!("{prefix} › {name}")
            };
            if let Some(children) = item.children() {
                walk_entries(&path, children, platform, out);
            } else if item.command != Some(A::NotYet)
                && let Some(chord) = item.shortcut
            {
                out.push((path, chord.display(platform)));
            }
        }
    }
    let mut out = Vec::new();
    for top in build(app) {
        let title = top.shown_label();
        if let Some(children) = top.children() {
            walk_entries(&title, children, platform, &mut out);
        }
    }
    out
}

/// The tooltip of an item whose command does not exist yet.
pub const NOT_YET: &str = "Not yet implemented";

/// The mark an item shows in the menu's mark column.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mark {
    Check(bool),
    Radio(bool),
}

/// One item of the app's menu table: a command row, or a submenu of entries.
#[derive(Clone, Debug)]
pub struct MenuItem<T> {
    label: String,
    translate: bool,
    command: Option<T>,
    children: Option<Vec<MenuEntry<T>>>,
    enabled: bool,
    tooltip: Option<String>,
    shortcut: Option<Chord>,
    mark: Option<Mark>,
}

/// An entry of a menu: an item or a separator.
#[derive(Clone, Debug)]
pub enum MenuEntry<T> {
    Item(MenuItem<T>),
    Separator,
}

impl<T> From<MenuItem<T>> for MenuEntry<T> {
    fn from(item: MenuItem<T>) -> Self {
        MenuEntry::Item(item)
    }
}

impl<T> MenuEntry<T> {
    /// The item, unless this is a separator.
    #[cfg(test)]
    pub fn item(&self) -> Option<&MenuItem<T>> {
        match self {
            MenuEntry::Item(item) => Some(item),
            MenuEntry::Separator => None,
        }
    }
}

impl<T> MenuItem<T> {
    /// A row that runs `command`.
    pub fn new(label: &str, command: T) -> Self {
        MenuItem {
            label: label.to_owned(),
            translate: true,
            command: Some(command),
            children: None,
            enabled: true,
            tooltip: None,
            shortcut: None,
            mark: None,
        }
    }

    /// A submenu of `children`.
    pub fn submenu(label: &str, children: Vec<MenuEntry<T>>) -> Self {
        MenuItem {
            label: label.to_owned(),
            translate: true,
            command: None,
            children: Some(children),
            enabled: true,
            tooltip: None,
            shortcut: None,
            mark: None,
        }
    }

    /// Marks this item's label as literal user data (such as a filename or layer name) that
    /// should not be translated.
    #[must_use]
    pub fn literal(mut self) -> Self {
        self.translate = false;
        self
    }

    #[must_use]
    pub fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }

    #[must_use]
    pub fn tooltip(mut self, text: &str) -> Self {
        self.tooltip = Some(text.to_owned());
        self
    }

    #[must_use]
    pub fn shortcut(mut self, shortcut: Chord) -> Self {
        self.shortcut = Some(shortcut);
        self
    }

    /// A check mark, shown while `on`.
    #[must_use]
    pub fn check(mut self, on: bool) -> Self {
        self.mark = Some(Mark::Check(on));
        self
    }

    /// A radio mark, shown while `on`.
    #[must_use]
    pub fn radio(mut self, on: bool) -> Self {
        self.mark = Some(Mark::Radio(on));
        self
    }

    #[cfg(test)]
    pub fn label(&self) -> &str {
        &self.label
    }

    /// The label as the pin's menu takes it: a `&` there marks the mnemonic and `&&` is a
    /// literal ampersand (`craft_keymap::mnemonic::marked`), so every `&` of the app's words is
    /// doubled ("Print & Cut" would show as "Print  Cut").
    pub fn shown_label(&self) -> String {
        let label = if self.translate {
            std::borrow::Cow::Owned(crate::i18n::t(&self.label))
        } else {
            std::borrow::Cow::Borrowed(self.label.as_str())
        };
        label.replace('&', "&&")
    }

    #[cfg(test)]
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }

    #[cfg(test)]
    pub fn command(&self) -> Option<&T> {
        self.command.as_ref()
    }

    pub fn children(&self) -> Option<&[MenuEntry<T>]> {
        self.children.as_deref()
    }
}

/// Shows the menu bar of `menus` (one title per top-level item) and returns the command picked this pass.
pub fn show_bar<T: Copy>(ui: &mut egui::Ui, menus: &[MenuItem<T>]) -> Option<T> {
    let chosen = Cell::new(None);
    let titles = menus
        .iter()
        .map(|menu| {
            let chosen = &chosen;
            MenuTitle::new(menu.shown_label(), move |ui: &mut egui::Ui| {
                if let Some(command) = show_rows(ui, menu.children().unwrap_or_default()) {
                    chosen.set(Some(command));
                }
            })
        })
        .collect();
    let _ = MenuBar::new("StencilCraft", titles).show(ui);
    chosen.get()
}

/// Shows `entries` as menu rows, a submenu after its row, and returns the command of the row that ran.
fn show_rows<T: Copy>(ui: &mut egui::Ui, entries: &[MenuEntry<T>]) -> Option<T> {
    let mut picked = None;
    for entry in entries {
        let MenuEntry::Item(item) = entry else {
            Divider::horizontal().show(ui);
            continue;
        };
        if let Some(children) = &item.children {
            let mut inner = None;
            Menu::submenu_row_enabled(ui, item.shown_label(), item.enabled, |ui, _| {
                inner = show_rows(ui, children);
            });
            picked = picked.or(inner);
            continue;
        }
        let mut row = craft_ui::menu::MenuItem::new(item.shown_label()).enabled(item.enabled);
        if let Some(shortcut) = &item.shortcut {
            row = row.shortcut(shortcut.display(craft_keymap::egui::platform(ui.ctx())));
        }
        match item.mark {
            Some(Mark::Check(on)) => row = row.check(on),
            Some(Mark::Radio(on)) => row = row.radio_mark(on),
            None => {}
        }
        if let Some(tip) = &item.tooltip {
            let tip = crate::i18n::t(tip);
            row = row.tooltip(TooltipSpec::new(tip.clone()).disabled_text(tip));
        }
        if row.show(ui).ran {
            picked = item.command;
        }
    }
    picked
}

/// A working item.
fn item(label: &str, action: A) -> MenuItem<A> {
    MenuItem::new(label, action)
}

/// A working item that is enabled only when `enabled`.
fn when(label: &str, action: A, enabled: bool) -> MenuEntry<A> {
    item(label, action).enabled(enabled).into()
}

/// A planned item: shown, disabled, with the "Not yet implemented" tooltip.
fn todo(label: &str) -> MenuEntry<A> {
    item(label, A::NotYet)
        .enabled(false)
        .tooltip(NOT_YET)
        .into()
}

/// An editing action enabled only when `enabled`.
fn edit(label: &str, action: E, enabled: bool) -> MenuEntry<A> {
    when(label, A::Edit(action), enabled)
}

/// An editing action with its shortcut.
fn edit_key(label: &str, action: E, enabled: bool, modifiers: Mods, key: Key) -> MenuEntry<A> {
    item(label, A::Edit(action))
        .shortcut(Chord::new(modifiers, key))
        .enabled(enabled)
        .into()
}

fn sub(label: &str, children: Vec<MenuEntry<A>>) -> MenuEntry<A> {
    MenuItem::submenu(label, children).into()
}

const SEP: MenuEntry<A> = MenuEntry::Separator;

/// The whole menu bar for the app's current state. View, Window and Help close the bar, as
/// macOS expects; Help stays last (the bar's help search).
pub fn build(app: &StencilApp) -> Vec<MenuItem<A>> {
    vec![
        MenuItem::submenu("File", file(app)),
        MenuItem::submenu("Edit", edit_menu(app)),
        MenuItem::submenu("Object", object(app)),
        MenuItem::submenu("Type", type_menu(app)),
        MenuItem::submenu("Select", select(app)),
        MenuItem::submenu("Effect", effect(app)),
        MenuItem::submenu("Machine", machine(app)),
        MenuItem::submenu("View", view(app)),
        MenuItem::submenu("Window", panels(app)),
        MenuItem::submenu("Help", help()),
    ]
}

fn file(app: &StencilApp) -> Vec<MenuEntry<A>> {
    let recent = if app.recent_files.is_empty() {
        vec![when("No Recent Documents", A::NotYet, false)]
    } else {
        app.recent_files
            .iter()
            .enumerate()
            .map(|(i, path)| {
                let name = std::path::Path::new(path)
                    .file_name()
                    .and_then(std::ffi::OsStr::to_str)
                    .unwrap_or(path);
                item(name, A::OpenRecent(i)).literal().into()
            })
            .collect()
    };
    vec![
        item("New…", A::NewDoc)
            .shortcut(Chord::new(Mods::CMD, Key::N))
            .into(),
        item("New from Template…", A::NewFromTemplate)
            .shortcut(Chord::new(CMD_SHIFT, Key::N))
            .into(),
        item("Open…", A::OpenDoc)
            .shortcut(Chord::new(Mods::CMD, Key::O))
            .into(),
        sub("Open Recent Files", recent),
        when("Show in Folder", A::ShowInFolder, app.open_path.is_some()),
        SEP,
        item("Close", A::CloseDoc)
            .shortcut(Chord::new(Mods::CMD, Key::W))
            .into(),
        item("Close All", A::CloseAllDocs).into(),
        item(
            if cfg!(target_arch = "wasm32") {
                "Download Document…"
            } else {
                "Save"
            },
            A::SaveDoc,
        )
        .shortcut(Chord::new(Mods::CMD, Key::S))
        .into(),
        item("Save As…", A::SaveAsDoc)
            .shortcut(Chord::new(CMD_SHIFT, Key::S))
            .into(),
        item("Save a Copy…", A::SaveCopyDoc).into(),
        todo("Save as Template…"),
        item("Save as PDF…", A::Export(crate::file_menu::ExportKind::Pdf)).into(),
        when(
            "Revert",
            A::RevertDoc,
            app.open_path.is_some() && app.is_modified(),
        ),
        SEP,
        item("Merge…", A::ImportSvg)
            .shortcut(Chord::new(CMD_SHIFT, Key::O))
            .into(),
        item("Place…", A::ImportImage).into(),
        sub(
            "Import",
            vec![
                item("SVG…", A::ImportSvg).into(),
                item("Image…", A::ImportImage).into(),
                item("DXF…", A::ImportVector(crate::file_menu::ImportKind::Dxf)).into(),
                item(
                    "CDR / CMX…",
                    A::ImportVector(crate::file_menu::ImportKind::Cdr),
                )
                .into(),
                item(
                    "PLT / HP-GL…",
                    A::ImportVector(crate::file_menu::ImportKind::HpGl),
                )
                .into(),
                item("PDF…", A::ImportVector(crate::file_menu::ImportKind::Pdf)).into(),
                item(
                    "AI / EPS…",
                    A::ImportVector(crate::file_menu::ImportKind::AiEps),
                )
                .into(),
            ],
        ),
        when("Mail Merge…", A::MailMerge, app.has_live_text()),
        SEP,
        sub(
            "Export",
            vec![
                item("Export As SVG…", A::ExportSvg).into(),
                item(
                    "Export Artwork SVG…",
                    A::Export(crate::file_menu::ExportKind::ArtworkSvg),
                )
                .into(),
                item(
                    "Export As PNG…",
                    A::Export(crate::file_menu::ExportKind::Png),
                )
                .into(),
                item(
                    "Export As JPEG…",
                    A::Export(crate::file_menu::ExportKind::Jpeg),
                )
                .into(),
                item(
                    "Export As PDF…",
                    A::Export(crate::file_menu::ExportKind::Pdf),
                )
                .into(),
                item("Print & Cut SVG…", A::ExportPrintCutSvg).into(),
                item("DXF (R2000 ASCII)…", A::ExportDxf).into(),
                item("G-code (Grbl)…", A::ExportGcode).into(),
                item("Tiled SVG Sheets…", A::ExportTiledSvg).into(),
            ],
        ),
        item("Save Selection As…", A::SaveSelectionAs)
            .enabled(
                !app.selected_shapes.is_empty()
                    || app.selected_image.is_some()
                    || !app.selected_images.is_empty(),
            )
            .into(),
        item("Export Selection…", A::ExportSelection)
            .enabled(
                !app.selected_shapes.is_empty()
                    || app.selected_image.is_some()
                    || !app.selected_images.is_empty(),
            )
            .into(),
        SEP,
        item("Document Setup…", A::ShowPanel(P::PageSetup)).into(),
        item("File Info…", A::FileInfo).into(),
        SEP,
        item("Print…", A::Print)
            .shortcut(Chord::new(Mods::CMD, Key::P))
            .into(),
        item("Print Page Setup…", A::ShowPanel(P::PageSetup)).into(),
        SEP,
        item("Open Recovered…", A::ShowPanel(P::Library))
            .enabled(!app.stores.recovered.is_empty())
            .into(),
        item("Library…", A::ShowPanel(P::Library)).into(),
        item("Scan…", A::ShowPanel(P::PixScan)).into(),
        item("Send to Machine…", A::ShowSend)
            .shortcut(Chord::new(Mods::CMD, Key::L))
            .into(),
        SEP,
        item("Quit", A::Quit)
            .shortcut(Chord::new(Mods::CMD, Key::Q))
            .into(),
    ]
}

fn edit_menu(app: &StencilApp) -> Vec<MenuEntry<A>> {
    let any = !app.selected_shapes.is_empty();
    vec![
        item("Undo", A::Undo)
            .shortcut(Chord::new(Mods::CMD, Key::Z))
            .enabled(app.can_undo_action())
            .into(),
        item("Redo", A::Redo)
            .shortcut(Chord::new(CMD_SHIFT, Key::Z))
            .enabled(app.engine.can_redo())
            .into(),
        SEP,
        item("Cut", A::Cut)
            .shortcut(Chord::new(Mods::CMD, Key::X))
            .enabled(any || app.selected_image.is_some() || !app.selected_images.is_empty())
            .into(),
        item("Copy", A::Copy)
            .shortcut(Chord::new(Mods::CMD, Key::C))
            .enabled(any || app.selected_image.is_some() || !app.selected_images.is_empty())
            .into(),
        item("Paste", A::Paste(PasteMode::Offset))
            .shortcut(Chord::new(Mods::CMD, Key::V))
            .into(),
        item("Paste in Front", A::Paste(PasteMode::InFront))
            .shortcut(Chord::new(Mods::CMD, Key::F))
            .into(),
        item("Paste in Back", A::Paste(PasteMode::InBack))
            .shortcut(Chord::new(Mods::CMD, Key::B))
            .into(),
        item("Paste in Place", A::Paste(PasteMode::InPlace))
            .shortcut(Chord::new(CMD_SHIFT, Key::V))
            .into(),
        todo("Paste without Formatting"),
        item("Clear", A::Delete)
            .shortcut(Chord::new(Mods::NONE, Key::Delete))
            .enabled(any)
            .into(),
        SEP,
        item("Find and Replace…", A::FindAndReplace).into(),
        item("Find Next", A::FindNext)
            .enabled(!app.find_replace.last_query.is_empty())
            .into(),
        sub(
            "Spelling",
            vec![
                item("Check Spelling…", A::CheckSpelling)
                    .shortcut(Chord::new(Mods::NONE, Key::F7))
                    .into(),
                todo("Auto Spell Check"),
            ],
        ),
        item("Edit Custom Dictionary…", A::EditCustomDictionary).into(),
        SEP,
        item("Duplicate", A::Duplicate)
            .shortcut(Chord::new(Mods::CMD, Key::D))
            .enabled(any)
            .into(),
        item("Select All", A::SelectAll)
            .shortcut(Chord::new(Mods::CMD, Key::A))
            .into(),
        item("Deselect All", A::Deselect)
            .shortcut(Chord::new(CMD_SHIFT, Key::A))
            .enabled(any)
            .into(),
        item("Select by Color…", A::ShowPanel(P::SelectByColor)).into(),
        SEP,
        item("History…", A::ShowPanel(P::History)).into(),
        item("Keyboard Shortcuts…", A::KeyboardShortcuts).into(),
        item("Preferences…", A::ShowPanel(P::Preferences))
            .shortcut(Chord::new(Mods::CMD, Key::K))
            .into(),
    ]
}

fn object(app: &StencilApp) -> Vec<MenuEntry<A>> {
    let any = !app.selected_shapes.is_empty();
    let many = app.selected_shapes.len() >= 2;
    let nodes = !app.path_selection.anchors.is_empty();
    let pathfinder = |label: &str, op: BooleanOperation| when(label, A::Pathfinder(op), many);
    let align = |label: &str, a: Alignment| when(label, A::Align(a), many);
    vec![
        sub(
            "Transform",
            vec![
                item("Transform Again", A::TransformAgain)
                    .shortcut(Chord::new(CMD_SHIFT, Key::D))
                    .enabled(any)
                    .into(),
                SEP,
                item("Move…", A::ShowPanel(P::Transform)).into(),
                item("Rotate…", A::ShowPanel(P::Transform)).into(),
                sub(
                    "Reflect…",
                    vec![
                        when(
                            "Flip Horizontal",
                            A::Flip(DistributionAxis::Horizontal),
                            any,
                        ),
                        when("Flip Vertical", A::Flip(DistributionAxis::Vertical), any),
                    ],
                ),
                item("Scale…", A::ShowPanel(P::Transform)).into(),
                item("Shear…", A::ShowPanel(P::Transform)).into(),
                SEP,
                item("Transform Each…", A::ShowPanel(P::Transform)).into(),
                SEP,
                todo("Reset Bounding Box"),
                todo("Rotate Bounding Box…"),
                SEP,
                sub(
                    "Rotate Presets",
                    vec![
                        when("Rotate 15° Clockwise", A::RotateBy(15), any),
                        when("Rotate 15° Counterclockwise", A::RotateBy(-15), any),
                        when("Rotate 90° Clockwise", A::RotateBy(90), any),
                        when("Rotate 90° Counterclockwise", A::RotateBy(-90), any),
                        when("Rotate 180°", A::RotateBy(180), any),
                        item("Custom…", A::ShowPanel(P::Transform)).into(),
                    ],
                ),
            ],
        ),
        sub(
            "Arrange",
            vec![
                item("Bring to Front", A::Arrange(ArrangeOrder::Front))
                    .shortcut(Chord::new(CMD_SHIFT, Key::CloseBracket))
                    .enabled(any)
                    .into(),
                item("Bring Forward", A::Arrange(ArrangeOrder::Forward))
                    .shortcut(Chord::new(Mods::CMD, Key::CloseBracket))
                    .enabled(any)
                    .into(),
                item("Send Backward", A::Arrange(ArrangeOrder::Backward))
                    .shortcut(Chord::new(Mods::CMD, Key::OpenBracket))
                    .enabled(any)
                    .into(),
                item("Send to Back", A::Arrange(ArrangeOrder::Back))
                    .shortcut(Chord::new(CMD_SHIFT, Key::OpenBracket))
                    .enabled(any)
                    .into(),
                SEP,
                sub(
                    "Send to Layer",
                    app.engine
                        .doc
                        .layers
                        .iter()
                        .enumerate()
                        .map(|(i, layer)| {
                            item(&layer.name, A::SendToLayer(i))
                                .enabled(any)
                                .literal()
                                .into()
                        })
                        .collect(),
                ),
            ],
        ),
        sub(
            "Align",
            vec![
                align("Horizontal Align Left", Alignment::Left),
                align("Horizontal Align Center", Alignment::HorizontalCenter),
                align("Horizontal Align Right", Alignment::Right),
                SEP,
                align("Horizontal & Vertical Align Center", Alignment::Center),
                SEP,
                align("Vertical Align Top", Alignment::Top),
                align("Vertical Align Center", Alignment::VerticalCenter),
                align("Vertical Align Bottom", Alignment::Bottom),
                SEP,
                when("Center to Page", A::CenterToPage, any),
                // The key is the last shape selected (shift-click it last).
                sub(
                    "To Key Object",
                    [
                        ("Left", Alignment::Left),
                        ("Center", Alignment::HorizontalCenter),
                        ("Right", Alignment::Right),
                        ("Top", Alignment::Top),
                        ("Middle", Alignment::VerticalCenter),
                        ("Bottom", Alignment::Bottom),
                        ("Horizontal & Vertical Center", Alignment::Center),
                    ]
                    .into_iter()
                    .map(|(label, a)| when(label, A::AlignToKey(a), many))
                    .collect(),
                ),
            ],
        ),
        sub(
            "Distribute",
            vec![
                when(
                    "Horizontal Distribute Left",
                    A::DistributeAnchors(DistributionAnchor::Left),
                    app.selected_shapes.len() >= 3,
                ),
                when(
                    "Horizontal Distribute Center",
                    A::DistributeAnchors(DistributionAnchor::HorizontalCenter),
                    app.selected_shapes.len() >= 3,
                ),
                when(
                    "Horizontal Distribute Right",
                    A::DistributeAnchors(DistributionAnchor::Right),
                    app.selected_shapes.len() >= 3,
                ),
                SEP,
                when(
                    "Vertical Distribute Top",
                    A::DistributeAnchors(DistributionAnchor::Top),
                    app.selected_shapes.len() >= 3,
                ),
                when(
                    "Vertical Distribute Center",
                    A::DistributeAnchors(DistributionAnchor::VerticalCenter),
                    app.selected_shapes.len() >= 3,
                ),
                when(
                    "Vertical Distribute Bottom",
                    A::DistributeAnchors(DistributionAnchor::Bottom),
                    app.selected_shapes.len() >= 3,
                ),
                SEP,
                // Even spacing needs three or more shapes (the engine refuses fewer).
                when(
                    "Horizontal Distribute Space",
                    A::Distribute(DistributionAxis::Horizontal),
                    app.selected_shapes.len() >= 3,
                ),
                when(
                    "Vertical Distribute Space",
                    A::Distribute(DistributionAxis::Vertical),
                    app.selected_shapes.len() >= 3,
                ),
                when(
                    "Distribute Spacing by Value…",
                    A::ShowPanel(P::Transform),
                    many,
                ),
            ],
        ),
        SEP,
        item("Group", A::Group)
            .shortcut(Chord::new(Mods::CMD, Key::G))
            .enabled(many)
            .into(),
        item("Ungroup", A::Ungroup)
            .shortcut(Chord::new(CMD_SHIFT, Key::G))
            .enabled(any)
            .into(),
        sub(
            "Lock",
            vec![
                edit_key("Selection", E::Lock, any, Mods::CMD, Key::Num2),
                edit("All Artwork Above", E::LockAbove, any),
                edit(
                    "Other Layers",
                    E::LockOtherLayers,
                    any && app.engine.doc.layers.len() > 1,
                ),
            ],
        ),
        edit_key("Unlock All", E::UnlockAll, true, CMD_ALT, Key::Num2),
        sub(
            "Hide",
            vec![
                edit_key("Selection", E::Hide, any, Mods::CMD, Key::Num3),
                edit("All Artwork Above", E::HideAbove, any),
                edit(
                    "Other Layers",
                    E::HideOtherLayers,
                    any && app.engine.doc.layers.len() > 1,
                ),
                edit("Unselected Artwork", E::HideUnselected, any),
            ],
        ),
        edit_key("Show All", E::ShowAll, true, CMD_ALT, Key::Num3),
        SEP,
        edit("Expand…", E::ToPath, any),
        todo("Expand Appearance"),
        item("Fit Image to Board", A::FitImageToBoard)
            .enabled(app.selected_image.is_some())
            .into(),
        todo("Crop Image"),
        todo("Rasterize…"),
        when("Create Trim Marks", A::CreateTrimMarks, any),
        SEP,
        sub(
            "Path",
            vec![
                edit_key("Join", E::Join, any, CMD_SHIFT, Key::J),
                edit_key(
                    "Average…",
                    E::Average(NodeAxis::Both),
                    nodes,
                    CMD_ALT,
                    Key::J,
                ),
                edit("Average & Join", E::AverageAndJoin, any),
                SEP,
                edit("Outline Stroke", E::OutlineStroke, any),
                edit("Offset Path…", E::Offset { internal: false }, true),
                edit("Reverse Path Direction", E::ReversePath, any),
                SEP,
                edit_key("Simplify…", E::Simplify, any, Mods::CMD, Key::J),
                eff("Smooth…", crate::effects::EffectMenu::Smooth),
                edit("Add Anchor Points", E::AddAnchorPoints, any),
                edit("Delete Points", E::DeleteNodes, nodes),
                when("Split Into Grid…", A::OpenSplitIntoGrid, any),
                edit("Clean Up", E::CleanUp, true),
                SEP,
                edit("Break at Point", E::Break, nodes),
                edit("Close Path", E::Close, any),
                edit("Merge Points", E::MergeNodes, nodes),
                item("Point Editing Panel…", A::ShowPanel(P::Points)).into(),
            ],
        ),
        sub(
            "Shape",
            vec![
                todo("Convert to Shape"),
                edit("Expand Shape", E::ToPath, any),
            ],
        ),
        sub(
            "Repeat",
            vec![
                todo("Radial"),
                todo("Grid"),
                todo("Mirror"),
                SEP,
                todo("Release"),
                todo("Options…"),
            ],
        ),
        sub(
            "Objects on Path",
            vec![
                eff("Attach…", crate::effects::EffectMenu::ObjectOnPath),
                todo("Expand"),
            ],
        ),
        sub(
            "Envelope Distort",
            vec![
                eff("Make with Warp…", crate::effects::EffectMenu::WarpArc),
                todo("Reset with Warp…"),
                when(
                    "Make with Mesh…",
                    A::BeginDistort {
                        rows: 3,
                        columns: 3,
                    },
                    any,
                ),
                todo("Make with Top Object"),
                SEP,
                todo("Release"),
                todo("Envelope Options…"),
                todo("Expand"),
            ],
        ),
        sub(
            "Image Trace",
            vec![
                item("Image Trace…", A::ShowPanel(P::Trace)).into(),
                todo("Make"),
                todo("Make and Expand"),
                todo("Release"),
                todo("Expand"),
            ],
        ),
        sub(
            "Clipping Mask",
            vec![
                item("Make", A::ClipMake)
                    .shortcut(Chord::new(Mods::CMD, Key::Num7))
                    .enabled(app.selected_shapes.len() >= 2)
                    .into(),
                item("Release", A::ClipRelease)
                    .shortcut(Chord::new(CMD_ALT, Key::Num7))
                    .enabled(any)
                    .into(),
                todo("Edit Contents"),
                todo("Edit Clipping Path"),
            ],
        ),
        sub(
            "Compound Path",
            vec![
                edit_key("Make", E::MakeCompound, many, Mods::CMD, Key::E),
                edit_key("Release", E::ReleaseCompound, any, CMD_SHIFT, Key::E),
            ],
        ),
        SEP,
        sub(
            "Replicate",
            vec![
                // Silhouette's Object › Replicate, with its shortcuts (SS 5.0.556).
                edit_key(
                    "Duplicate Left",
                    E::Duplicate(ScreenSide::Left),
                    any,
                    Mods::CMD,
                    Key::Left,
                ),
                edit_key(
                    "Duplicate Right",
                    E::Duplicate(ScreenSide::Right),
                    any,
                    Mods::CMD,
                    Key::Right,
                ),
                edit_key(
                    "Duplicate Above",
                    E::Duplicate(ScreenSide::Above),
                    any,
                    Mods::CMD,
                    Key::Up,
                ),
                edit_key(
                    "Duplicate Below",
                    E::Duplicate(ScreenSide::Below),
                    any,
                    Mods::CMD,
                    Key::Down,
                ),
                SEP,
                edit_key(
                    "Mirror Left",
                    E::Mirror(ScreenSide::Left),
                    any,
                    SHIFT_ALT,
                    Key::Left,
                ),
                edit_key(
                    "Mirror Right",
                    E::Mirror(ScreenSide::Right),
                    any,
                    SHIFT_ALT,
                    Key::Right,
                ),
                edit_key(
                    "Mirror Above",
                    E::Mirror(ScreenSide::Above),
                    any,
                    SHIFT_ALT,
                    Key::Up,
                ),
                edit_key(
                    "Mirror Below",
                    E::Mirror(ScreenSide::Below),
                    any,
                    SHIFT_ALT,
                    Key::Down,
                ),
                SEP,
                edit_key(
                    "Rotate One Copy",
                    E::RotatePreset(1),
                    any,
                    CMD_SHIFT,
                    Key::F1,
                ),
                edit_key(
                    "Rotate Two Copies",
                    E::RotatePreset(2),
                    any,
                    CMD_SHIFT,
                    Key::F2,
                ),
                edit_key(
                    "Rotate Three Copies",
                    E::RotatePreset(3),
                    any,
                    CMD_SHIFT,
                    Key::F3,
                ),
                edit_key(
                    "Rotate Five Copies",
                    E::RotatePreset(5),
                    any,
                    CMD_SHIFT,
                    Key::F5,
                ),
                SEP,
                edit_key(
                    "Row of Three",
                    E::ArrayOf(DistributionAxis::Horizontal, 3),
                    any,
                    CMD_SHIFT,
                    Key::Right,
                ),
                edit_key(
                    "Row of Four",
                    E::ArrayOf(DistributionAxis::Horizontal, 4),
                    any,
                    CMD_ALT,
                    Key::Right,
                ),
                edit_key(
                    "Column of Three",
                    E::ArrayOf(DistributionAxis::Vertical, 3),
                    any,
                    CMD_SHIFT,
                    Key::Down,
                ),
                edit_key(
                    "Column of Four",
                    E::ArrayOf(DistributionAxis::Vertical, 4),
                    any,
                    CMD_ALT,
                    Key::Down,
                ),
                edit_key("Fill Page", E::FillPage, any, CMD_SHIFT, Key::F),
                SEP,
                eff(
                    "Advanced Replicate…",
                    crate::effects::EffectMenu::AdvancedReplicate,
                ),
                eff("Object on Path…", crate::effects::EffectMenu::ObjectOnPath),
                eff("Nesting…", crate::effects::EffectMenu::Nesting),
                item("Replicate Options…", A::ShowPanel(P::Replicate)).into(),
            ],
        ),
        sub(
            "Modify",
            vec![
                item("Weld", A::Pathfinder(BooleanOperation::Union))
                    .shortcut(Chord::new(CMD_SHIFT, Key::W))
                    .enabled(many)
                    .into(),
                pathfinder("Subtract", BooleanOperation::Difference),
                pathfinder("Subtract All", BooleanOperation::SubtractAll),
                pathfinder("Intersect", BooleanOperation::Intersect),
                pathfinder("Exclude", BooleanOperation::Xor),
                pathfinder("Divide", BooleanOperation::Divide),
                pathfinder("Crop", BooleanOperation::Crop),
                SEP,
                pathfinder("Trim", BooleanOperation::Trim),
                pathfinder("Merge", BooleanOperation::Merge),
                pathfinder("Outline", BooleanOperation::Outline),
                pathfinder("Minus Back", BooleanOperation::MinusBack),
                SEP,
                edit("Detach Lines", E::DetachLines, any),
                SEP,
                item("Modify Panel…", A::ShowPanel(P::Modify)).into(),
            ],
        ),
        sub(
            "Line Style",
            vec![
                item("Cut", A::SetStyle(CutStyle::Cut)).enabled(any).into(),
                item("Engrave / Score", A::SetStyle(CutStyle::Engrave))
                    .enabled(any)
                    .into(),
            ],
        ),
        when(
            if app.selection_attached() {
                "Detach"
            } else {
                "Attach"
            },
            A::ToggleAttach,
            if app.selection_attached() { any } else { many },
        ),
        sub(
            "Combine (live)",
            vec![
                when(
                    "Unite",
                    A::LiveCombine(stencilcraft_doc::CombineOp::Unite),
                    app.selected_shapes.len() >= 2,
                ),
                when(
                    "Subtract",
                    A::LiveCombine(stencilcraft_doc::CombineOp::Subtract),
                    app.selected_shapes.len() >= 2,
                ),
                when(
                    "Intersect",
                    A::LiveCombine(stencilcraft_doc::CombineOp::Intersect),
                    app.selected_shapes.len() >= 2,
                ),
                when(
                    "Exclude",
                    A::LiveCombine(stencilcraft_doc::CombineOp::Exclude),
                    app.selected_shapes.len() >= 2,
                ),
                SEP,
                when("Uncombine", A::Uncombine, app.selected_combine().is_some()),
            ],
        ),
        item("Contour…", A::ShowPanel(P::Contour)).into(),
        when("Flatten", A::Flatten, any),
    ]
}

fn type_menu(app: &StencilApp) -> Vec<MenuEntry<A>> {
    let text = app.selected_text_ids().next().is_some();
    let can_insert = text || app.text_session.is_some();
    // A blank text session has no shape to hold whitespace yet.
    let can_insert_space = text
        || app
            .text_session
            .as_ref()
            .is_some_and(|session| session.id.is_some());
    let ((is_bold, is_italic), (can_bold, can_italic)) = app.text_bold_italic_menu_state();
    let recent_fonts = if app.prefs.recent_fonts.is_empty() {
        vec![when("No Recent Fonts", A::NotYet, false)]
    } else {
        app.prefs
            .recent_fonts
            .iter()
            .enumerate()
            .map(|(i, family)| item(family, A::UseRecentFont(i)).literal().into())
            .collect()
    };
    vec![
        sub(
            "Font",
            vec![item("System Fonts…", A::ShowPanel(P::TextStyle)).into()],
        ),
        sub("Recent Fonts", recent_fonts),
        sub(
            "Size",
            vec![item("Custom…", A::ShowPanel(P::TextStyle)).into()],
        ),
        item("Bold", A::ToggleTextBold)
            .enabled(can_bold)
            .check(is_bold)
            .into(),
        item("Italic", A::ToggleTextItalic)
            .enabled(can_italic)
            .check(is_italic)
            .into(),
        SEP,
        item("Glyphs", A::ShowPanel(P::Glyphs)).into(),
        sub(
            "Insert Special Character",
            vec![
                when("Copyright Symbol", A::InsertGlyph('©'), can_insert),
                when(
                    "Registered Trademark Symbol",
                    A::InsertGlyph('®'),
                    can_insert,
                ),
                when("Bullet", A::InsertGlyph('•'), can_insert),
            ],
        ),
        sub(
            "Insert Whitespace Character",
            vec![
                when("Em Space", A::InsertGlyph('\u{2003}'), can_insert_space),
                when("En Space", A::InsertGlyph('\u{2002}'), can_insert_space),
                when(
                    "Nonbreaking Space",
                    A::InsertGlyph('\u{00a0}'),
                    can_insert_space,
                ),
            ],
        ),
        SEP,
        when(
            "Type on a Path",
            A::TypeOnPath,
            text && app.selected_shapes.len() >= 2,
        ),
        when("Curve Text…", A::CurveText, text),
        item("Find Font…", A::ShowPanel(P::TextStyle)).into(),
        sub(
            "Change Case",
            vec![
                when(
                    "UPPERCASE",
                    A::TextChangeCase(stencilcraft_engine::text::TextCase::Upper),
                    text,
                ),
                when(
                    "lowercase",
                    A::TextChangeCase(stencilcraft_engine::text::TextCase::Lower),
                    text,
                ),
                when(
                    "Title Case",
                    A::TextChangeCase(stencilcraft_engine::text::TextCase::Title),
                    text,
                ),
                when(
                    "Sentence case",
                    A::TextChangeCase(stencilcraft_engine::text::TextCase::Sentence),
                    text,
                ),
            ],
        ),
        when(
            "Smart Punctuation…",
            A::OpenSmartPunctuation,
            app.engine.doc.shapes().any(|s| s.text.is_some()),
        ),
        SEP,
        when("Create Outlines", A::TextToOutlines, text),
        when("Ungroup to Letters", A::TextUngroupLetters, text),
        todo("Scale Text Attributes"),
        todo("Show Hidden Characters"),
        SEP,
        item("Character", A::ShowPanel(P::TextStyle))
            .shortcut(Chord::new(Mods::CMD, Key::T))
            .into(),
        item("Paragraph", A::ShowPanel(P::TextStyle))
            .shortcut(Chord::new(CMD_ALT, Key::T))
            .into(),
        item("Place Lettering…", A::PlaceText)
            .shortcut(Chord::new(Mods::NONE, Key::T))
            .into(),
        item("Edit Selected Text…", A::EditText).into(),
        item("Spelling…", A::CheckSpelling)
            .shortcut(Chord::new(Mods::NONE, Key::F7))
            .into(),
    ]
}

fn select(app: &StencilApp) -> Vec<MenuEntry<A>> {
    use crate::selection_menu::SelectionMatch as S;
    let any = !app.selected_shapes.is_empty();
    let text = app.selected_text_ids().next().is_some();
    vec![
        item("All", A::SelectAll)
            .shortcut(Chord::new(Mods::CMD, Key::A))
            .into(),
        item("Deselect", A::Deselect)
            .shortcut(Chord::new(CMD_SHIFT, Key::A))
            .enabled(any)
            .into(),
        when("Reselect", A::Reselect, app.can_reselect()),
        SEP,
        item("Inverse", A::SelectInverse).into(),
        SEP,
        when(
            "Next Object Above",
            A::SelectNextObject { above: true },
            any,
        ),
        when(
            "Next Object Below",
            A::SelectNextObject { above: false },
            any,
        ),
        SEP,
        sub(
            "Same",
            vec![
                todo("Appearance"),
                when(
                    "Fill & Stroke",
                    A::SelectMatching(S::SameFillAndStroke),
                    any,
                ),
                edit("Fill Color", E::SelectSameFill, any),
                todo("Opacity"),
                edit("Stroke Color", E::SelectSameStroke, any),
                when("Stroke Weight", A::SelectMatching(S::SameStrokeWeight), any),
                todo("Graphic Style"),
                todo("Shape"),
                SEP,
                when("Font Family", A::SelectMatching(S::FontFamily), text),
                when(
                    "Font Family & Style",
                    A::SelectMatching(S::FontFamilyStyle),
                    text,
                ),
                when(
                    "Font Family, Style & Size",
                    A::SelectMatching(S::FontFamilyStyleSize),
                    text,
                ),
                when("Font Size", A::SelectMatching(S::FontSize), text),
                when("Text Fill Color", A::SelectMatching(S::TextFill), text),
                when("Text Stroke Color", A::SelectMatching(S::TextStroke), text),
                SEP,
                when("Operation (Cut / Engrave)", A::SelectSameStyle, any),
            ],
        ),
        sub(
            "Object",
            vec![
                when("All on Same Layers", A::SelectSameLayer, any),
                when("Clipping Masks", A::SelectMatching(S::ClippingMasks), true),
                when("Stray Points", A::SelectMatching(S::StrayPoints), true),
                when("Open Paths", A::SelectMatching(S::OpenPaths), true),
                when("All Text Objects", A::SelectMatching(S::TextObjects), true),
            ],
        ),
        item("Select by Color…", A::ShowPanel(P::SelectByColor)).into(),
        SEP,
        item("Save Selection…", A::ShowPanel(P::Selections)).into(),
        when(
            "Update Selection",
            A::UpdateSelection,
            any && app
                .active_saved_selection
                .is_some_and(|i| i < app.saved_selections.len()),
        ),
        item("Edit Selection…", A::ShowPanel(P::Selections)).into(),
    ]
}

/// An Effect menu item opening the Effects panel.
fn eff(label: &str, menu: crate::effects::EffectMenu) -> MenuEntry<A> {
    item(label, A::OpenEffect(menu)).into()
}

fn effect(app: &StencilApp) -> Vec<MenuEntry<A>> {
    use crate::effects::EffectMenu as M;
    let any = !app.selected_shapes.is_empty();
    vec![
        item("Apply Last Effect", A::ApplyLastEffect).into(),
        SEP,
        sub(
            "Path",
            vec![
                item("Offset…", A::Edit(E::Offset { internal: false })).into(),
                item("Internal Offset…", A::Edit(E::Offset { internal: true })).into(),
                eff("Smooth…", M::Smooth),
            ],
        ),
        sub(
            "Distort & Transform",
            vec![
                item("Shear…", A::ShowPanel(P::Transform)).into(),
                when(
                    "Free Distort",
                    A::BeginDistort {
                        rows: 1,
                        columns: 1,
                    },
                    any,
                ),
                when(
                    "Lattice Distort…",
                    A::BeginDistort {
                        rows: 3,
                        columns: 3,
                    },
                    any,
                ),
            ],
        ),
        sub(
            "Warp",
            vec![
                eff("Arc", M::WarpArc),
                eff("Flag", M::WarpFlag),
                eff("Bulge", M::WarpBulge),
                eff("Perspective…", M::WarpPerspective),
                eff("Conical…", M::WarpConical),
            ],
        ),
        sub(
            "Raster Effects",
            vec![
                eff("Image Effects…", M::ImageEffects),
                eff("Reduce Colours…", M::ReduceColours),
                eff("Despeckle…", M::Despeckle),
                eff("Remove Background…", M::RemoveBackground),
                item("Erase…", A::ShowPanel(P::EraseColour)).into(),
            ],
        ),
        item("Trace Image…", A::ShowPanel(P::Trace)).into(),
        SEP,
        item("Kerf Compensation…", A::ToggleKerfPreview).into(),
        eff("Bridges…", M::Bridges),
        eff("Weed Lines and Border…", M::WeedLines),
        eff("Sketch Fill…", M::SketchFill),
        eff("Stipple…", M::Stipple),
        eff("Emboss / Deboss Patterns…", M::EmbossPattern),
        eff("Rhinestone…", M::Rhinestone),
        eff("Leather Punch…", M::LeatherPunch),
        eff("Release Effects", M::ReleaseEffects),
        eff("Lattice…", M::Lattice),
        eff("Pop-up Card…", M::PopupCard),
        eff("Puzzle…", M::Puzzle),
    ]
}

/// View › Zoom presets (Silhouette Studio's list).
const ZOOM_PRESETS: [u16; 8] = [25, 33, 50, 75, 100, 150, 200, 400];

fn view(app: &StencilApp) -> Vec<MenuEntry<A>> {
    vec![
        item("Outline", A::ToggleOutlineView)
            .check(app.prefs.outline_view)
            .into(),
        todo("Pixel Preview"),
        todo("Trim View"),
        item("Presentation Mode", A::TogglePresentationMode)
            .check(app.presentation_mode)
            .into(),
        sub(
            "Screen Mode",
            vec![
                item("Normal Screen Mode", A::SetScreenMode(false))
                    .check(!app.fullscreen)
                    .into(),
                item("Full Screen Mode", A::SetScreenMode(true))
                    .check(app.fullscreen)
                    .into(),
            ],
        ),
        SEP,
        item("Zoom In", A::ZoomIn)
            .shortcut(Chord::new(Mods::CMD, Key::Plus))
            .into(),
        item("Zoom Out", A::ZoomOut)
            .shortcut(Chord::new(Mods::CMD, Key::Minus))
            .into(),
        item("Fit Page in Window", A::FitView)
            .shortcut(Chord::new(Mods::NONE, Key::F))
            .into(),
        item("Actual Size", A::ActualSize)
            .shortcut(Chord::new(Mods::CMD, Key::Num1))
            .into(),
        item("Zoom to Selection", A::ZoomSelection)
            .shortcut(Chord::new(CMD_ALT, Key::Num0))
            .enabled(!app.selected_shapes.is_empty())
            .into(),
        item("Center Page", A::CenterView)
            .shortcut(Chord::new(Mods::NONE, Key::C))
            .into(),
        sub(
            "Zoom Presets",
            ZOOM_PRESETS
                .iter()
                .map(|&percent| {
                    let current = (app.view.zoom * 100.0).round() as i64 == i64::from(percent);
                    item(&format!("{percent}%"), A::ZoomPercent(percent))
                        .radio(current)
                        .into()
                })
                .collect(),
        ),
        SEP,
        sub(
            "Rotate View",
            (0..4u8)
                .map(|turns| {
                    item(&format!("{}°", u16::from(turns) * 90), A::RotateView(turns))
                        .radio(app.view.quarter_turns % 4 == turns)
                        .into()
                })
                .collect(),
        ),
        item("Reset Rotate View", A::RotateView(0)).into(),
        SEP,
        sub(
            "Rulers",
            vec![
                item("Show Rulers", A::ToggleRulers)
                    .shortcut(Chord::new(CMD_SHIFT, Key::R))
                    .check(app.prefs.show_rulers)
                    .into(),
            ],
        ),
        sub(
            "Guides",
            vec![
                item("Show Guides", A::ToggleShowGuides)
                    .shortcut(Chord::new(Mods::CMD, Key::Semicolon))
                    .check(app.prefs.show_guides)
                    .into(),
                item("Lock Guides", A::ToggleLockGuides)
                    .shortcut(Chord::new(CMD_ALT, Key::Semicolon))
                    .check(app.guides_locked())
                    .enabled(!app.engine.doc.guides.is_empty())
                    .into(),
                item("Make Guides", A::MakeGuides)
                    .shortcut(Chord::new(Mods::CMD, Key::Num5))
                    .enabled(!app.selected_shapes.is_empty())
                    .into(),
                item("Release Guides", A::ReleaseGuides)
                    .shortcut(Chord::new(CMD_ALT, Key::Num5))
                    .enabled(app.engine.doc.guides.iter().any(|g| !g.locked))
                    .into(),
                item("Clear Guides", A::ClearGuides)
                    .enabled(app.engine.doc.guides.iter().any(|g| !g.locked))
                    .into(),
            ],
        ),
        item("Smart Guides", A::ToggleSmartGuides)
            .shortcut(Chord::new(Mods::CMD, Key::U))
            .check(app.prefs.smart_guides)
            .into(),
        item("Show Grid", A::ToggleGrid)
            .shortcut(Chord::new(Mods::CMD, Key::Quote))
            .check(app.prefs.show_grid)
            .into(),
        item("Snap to Grid", A::ToggleSnapGrid)
            .shortcut(Chord::new(CMD_SHIFT, Key::Quote))
            .check(app.engine.doc.snap.grid)
            .into(),
        item("Snap to Point", A::ToggleSnapPoint)
            .shortcut(Chord::new(CMD_ALT, Key::Quote))
            .check(app.engine.doc.snap.points)
            .into(),
        item("Smart Snapping", A::ToggleSmartSnapping)
            .check(app.engine.doc.snap.objects)
            .into(),
        SEP,
        item("Grid Options…", A::ShowPanel(P::PageSetup)).into(),
        item("Show Print Border", A::TogglePrintBorder)
            .shortcut(Chord::new(CMD_SHIFT, Key::P))
            .check(app.prefs.show_print_border)
            .into(),
        item("Show Cut Border", A::ToggleCutBorder)
            .shortcut(Chord::new(CMD_SHIFT, Key::L))
            .check(app.prefs.show_cut_border)
            .into(),
        item("Show Dimensions", A::ToggleDimensions)
            .check(app.prefs.show_dimensions)
            .into(),
        item("Preview Kerf Compensation", A::ToggleKerfPreview)
            .check(app.kerf_preview)
            .into(),
        item("Registration Marks", A::TogglePrintCutMarks)
            .check(app.prefs.print_cut_marks)
            .into(),
        item("Design Page Settings…", A::ShowPanel(P::PageSetup)).into(),
        SEP,
        item("Show Design", A::ShowDesign)
            .radio(!app.send_mode)
            .into(),
        item("Show Send", A::ShowSend).radio(app.send_mode).into(),
    ]
}

fn panels(app: &StencilApp) -> Vec<MenuEntry<A>> {
    use crate::effects::EffectMenu as M;
    use stencilcraft_ui_egui::ColorTheme;
    let mut rows = vec![
        sub(
            "Workspace",
            vec![
                item("Reset Workspace", A::ResetWorkspace).into(),
                item("Starter Mode", A::ToggleStarterMode)
                    .check(app.prefs.starter_mode)
                    .into(),
                sub(
                    "Theme",
                    vec![
                        item("Dark", A::SetTheme(ColorTheme::Dark))
                            .radio(app.theme == ColorTheme::Dark)
                            .into(),
                        item("Light", A::SetTheme(ColorTheme::Light))
                            .radio(app.theme == ColorTheme::Light)
                            .into(),
                    ],
                ),
            ],
        ),
        SEP,
        item("Tools", A::ShowPanel(crate::WorkspacePanel::Tools)).into(),
        SEP,
        item("Actions", A::ShowPanel(P::Actions)).into(),
        item("Align", A::ShowPanel(P::Transform)).into(),
        item("Color", A::ShowPanel(P::FillColor)).into(),
        item("Geometry", A::ShowPanel(crate::WorkspacePanel::Geometry)).into(),
        item("Graphic Styles", A::ShowPanel(P::GraphicStyles)).into(),
        item("History", A::ShowPanel(P::History)).into(),
        item("Image Trace", A::ShowPanel(P::Trace)).into(),
        item("Layers", A::ShowPanel(crate::WorkspacePanel::Layers)).into(),
        item("Libraries", A::ShowPanel(P::Library)).into(),
        item(
            "Operations",
            A::ShowPanel(crate::WorkspacePanel::Operations),
        )
        .into(),
        item("G-code Preview", A::ToggleGcodePreview)
            .check(app.workspace.layout().contains(&P::GcodePreview))
            .into(),
        item("Pathfinder", A::ShowPanel(P::Modify)).into(),
        item("Profiles", A::ShowPanel(crate::WorkspacePanel::Profiles)).into(),
        item("Properties", A::ShowPanel(crate::WorkspacePanel::Inspector)).into(),
        item("Stroke", A::ShowPanel(P::LineStyle)).into(),
        item("Swatches", A::ShowPanel(P::FillColor)).into(),
        item("Transform", A::ShowPanel(P::Transform)).into(),
        sub(
            "Type",
            vec![
                item("Character", A::ShowPanel(P::TextStyle)).into(),
                item("Glyphs", A::ShowPanel(P::Glyphs)).into(),
                item("Paragraph", A::ShowPanel(P::TextStyle)).into(),
            ],
        ),
        SEP,
        item("Page Setup", A::ShowPanel(P::PageSetup)).into(),
        item("PixScan", A::ShowPanel(P::PixScan)).into(),
        item("Select by Color", A::ShowPanel(P::SelectByColor)).into(),
        eff("Image Effects", M::ImageEffects),
        item("Text Style", A::ShowPanel(P::TextStyle)).into(),
        item("Spelling", A::CheckSpelling).into(),
        item("Replicate", A::ShowPanel(P::Replicate)).into(),
        item("Offset", A::ShowPanel(P::Offset)).into(),
        eff("Pop up", M::PopupCard),
        eff("Sketch", M::SketchFill),
        eff("Specialty", M::Rhinestone),
        item("Print & Cut", A::ShowPanel(P::PrintCut)).into(),
        item("Point Editing", A::ShowPanel(P::Points)).into(),
        item("Recolor Artwork", A::ShowPanel(P::SelectByColor)).into(),
        item("Templates", A::ShowPanel(P::Templates)).into(),
        item("Contour", A::ShowPanel(P::Contour)).into(),
        item("Distort", A::ShowPanel(P::Distort)).into(),
        item("Erase Color", A::ShowPanel(P::EraseColour)).into(),
        item("Selections", A::ShowPanel(P::Selections)).into(),
    ];
    let tabs = app.menu_tabs();
    if !tabs.is_empty() {
        rows.push(SEP);
        rows.extend(tabs.into_iter().map(|(id, name, active)| {
            item(&name, A::ActivateTab(id))
                .literal()
                .radio(active)
                .into()
        }));
    }
    rows
}

/// A Machine › Send Mode radio item.
fn send_mode(app: &StencilApp, label: &str, mode: crate::send_modes::SendMode) -> MenuEntry<A> {
    item(label, A::SetSendMode(mode))
        .radio(app.send.mode == mode)
        .into()
}

fn machine(app: &StencilApp) -> Vec<MenuEntry<A>> {
    let caps = crate::machine_catalog::caps(app.send.model);
    let direct = caps.is_some_and(crate::machine_catalog::direct);
    if !direct {
        let has_work = app.engine.doc.shape_count() > 0 || !app.engine.doc.images.is_empty();
        let mut entries = vec![
            item("Make…", A::ShowSend)
                .shortcut(Chord::new(Mods::CMD, Key::L))
                .into(),
            item("Page Setup…", A::ShowPanel(P::PageSetup)).into(),
            SEP,
            when("Dry Run (G-code)", A::DryRun, has_work),
            item("Export G-code for Laser…", A::ExportGcode).into(),
        ];
        if app.send.busy {
            entries.push(SEP);
            entries.push(when("Cancel", A::CancelSend, true));
        }
        return entries;
    }
    vec![
        item("Send…", A::ShowSend)
            .shortcut(Chord::new(Mods::CMD, Key::L))
            .into(),
        item(
            "Connect / Rescan Devices",
            A::Machine(crate::machine_menu::MachineAction::Rescan),
        )
        .into(),
        sub(
            "Send Mode",
            vec![
                send_mode(app, "Standard", crate::send_modes::SendMode::Standard),
                send_mode(app, "By Line Color", crate::send_modes::SendMode::LineColor),
                send_mode(app, "By Fill Color", crate::send_modes::SendMode::FillColor),
                send_mode(app, "By Layer", crate::send_modes::SendMode::Layer),
            ],
        ),
        item("Tool Holders…", A::ShowSend).into(),
        item("Material Settings…", A::ShowSend).into(),
        item("Mat Preview", A::ToggleMatPreview)
            .check(app.prefs.mat_preview)
            .into(),
        item("Mirror on Mat", A::ToggleMirror)
            .check(app.send.mirror)
            .into(),
        sub(
            "Load Type",
            vec![
                item("On Mat", A::LoadOnMat(true))
                    .enabled(crate::machine_catalog::has_mats(app.send.model))
                    .radio(app.mat != stencilcraft_machine::Mat::None)
                    .into(),
                item("Without Mat / Roll", A::LoadOnMat(false))
                    .radio(app.mat == stencilcraft_machine::Mat::None)
                    .into(),
            ],
        ),
        SEP,
        item(
            "Test Cut",
            A::Machine(crate::machine_menu::MachineAction::TestCut),
        )
        .into(),
        when(
            "Dry Run (G-code)",
            A::DryRun,
            app.engine.doc.shape_count() > 0 || !app.engine.doc.images.is_empty(),
        ),
        item("Cut", A::Machine(crate::machine_menu::MachineAction::Cut))
            .enabled(app.engine.doc.shape_count() > 0)
            .into(),
        todo("Pause"),
        when("Cancel", A::CancelSend, app.send.busy),
        SEP,
        todo("Load / Unload Media"),
        todo("Register Print & Cut Marks"),
        todo("Calibration…"),
        SEP,
        item("Export G-code for Laser…", A::ExportGcode).into(),
        todo("Multi-Cutter Jobs…"),
    ]
}

fn help() -> Vec<MenuEntry<A>> {
    vec![
        item("Documentation", A::HelpManual)
            .shortcut(Chord::new(Mods::NONE, Key::F1))
            .into(),
        item("Keyboard Shortcuts", A::HelpCheatsheet).into(),
        item("Tutorials", A::HelpManual).into(),
        item("Design File Compatibility", A::HelpFileCompatibility).into(),
        SEP,
        item("About StencilCraft", A::HelpAbout).into(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walk(entries: &[MenuEntry<A>], out: &mut Vec<(String, bool, A)>) {
        for entry in entries {
            if let Some(item) = entry.item() {
                if let Some(children) = item.children() {
                    walk(children, out);
                } else if let Some(command) = item.command() {
                    out.push((item.label().to_string(), item.is_enabled(), *command));
                }
            }
        }
    }

    /// Every label of `entries`, submenus and their rows, depth first.
    fn all_items<'a>(entries: &'a [MenuEntry<A>], out: &mut Vec<&'a MenuItem<A>>) {
        for entry in entries {
            if let Some(item) = entry.item() {
                out.push(item);
                if let Some(children) = item.children() {
                    all_items(children, out);
                }
            }
        }
    }

    /// Every leaf as "Menu › Submenu › Row", with enabled state and command.
    fn leaves(items: &[MenuItem<A>], prefix: &str, out: &mut Vec<(String, bool, A)>) {
        fn walk(entries: &[MenuEntry<A>], prefix: &str, out: &mut Vec<(String, bool, A)>) {
            for entry in entries {
                let Some(item) = entry.item() else { continue };
                let path = format!("{prefix} › {}", item.label());
                if let Some(children) = item.children() {
                    walk(children, &path, out);
                } else if let Some(command) = item.command() {
                    out.push((path, item.is_enabled(), *command));
                }
            }
        }
        for item in items {
            let path = if prefix.is_empty() {
                item.label().to_string()
            } else {
                format!("{prefix} › {}", item.label())
            };
            if let Some(children) = item.children() {
                walk(children, &path, out);
            } else if let Some(command) = item.command() {
                out.push((path, item.is_enabled(), *command));
            }
        }
    }

    /// A menu path that is live must do something: a `NotYet` row is a planned row and
    /// stays disabled. This is the sweep that would have caught Dry Run doing nothing.
    #[test]
    fn every_enabled_menu_row_has_a_handler_and_the_phase_paths_are_there() {
        let mut app = StencilApp::new(None);
        app.engine
            .run(stencilcraft_engine::Command::ShapeAddRect {
                x: 10.0,
                y: 10.0,
                width: 20.0,
                height: 20.0,
            })
            .expect("add a shape");
        let mut out = Vec::new();
        leaves(&build(&app), "", &mut out);

        for (path, enabled, action) in &out {
            if *enabled {
                assert_ne!(
                    *action,
                    A::NotYet,
                    "the enabled menu row {path:?} is a placeholder"
                );
            }
        }
        assert!(
            out.iter()
                .any(|(_, enabled, action)| !enabled && *action == A::NotYet),
            "the table still names its planned rows explicitly"
        );

        for path in [
            "Machine › Dry Run (G-code)",
            "Machine › Export G-code for Laser…",
            "File › Open…",
            "File › Save As…",
            "File › Import › Image…",
            "File › Import › SVG…",
            "File › Import › DXF…",
            "File › Export › Export As SVG…",
            "File › Export › DXF (R2000 ASCII)…",
        ] {
            let row = out
                .iter()
                .find(|(p, _, _)| p == path)
                .unwrap_or_else(|| panic!("no menu row {path:?}"));
            assert!(row.1, "the menu row {path:?} is enabled on a document");
        }
    }

    #[test]
    fn menu_labels_show_their_ampersands() {
        // Regression: the pin's menu read the `&` of "Print & Cut" as a mnemonic marker and
        // showed "Print  Cut" (Panels, File › Export).
        let app = StencilApp::new(None);
        let menus = build(&app);
        let mut items: Vec<&MenuItem<A>> = menus.iter().collect();
        for menu in &menus {
            all_items(menu.children().unwrap_or_default(), &mut items);
        }
        let folder = craft_i18n::Folder::new("en");
        let mut ampersands = 0;
        for item in items {
            let (shown, _) = craft_keymap::mnemonic::marked(&item.shown_label(), &folder);
            assert_eq!(shown, item.label(), "the menu shows {:?}", item.label());
            ampersands += usize::from(item.label().contains('&'));
        }
        assert!(
            ampersands >= 2,
            "Print & Cut is in Window and File › Export"
        );
    }

    #[test]
    fn top_level_order_follows_the_menu_map() {
        let app = StencilApp::new(None);
        let names: Vec<String> = build(&app).iter().map(|m| m.label().to_string()).collect();
        assert_eq!(
            names,
            [
                "File", "Edit", "Object", "Type", "Select", "Effect", "Machine", "View", "Window",
                "Help"
            ]
        );
    }

    #[test]
    fn window_menu_switches_documents_by_stable_id() {
        let mut app = StencilApp::new(None);
        let first = app.menu_tabs()[0].0;
        assert!(app.open_blank_tab());
        let second = app
            .menu_tabs()
            .into_iter()
            .find(|(_, _, active)| *active)
            .unwrap()
            .0;
        assert_ne!(first, second);
        let mut items = Vec::new();
        walk(&panels(&app), &mut items);
        assert!(
            items
                .iter()
                .any(|(_, enabled, action)| *enabled && *action == A::ActivateTab(first))
        );
        app.handle_menu_action(A::ActivateTab(first));
        assert!(
            app.menu_tabs()
                .iter()
                .any(|(id, _, active)| *id == first && *active)
        );
        assert!(
            app.menu_tabs()
                .iter()
                .any(|(id, _, active)| *id == second && !*active)
        );
    }

    #[test]
    fn planned_items_are_disabled_and_never_dispatch() {
        let app = StencilApp::new(None);
        let mut items = Vec::new();
        for menu in build(&app) {
            walk(menu.children().unwrap_or_default(), &mut items);
        }
        assert!(items.len() > 150, "menu has {} leaf items", items.len());
        for (label, enabled, command) in &items {
            if *command == A::NotYet {
                assert!(!enabled, "{label} is planned but enabled");
            }
        }
        let send_item = if crate::machine_catalog::caps(app.send.model)
            .is_some_and(crate::machine_catalog::direct)
        {
            "Send…"
        } else {
            "Make…"
        };
        for wanted in ["Weld", "Paste in Front", "Make", send_item, "Inverse"] {
            assert!(items.iter().any(|(l, ..)| l == wanted), "missing {wanted}");
        }
        // Items whose engine commands exist now dispatch them instead of the placeholder.
        for wired in [
            "Duplicate Left",
            "Fill Page",
            "Rotate Three Copies",
            "Row of Four",
            "Column of Three",
            "Mirror Above",
            "Selection",
            "Unlock All",
            "Selection",
            "Show All",
            "Expand Shape",
            "Make",
            "Release",
            "Simplify…",
            "Reverse Path Direction",
            "Add Anchor Points",
            "Join",
            "Average & Join",
            "Clean Up",
            "Break at Point",
            "Offset Path…",
            "Outline Stroke",
            "Internal Offset…",
            "Subtract All",
            "Flip Horizontal",
            "Flip Vertical",
            "Shear…",
            "Transform Again",
            "Transform Each…",
            "Distribute Spacing by Value…",
            "Horizontal & Vertical Align Center",
            "Horizontal Distribute Left",
            "Horizontal Distribute Center",
            "Horizontal Distribute Right",
            "Vertical Distribute Top",
            "Vertical Distribute Center",
            "Vertical Distribute Bottom",
            "Fill Color",
            "Stroke Color",
            "Fill & Stroke",
            "Stroke Weight",
            "Reselect",
            "Clipping Masks",
            "Stray Points",
            "All Artwork Above",
            "Other Layers",
            "Unselected Artwork",
            "Replicate",
            "Offset",
            "Zoom to Selection",
            "200%",
            "90°",
            "Snap to Grid",
            "Smart Snapping",
            "Smart Guides",
            "Snap to Point",
            "Show Guides",
            "Lock Guides",
            "Make Guides",
            "Release Guides",
            "Clear Guides",
            "Paste in Back",
            "Create Outlines",
            "Bold",
            "Italic",
            "UPPERCASE",
            "lowercase",
            "Title Case",
            "Sentence case",
            "Ungroup to Letters",
            "Next Object Above",
            "Next Object Below",
            "Detach Lines",
            "Close All",
            "Revert",
            "Place…",
            "Export Selection…",
        ] {
            let found: Vec<_> = items.iter().filter(|(l, ..)| l == wired).collect();
            assert!(!found.is_empty(), "missing {wired}");
            assert!(
                found.iter().any(|(_, _, command)| *command != A::NotYet),
                "{wired} is still a placeholder"
            );
        }
    }

    #[test]
    fn literal_document_and_layer_names_bypass_translation() {
        let mut app = StencilApp::new(None);
        app.recent_files = vec!["/tmp/Cut".to_owned(), "/tmp/Print & Cut".to_owned()];
        app.doc_title = "Cut".to_owned();
        app.run_command(stencilcraft_engine::Command::LayerAdd {
            name: "Cut".to_owned(),
            operation: None,
        });

        let previous = crate::i18n::current();
        let catalog = crate::i18n::shared();
        if let Some(entry) = crate::i18n::languages().iter().find(|entry| {
            entry.lang != craft_i18n::Lang::EN && catalog.t(entry.lang, "Cut") != "Cut"
        }) {
            crate::i18n::set_current(entry.lang);
        }

        let menus = build(&app);
        let mut items: Vec<&MenuItem<A>> = Vec::new();
        for menu in &menus {
            all_items(menu.children().unwrap_or_default(), &mut items);
        }

        let recent_cut = items
            .iter()
            .find(|item| matches!(item.command(), Some(A::OpenRecent(0))))
            .expect("first recent document menu item");
        assert_eq!(recent_cut.shown_label(), "Cut");

        let recent_amp = items
            .iter()
            .find(|item| matches!(item.command(), Some(A::OpenRecent(1))))
            .expect("second recent document menu item");
        assert_eq!(recent_amp.shown_label(), "Print && Cut");

        let send_to_cut_layer = items
            .iter()
            .rev()
            .find(|item| matches!(item.command(), Some(A::SendToLayer(_)) if item.label() == "Cut"))
            .expect("Send to Layer item for layer named Cut");
        assert_eq!(send_to_cut_layer.shown_label(), "Cut");
        let document_tab = items
            .iter()
            .find(|item| matches!(item.command(), Some(A::ActivateTab(_))))
            .expect("active document menu item");
        assert_eq!(document_tab.shown_label(), "Cut");

        crate::i18n::set_current(previous);
    }

    #[test]
    fn non_direct_machine_menu_keeps_cancel_only_while_busy() {
        let mut app = StencilApp::new(None);
        app.send.model = crate::machine_catalog::DESIGN_ONLY;
        app.send.busy = false;
        let mut idle = Vec::new();
        walk(&machine(&app), &mut idle);
        assert!(!idle.iter().any(|(_, _, action)| *action == A::CancelSend));
        assert!(
            idle.iter()
                .any(|(label, _, action)| label == "Dry Run (G-code)" && *action == A::DryRun)
        );
        assert!(
            idle.iter()
                .any(|(label, _, action)| label == "Export G-code for Laser…"
                    && *action == A::ExportGcode)
        );

        app.send.busy = true;
        let mut busy = Vec::new();
        walk(&machine(&app), &mut busy);
        assert!(busy.iter().any(|(label, enabled, action)| label == "Cancel"
            && *enabled
            && *action == A::CancelSend));
    }
}

#[cfg(target_arch = "wasm32")]
pub fn build_web(app: &StencilApp) -> Vec<MenuItem<A>> {
    fn prune(item: &mut MenuItem<A>) -> bool {
        if let Some(children) = &mut item.children {
            children.retain_mut(|entry| match entry {
                MenuEntry::Item(child) => prune(child),
                MenuEntry::Separator => true,
            });
            let mut separator = true;
            children.retain(|entry| match entry {
                MenuEntry::Item(_) => {
                    separator = false;
                    true
                }
                MenuEntry::Separator => !std::mem::replace(&mut separator, true),
            });
            if separator {
                children.pop();
            }
            if children.is_empty() {
                return false;
            }
        }
        item.command.is_none_or(crate::web::action_available)
    }
    let mut menus = build(app);
    menus.retain_mut(prune);
    menus
}
