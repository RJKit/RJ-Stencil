//! StencilCraft's host of the framework runtime: the embed hooks its eframe `App` calls
//! (docs/craft-framework.md section 2.2 of craft-libs), and the reads of the keys the runtime
//! routes to the window instead of to egui.

use std::sync::{Arc, Mutex, OnceLock};

use eframe::egui;

#[cfg(not(target_arch = "wasm32"))]
use craft_host::target::Backend;
#[cfg(any(test, target_arch = "wasm32"))]
use craft_host::target::Caps;
use craft_host::target::ShellInfo;
use craft_host::{AppInfo, Host};
use craft_i18n::Lang;
use craft_keymap::{Chord, Key, Mods};
use craft_ui::contract::Tracked;
use craft_ui::fonts::{I18nScripts, UiFonts};
use craft_ui::runtime::InstallSpec;
use craft_ui::runtime::commands::{
    AppCatalog, Binding, CommandDef, CommandInput, CommandKind, CommandSet, CommandState,
    CommandStates, Dispatch, EditCommands, FirePhase, Scope,
};
use craft_ui::runtime::env::Direction;
#[cfg(not(target_arch = "wasm32"))]
use craft_ui::runtime::env::SystemReader;
use craft_ui::runtime::focus::{EditSet, KeyUse};
use craft_ui::runtime::frame::FrameInput;
use craft_ui::runtime::keys::{Intent, with_window_intents};
use craft_ui::shell::embed;
pub use craft_ui::shell::embed::CloseDecision;
#[cfg(any(test, target_arch = "wasm32"))]
use craft_window::system::NoWindows;
#[cfg(not(target_arch = "wasm32"))]
use craft_window::system::SystemWindows;
use craft_window::system::WindowSystem;

/// The settings folder name and display name the framework's dialogs and the window host use.
const APP: AppInfo = AppInfo {
    id: "stencilcraft",
    name: "StencilCraft",
    version: env!("CARGO_PKG_VERSION"),
};

/// Base host configured with shared `I18n`, specialized per active `Lang` without bumping
/// `Host::generation()` between frames when the language is unchanged.
fn host_for(lang: Lang) -> Arc<Host> {
    static BASE: OnceLock<Host> = OnceLock::new();
    static CACHED: Mutex<Option<(Lang, Arc<Host>)>> = Mutex::new(None);
    let base = BASE.get_or_init(|| Host::builder(APP).i18n(crate::i18n::shared()).build());
    let mut guard = CACHED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((cached_lang, cached_host)) = guard.as_ref()
        && *cached_lang == lang
    {
        return Arc::clone(cached_host);
    }
    let next = Arc::new(base.with_lang(lang));
    *guard = Some((lang, Arc::clone(&next)));
    next
}

/// The rail's existing tool table is also the source of command metadata. Register the
/// labels/icons/chords with the command board without moving legacy key dispatch yet.
pub(crate) fn tool_catalog(lang: Lang) -> Option<AppCatalog> {
    static CACHED: Mutex<Option<(Lang, Option<AppCatalog>)>> = Mutex::new(None);
    let mut guard = CACHED
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some((cached_lang, catalog)) = guard.as_ref()
        && *cached_lang == lang
    {
        return catalog.clone();
    }
    let generation = crate::i18n::languages()
        .iter()
        .position(|entry| entry.lang == lang)
        .unwrap_or(0) as u64;
    let build = || -> Result<AppCatalog, String> {
        let mut defs = Vec::new();
        for (_, tools) in crate::TOOL_GROUPS {
            for (tool, label, shortcut) in *tools {
                let mut def =
                    CommandDef::new(tool.command_id(), crate::i18n::t(label), Scope::app())
                        .with_icon(tool.icon_name())
                        .with_kind(CommandKind::Tool {
                            group: Some("stencilcraft.editor".to_owned()),
                        })
                        .with_dispatch(Dispatch::App);
                if let Some(shortcut) = shortcut {
                    // Preserve the old advertised shortcut. Its raw key handler remains the owner.
                    let binding = Binding::parse(shortcut).map_err(|e| e.to_string())?;
                    def = def.with_default(binding);
                }
                defs.push(def);
            }
        }
        AppCatalog::new(defs, generation).map_err(|e| e.to_string())
    };
    let catalog = match build() {
        Ok(catalog) => Some(catalog),
        Err(error) => {
            eprintln!("could not register StencilCraft tool commands: {error}");
            None
        }
    };
    *guard = Some((lang, catalog.clone()));
    catalog
}

fn ui_fonts_for(lang: Lang) -> UiFonts<'static> {
    let fonts = UiFonts::new(&I18nScripts).ui_language(crate::i18n::code(lang));
    // The native build does not embed the suite's script fonts. Let the shared
    // loader register installed fonts when a label needs glyphs outside the
    // default faces. The same configuration is used on language changes.
    #[cfg(not(target_arch = "wasm32"))]
    let fonts = fonts.on_demand(Arc::new(craft_ui::fonts::SystemCandidates));
    fonts
}

/// Workers have no current UI pass. Wake the root window that owns the
/// document even if a different viewport is rendering when a job finishes.
pub(crate) fn root_wake(ctx: &egui::Context) -> craft_host::Wake {
    let ctx = ctx.clone();
    craft_host::Wake::new(move || ctx.request_repaint_of(egui::ViewportId::ROOT))
}

/// Installs the runtime on the native app's context, with the platform's windows and the
/// window frame `frame` decided at start, then the interface fonts. Call once, from eframe's
/// creator.
#[cfg(not(target_arch = "wasm32"))]
pub fn install(
    cc: &eframe::CreationContext<'_>,
    frame: craft_window::policy::Decision,
) -> Result<(), String> {
    use craft_platform::clipboard::{Clipboard, SystemClipboard};
    let ctx = &cc.egui_ctx;
    let clipboard = SystemClipboard::new().with_wayland_display(cc.winit_window().cloned());
    let wake = root_wake(ctx);
    let system = SystemReader::start(move || wake.wake());
    let spec = spec(
        ShellInfo::default().backend(Backend::from_env()),
        Arc::new(SystemWindows),
    )
    .system(system)
    .clipboard(Clipboard::new(clipboard))
    .frame(frame);
    install_spec(ctx, spec)
}

/// Installs the runtime with no window system: for every test harness that runs the app's UI.
#[cfg(any(test, target_arch = "wasm32"))]
pub fn install_headless(ctx: &egui::Context) -> Result<(), String> {
    #[cfg(not(test))]
    let mut shell = ShellInfo::default();
    // Tests run as Linux on every machine. The harness tells egui so after this setup, and a
    // shell that took macOS from the build would read Cmd+Z in another way than egui.
    #[cfg(test)]
    let mut shell = {
        use craft_host::target::Os;
        ctx.set_os(egui::os::OperatingSystem::Nix);
        ShellInfo::default()
            .os(Os::Linux)
            .caps(Caps::native(Os::Linux))
    };
    // The harness reads the accessibility tree of the window, which has no native menu bar:
    // macOS would otherwise hand the menu to the screen's bar and draw none in the window.
    shell.caps.remove(Caps::NATIVE_MENU_BAR);
    install_spec(ctx, spec(shell, Arc::new(NoWindows)))
}

fn spec(shell: ShellInfo, windows: Arc<dyn WindowSystem>) -> InstallSpec {
    InstallSpec::new(shell, windows).app_id(APP.id)
}

fn install_spec(ctx: &egui::Context, spec: InstallSpec) -> Result<(), String> {
    let codes: Vec<&'static str> = crate::i18n::languages().iter().map(|l| l.code).collect();
    let lang = crate::i18n::current();
    let fonts = ui_fonts_for(lang).languages(&codes);
    embed::install(ctx, spec, &fonts)
        .map(|_| ())
        .map_err(|error| format!("the runtime could not be installed: {error}"))
}

/// Re-installs the UI font stack when the active language changes so script shaping/fallbacks match.
pub fn install_fonts(ctx: &egui::Context, lang: Lang) {
    let codes: Vec<&'static str> = crate::i18n::languages().iter().map(|l| l.code).collect();
    let _ = ui_fonts_for(lang).languages(&codes).install(ctx);
}

/// Whether the app currently accepts document undo, redo and clipboard commands.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CommandAvailability {
    pub can_undo: bool,
    pub can_redo: bool,
    pub can_copy: bool,
    pub can_cut: bool,
    pub can_paste: bool,
}

/// An app-scope command emitted by the framework runtime (`FrameOutput::fired` or
/// `commands::take_key_fired`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FiredAction {
    Tool(crate::ActiveTool),
    Undo,
    Redo,
    Copy,
    Cut,
    Paste { shift: bool, text: Option<String> },
}

/// App-scope command states published to the framework runtime each frame.
#[derive(Default)]
pub struct CommandBridge {
    availability: Option<CommandAvailability>,
    states: Option<Tracked<CommandStates>>,
}

impl CommandBridge {
    fn sync(&mut self, availability: CommandAvailability) -> &Tracked<CommandStates> {
        let states = self
            .states
            .get_or_insert_with(|| Tracked::new(CommandStates::new()));
        if self.availability != Some(availability) {
            self.availability = Some(availability);
            states.edit(|states| {
                states.set(
                    EditCommands::Undo,
                    CommandState::new().enabled(availability.can_undo),
                );
                states.set(
                    EditCommands::Redo,
                    CommandState::new().enabled(availability.can_redo),
                );
                states.set(
                    EditCommands::Copy,
                    CommandState::new().enabled(availability.can_copy),
                );
                states.set(
                    EditCommands::Cut,
                    CommandState::new().enabled(availability.can_cut),
                );
                states.set(
                    EditCommands::Paste,
                    CommandState::new().enabled(availability.can_paste),
                );
            });
        }
        states
    }
}

/// Decodes a runtime-fired app-scope command into a StencilCraft action.
pub(crate) fn decode_fired(fired: &craft_ui::runtime::commands::Fired) -> Option<FiredAction> {
    match EditCommands::from_ref(&fired.command) {
        Some(EditCommands::Undo) if matches!(fired.phase, FirePhase::Press | FirePhase::Repeat) => {
            Some(FiredAction::Undo)
        }
        Some(EditCommands::Redo) if matches!(fired.phase, FirePhase::Press | FirePhase::Repeat) => {
            Some(FiredAction::Redo)
        }
        Some(EditCommands::Copy) if fired.phase == FirePhase::Press => Some(FiredAction::Copy),
        Some(EditCommands::Cut) if fired.phase == FirePhase::Press => Some(FiredAction::Cut),
        Some(EditCommands::Paste) if fired.phase == FirePhase::Press => Some(FiredAction::Paste {
            shift: fired.mods.shift,
            text: fired
                .pasted
                .as_ref()
                .and_then(|clip| clip.text.as_deref())
                .map(str::to_owned),
        }),
        _ if fired.phase == FirePhase::Press => {
            crate::ActiveTool::from_command_id(&fired.command.id).map(FiredAction::Tool)
        }
        _ => None,
    }
}

/// Before each frame, from `raw_input_hook`: drains commands fired by the runtime (such as
/// tool-rail picks, clipboard events and undo/redo fall-through from focused fields or floating
/// panels), lets `apply` mutate app state and return the updated command availability, then hands
/// the runtime the app's theme, host, tool catalog and command states.
/// StencilCraft binds neither F6 nor Tab, so no framework binding is unbound.
pub fn before_input(
    ctx: &egui::Context,
    theme: stencilcraft_ui_egui::ColorTheme,
    bridge: &mut CommandBridge,
    apply: impl FnOnce(Vec<FiredAction>) -> CommandAvailability,
) {
    let lang = crate::i18n::current();
    let rtl = crate::i18n::is_rtl_lang(lang);
    let dir = if rtl { Direction::Rtl } else { Direction::Ltr };
    ctx.all_styles_mut(|style| {
        if style.right_to_left != rtl {
            style.right_to_left = rtl;
        }
    });
    embed::before_input(ctx, |output| {
        let actions: Vec<FiredAction> = output.fired.iter().filter_map(decode_fired).collect();
        let availability = apply(actions);
        let mut commands = CommandInput::new().states(bridge.sync(availability));
        if let Some(catalog) = tool_catalog(lang) {
            commands = commands.catalog(catalog);
        }
        FrameInput::new(stencilcraft_ui_egui::root_env(theme).direction(dir))
            .host(host_for(lang))
            .commands(commands)
    });
}

/// Each pass, first in `ui`: hands the runtime the native window.
pub fn before_ui(ctx: &egui::Context, frame: &eframe::Frame) {
    #[cfg(not(target_arch = "wasm32"))]
    embed::before_ui(ctx, frame);
    #[cfg(target_arch = "wasm32")]
    let _ = (ctx, frame);
}

/// Each frame, last in `logic`: the root window's close path.
pub fn close_path(ctx: &egui::Context, decide: impl FnOnce() -> CloseDecision) {
    embed::logic(ctx, decide);
}

// Menu labels, platform key equivalents and editor dispatch share these modifiers.
pub(crate) const CMD_ALT: Mods = Mods {
    alt: true,
    ..Mods::CMD
};
pub(crate) const CMD_SHIFT: Mods = Mods {
    shift: true,
    ..Mods::CMD
};
pub(crate) const SHIFT_ALT: Mods = Mods {
    alt: true,
    ..Mods::SHIFT
};

/// The app's ⌘/Ctrl+Alt+digit shortcuts (Unlock All, Show All, Zoom to Selection, Release
/// Guides, Release Clipping Mask). Claimed, so Alt+numpad code entry on Windows and Linux leaves
/// them to the app.
const CANVAS_CLAIMS: &[Chord] = &[
    Chord::new(CMD_ALT, Key::Num0),
    Chord::new(CMD_ALT, Key::Num2),
    Chord::new(CMD_ALT, Key::Num3),
    Chord::new(CMD_ALT, Key::Num5),
    Chord::new(CMD_ALT, Key::Num7),
];

/// Declares the app's own canvas widget `id` the window's document canvas for this pass. The
/// edit chords, egui's clipboard events and the claimed chords stay in egui's input for it,
/// where the app's own shortcut table reads them.
pub fn host_canvas(ctx: &egui::Context, id: egui::Id) {
    craft_ui::runtime::focus::host_canvas(
        ctx,
        id,
        KeyUse::CANVAS
            .with_edits(EditSet::ALL)
            .with_claims(CANVAS_CLAIMS),
    );
}

/// Takes this pass's window Escape (`Intent::Cancel`); whether there was one.
pub fn take_window_cancel(ctx: &egui::Context) -> bool {
    with_window_intents(ctx, false, |intents| intents.take(Intent::Cancel))
}

/// Gives `ui` the app's own egui style, for panel bodies and the canvas group view inside the
/// dock, which would otherwise lay the app's code out in the dock's spacing.
pub fn app_style(ui: &mut egui::Ui) {
    ui.set_style(ui.ctx().global_style());
}

/// Respect both registered text stops and native edits hosted by the application.
pub(crate) fn editing_text(ctx: &egui::Context) -> bool {
    use craft_ui::runtime::focus;
    focus::focused_rec(ctx).is_some_and(|rec| focus::takes_letters(&rec.stop.keys))
        || ctx.text_edit_focused()
}

/// Consume only presses of this chord. A simultaneous shifted or alternate chord,
/// releases and text events must remain available to the next handler.
pub(crate) fn take_shortcut(ctx: &egui::Context, mods: Mods, key: Key) -> bool {
    let platform = craft_keymap::egui::platform(ctx);
    let binding = Chord::new(mods, key);
    ctx.input_mut(|input| {
        let before = input.events.len();
        input.events.retain(|event| {
            !matches!(event,
                egui::Event::Key {key, modifiers, pressed:true, ..}
                if craft_keymap::egui::matches(&binding,*key,modifiers,platform)
            )
        });
        input.events.len() != before
    })
}

/// A drag can start several frames after the initiating press. The framework
/// reports this pass's press and the native pointer retains its origin.
pub(crate) fn press_origin(
    ui: &egui::Ui,
    pointer: &craft_ui::runtime::pointer::PointerFrame,
) -> Option<egui::Pos2> {
    pointer
        .press
        .map(|press| press.origin)
        .or_else(|| ui.input(|input| input.pointer.press_origin()))
}

/// The desktop backend substitutes clipboard events for key presses. Keep only
/// the canvas commands across input routing, never the potentially large payload.
#[derive(Default)]
pub(crate) struct ClipboardCommands {
    pub cut: bool,
    pub copy: bool,
    pub paste: bool,
}

impl ClipboardCommands {
    pub fn take_from(&mut self, events: &mut Vec<egui::Event>) {
        events.retain(|event| {
            match event {
                egui::Event::Cut => self.cut = true,
                egui::Event::Copy => self.copy = true,
                egui::Event::Paste(_) | egui::Event::PasteImage(_) => self.paste = true,
                _ => return true,
            }
            false
        });
    }
}

/// Text and key events for the on-canvas editor in arrival order.
pub(crate) enum CanvasText {
    Typed(String),
    Paste(String),
    Press(Key, Mods),
    Consumed,
}

pub(crate) fn canvas_text(ctx: &egui::Context) -> Vec<CanvasText> {
    let platform = craft_keymap::egui::platform(ctx);
    ctx.input_mut(|input| {
        let mut taken = Vec::new();
        input.events.retain(|event| {
            let action = match event {
                egui::Event::Text(text) => CanvasText::Typed(text.clone()),
                egui::Event::Paste(text) => CanvasText::Paste(text.clone()),
                egui::Event::Copy | egui::Event::Cut => CanvasText::Consumed,
                egui::Event::Key {
                    key,
                    modifiers,
                    pressed,
                    ..
                } => {
                    let mods = Mods::from_egui(modifiers, platform);
                    let key = Key::from_egui(*key);
                    if mods.cmd && key == Some(Key::A) {
                        taken.push(CanvasText::Consumed);
                        return false;
                    }
                    if mods.cmd && !matches!(key, Some(Key::Z | Key::Y)) {
                        return true;
                    }
                    match key {
                        Some(key) if *pressed => CanvasText::Press(key, mods),
                        _ => CanvasText::Consumed,
                    }
                }
                _ => return true,
            };
            taken.push(action);
            false
        });
        taken
    })
}

/// One snapshot for all tools in a canvas pass. The shared frame supplies
/// position, movement and modifiers. Only the canvas hit region may grant a
/// click or drag, so an overlay's press cannot also start a drawing gesture.
pub(crate) struct CanvasInput {
    pub pointer: craft_ui::runtime::pointer::PointerFrame,
    pub origin: Option<egui::Pos2>,
    pub at: Option<egui::Pos2>,
    pub hover: Option<egui::Pos2>,
    pub click: Option<egui::Pos2>,
    pub double_click: Option<egui::Pos2>,
    pub started: bool,
    pub dragging: bool,
    pub stopped: bool,
}

impl CanvasInput {
    pub fn new(
        response: &egui::Response,
        pointer: craft_ui::runtime::pointer::PointerFrame,
        origin: Option<egui::Pos2>,
        hover_only: bool,
    ) -> Self {
        let at = response.interact_pointer_pos();
        // Selection handles claim drags but let the document handle a double click.
        let double_click = if response.double_clicked() {
            at
        } else if hover_only {
            response
                .ctx
                .input(|input| {
                    input
                        .pointer
                        .button_double_clicked(egui::PointerButton::Primary)
                        .then(|| input.pointer.interact_pos())
                        .flatten()
                })
                .filter(|at| response.rect.contains(*at))
        } else {
            None
        };
        Self {
            origin,
            at,
            hover: response.hover_pos(),
            // The document hit region also receives secondary clicks for its menu.
            // Only primary clicks with canvas coordinates belong to drawing tools.
            click: if response.clicked_by(egui::PointerButton::Primary) {
                at
            } else {
                None
            },
            double_click,
            started: response.drag_started_by(egui::PointerButton::Primary),
            dragging: response.dragged_by(egui::PointerButton::Primary),
            stopped: response.drag_stopped_by(egui::PointerButton::Primary),
            pointer,
        }
    }
}

#[cfg(test)]
pub(crate) fn install_test_clipboard(
    ctx: &egui::Context,
    clipboard: craft_platform::clipboard::Clipboard,
) -> Result<(), String> {
    let spec = spec(ShellInfo::default(), Arc::new(NoWindows)).clipboard(clipboard);
    install_spec(ctx, spec)
}
