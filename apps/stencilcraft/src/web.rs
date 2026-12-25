//! Browser host for the same editor and document formats as desktop.
use std::sync::mpsc::{Receiver, channel};
use wasm_bindgen::{JsCast, JsValue, closure::Closure};
use wasm_bindgen_futures::{JsFuture, spawn_local};

use crate::{StencilApp, TopMenuAction as Action, WorkspacePanel, file_menu};

/// Limit the browser allocation before reading the file into linear memory.
const MAX_INPUT: usize = craft_file_import::MAX_INPUT_BYTES;

#[derive(Clone, Copy)]
pub(crate) enum Read {
    Document,
    Svg,
    Image,
}

struct Upload {
    kind: Read,
    name: String,
    bytes: Vec<u8>,
    destination: (u64, u64),
}

#[derive(Default)]
pub(crate) struct Files {
    pending: Option<Receiver<Result<Option<Upload>, String>>>,
    wake: Option<craft_host::Wake>,
    /// Changes when a tab loads or creates a different document without changing its ID.
    pub(crate) document_epoch: u64,
}

pub(crate) fn action_available(action: Action) -> bool {
    !matches!(
        action,
        Action::OpenRecent(_)
            | Action::ShowInFolder
            | Action::SaveAsDoc
            | Action::SaveCopyDoc
            | Action::RevertDoc
            | Action::ToggleHome
            | Action::ExportPrintCutSvg
            | Action::ExportDxf
            | Action::ExportGcode
            | Action::ExportTiledSvg
            | Action::ImportVector(_)
            | Action::MailMerge
            | Action::SaveSelectionAs
            | Action::ShowSend
            | Action::DryRun
            | Action::Quit
            | Action::Machine(_)
            | Action::SetSendMode(_)
            | Action::CancelSend
            | Action::LoadOnMat(_)
            | Action::Print
            | Action::SetScreenMode(_)
            | Action::NotYet
            | Action::ShowPanel(WorkspacePanel::Library)
    )
}

fn label_error(error: JsValue) -> String {
    error.as_string().unwrap_or_else(|| format!("{error:?}"))
}

pub(crate) fn start() {
    let _ = eframe::WebLogger::init(log::LevelFilter::Info);
    spawn_local(async {
        if let Err(error) = run().await
            && let Some(document) = web_sys::window().and_then(|win| win.document())
            && let Some(message) = document.get_element_by_id("startup")
        {
            message.set_text_content(Some(&format!(
                "Could not open StencilCraft: {}",
                label_error(error)
            )));
        }
    });
}

async fn run() -> Result<(), JsValue> {
    let document = web_sys::window()
        .and_then(|win| win.document())
        .ok_or_else(|| JsValue::from_str("No browser document"))?;
    let canvas = document
        .get_element_by_id("stencilcanvas")
        .ok_or_else(|| JsValue::from_str("Missing editor canvas"))?
        .dyn_into::<web_sys::HtmlCanvasElement>()?;
    let runner = eframe::WebRunner::new();
    runner
        .start(
            canvas,
            eframe::WebOptions::default(),
            Box::new(|cc| {
                crate::framework::install_headless(&cc.egui_ctx)?;
                let mut app = StencilApp::new(None).with_egui(cc);
                app.web_files.wake = Some(crate::framework::root_wake(&cc.egui_ctx));
                Ok(Box::new(app))
            }),
        )
        .await?;
    // Start the picker in the keyboard gesture. Waiting for an editor frame can
    // lose browser activation, especially while rendering a large document.
    let window = web_sys::window().ok_or("Missing browser window")?;
    let open =
        Closure::<dyn Fn(web_sys::KeyboardEvent)>::new(move |event: web_sys::KeyboardEvent| {
            if (event.meta_key() || event.ctrl_key())
                && !event.alt_key()
                && event.key().eq_ignore_ascii_case("o")
                && let Some(mut app) = runner.app_mut::<StencilApp>()
            {
                event.prevent_default();
                event.stop_immediate_propagation();
                if !event.repeat() {
                    app.web_pick(if event.shift_key() {
                        Read::Svg
                    } else {
                        Read::Document
                    });
                }
            }
        });
    // eframe moves keyboard focus between the canvas and its text input.
    window.add_event_listener_with_callback_and_bool(
        "keydown",
        open.as_ref().unchecked_ref(),
        true,
    )?;
    open.forget(); // Owned by the page for the lifetime of the editor.
    if let Some(message) = document.get_element_by_id("startup") {
        message.remove();
    }
    Ok(())
}

async fn pick(kind: Read, destination: (u64, u64)) -> Result<Option<Upload>, String> {
    let dialog = rfd::AsyncFileDialog::new();
    let dialog = match kind {
        Read::Document => dialog.add_filter("StencilCraft", &[stencilcraft_doc::FORMAT_EXTENSION]),
        Read::Svg => dialog.add_filter("SVG", &["svg", "svgz"]),
        Read::Image => {
            let extensions: Vec<_> = stencilcraft_import::FORMAT_CAPABILITIES
                .iter()
                .filter(|capability| capability.raster)
                .flat_map(|capability| capability.extensions.iter().copied())
                .collect();
            dialog.add_filter("Images", &extensions)
        }
    };
    let Some(handle) = dialog.pick_file().await else {
        return Ok(None);
    };
    let file = handle.inner();
    if file.size() > MAX_INPUT as f64 {
        return Err("The file exceeds the 64 MiB input limit".to_owned());
    }
    let buffer = JsFuture::from(file.array_buffer())
        .await
        .map_err(label_error)?;
    let bytes = js_sys::Uint8Array::new(&buffer);
    if bytes.length() as usize > MAX_INPUT {
        return Err("The file exceeds the 64 MiB input limit".to_owned());
    }
    Ok(Some(Upload {
        kind,
        name: handle.file_name(),
        bytes: bytes.to_vec(),
        destination,
    }))
}

fn download(name: &str, bytes: &[u8]) -> Result<(), JsValue> {
    let window = web_sys::window().ok_or_else(|| JsValue::from_str("No browser window"))?;
    let document = window
        .document()
        .ok_or_else(|| JsValue::from_str("No browser document"))?;
    let body = document
        .body()
        .ok_or_else(|| JsValue::from_str("Missing page body"))?;
    let anchor = document
        .create_element("a")?
        .dyn_into::<web_sys::HtmlAnchorElement>()?;
    let chunks = js_sys::Array::of1(&js_sys::Uint8Array::from(bytes));
    let blob = web_sys::Blob::new_with_u8_array_sequence(&chunks)?;
    let url = web_sys::Url::create_object_url_with_blob(&blob)?;
    anchor.set_download(name);
    anchor.set_href(&url);
    if let Err(error) = body.append_child(&anchor) {
        let _ = web_sys::Url::revoke_object_url(&url);
        return Err(error);
    }
    anchor.click();
    anchor.remove();
    // Give the browser time to take its reference to the Blob after the click.
    let revoke_url = url.clone();
    let revoke = Closure::once_into_js(move || {
        let _ = web_sys::Url::revoke_object_url(&revoke_url);
    });
    if window
        .set_timeout_with_callback_and_timeout_and_arguments_0(revoke.unchecked_ref(), 1000)
        .is_err()
    {
        let _ = web_sys::Url::revoke_object_url(&url);
    }
    Ok(())
}

impl StencilApp {
    pub(crate) fn invalidate_web_imports(&mut self) {
        self.web_files.document_epoch = self.web_files.document_epoch.wrapping_add(1);
    }

    pub(crate) fn web_unavailable(&mut self) {
        self.status = "This action is not available in the browser preview.".to_owned();
    }

    pub(crate) fn web_pick(&mut self, kind: Read) {
        if self.web_files.pending.is_some() {
            return;
        }
        let (send, receive) = channel();
        let destination = (self.tabs.active, self.web_files.document_epoch);
        let wake = self.web_files.wake.clone();
        self.web_files.pending = Some(receive);
        spawn_local(async move {
            let _ = send.send(pick(kind, destination).await);
            if let Some(wake) = wake {
                wake.wake();
            }
        });
    }

    pub(crate) fn web_shortcuts(&mut self, ctx: &eframe::egui::Context) {
        if crate::framework::take_shortcut(ctx, craft_keymap::Mods::CMD, craft_keymap::Key::S) {
            self.web_download_document(false);
        }
    }

    pub(crate) fn web_finish_pick(&mut self) {
        let Some(ready) = self.web_files.pending.as_ref().map(Receiver::try_recv) else {
            return;
        };
        use std::sync::mpsc::TryRecvError;
        let upload = match ready {
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Err("File picker stopped".to_owned()),
            Ok(result) => result,
        };
        self.web_files.pending = None;
        match upload {
            Ok(Some(upload)) => {
                let destination = (self.tabs.active, self.web_files.document_epoch);
                if !matches!(upload.kind, Read::Document) && upload.destination != destination {
                    self.status =
                        "Import cancelled because the active document changed.".to_owned();
                    return;
                }
                self.web_apply_upload(upload);
            }
            Ok(None) => {}
            Err(error) => self.status = error,
        }
    }

    fn web_apply_upload(&mut self, upload: Upload) {
        let Upload {
            kind, name, bytes, ..
        } = upload;
        match kind {
            Read::Document => {
                let loaded = std::str::from_utf8(&bytes)
                    .map_err(|error| error.to_string())
                    .and_then(|json| {
                        stencilcraft_doc::Document::load_json(json)
                            .map_err(|error| error.to_string())
                    });
                match loaded {
                    Ok(doc) => {
                        if self.install_opened_document(doc, None, Some(&name)) {
                            self.doc_title = std::path::Path::new(&name)
                                .file_stem()
                                .and_then(|stem| stem.to_str())
                                .unwrap_or(&name)
                                .to_owned();
                            self.new_doc.open = false;
                            self.status = format!("opened {name}");
                        }
                    }
                    Err(error) => self.status = format!("{name}: {error}"),
                }
            }
            Read::Svg => {
                let path = std::path::Path::new(&name);
                let is_svg = path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| {
                        ext.eq_ignore_ascii_case("svg") || ext.eq_ignore_ascii_case("svgz")
                    });
                if !is_svg {
                    self.status = "Select an SVG or SVGZ file.".to_owned();
                    return;
                }
                if !matches!(
                    craft_file_import::format_for(&name, &bytes),
                    Some(
                        craft_file_import::ImportFormat::Svg
                            | craft_file_import::ImportFormat::Svgz
                    )
                ) {
                    self.status = format!("{name}: not a recognised SVG file");
                    return;
                }
                let options = self.import_options_for(path);
                match stencilcraft_import::import_bytes(&bytes, &name, &options) {
                    Ok(doc) => self.add_imported_shapes(doc, &name),
                    Err(error) => self.status = error.to_string(),
                }
            }
            Read::Image => {
                match stencilcraft_raster::decode(&bytes).and_then(|pixels| {
                    let transparent = stencilcraft_raster::has_transparency(&pixels);
                    stencilcraft_raster::place(&pixels, &name, 300.0)
                        .map(|image| (image, transparent))
                }) {
                    Ok((image, transparent)) => {
                        self.place_image(image);
                        if transparent
                            && self.prefs.png_autotrace
                            && name.to_ascii_lowercase().ends_with(".png")
                        {
                            self.autotrace_latest_image();
                        }
                    }
                    Err(error) => self.status = format!("{name}: {error}"),
                }
            }
        }
    }

    pub(crate) fn web_download_document(&mut self, copy_suffix: bool) {
        let suffix = if copy_suffix { " copy" } else { "" };
        let name = format!(
            "{}{suffix}.{}",
            self.doc_title,
            stencilcraft_doc::FORMAT_EXTENSION
        );
        self.status = match self
            .engine
            .doc
            .save_json()
            .map_err(|error| error.to_string())
             .and_then(|text| {
                if text.len() > MAX_INPUT {
                    return Err("Document exceeds the 64 MiB browser open limit. Reduce image sizes before downloading.".to_owned());
                }
                download(&name, text.as_bytes()).map_err(label_error)
            })
        {
            // Clicking the link does not acknowledge a write. The browser can block the
            // download or the user can cancel it, so keep the close-tab discard protection.
            Ok(()) => format!("Download requested: {name}. Check your downloads before closing."),
            Err(error) => error,
        };
    }

    pub fn import_image_dialog(&mut self) {
        self.web_pick(Read::Image);
    }

    pub fn import_vector_dialog(&mut self, _kind: file_menu::ImportKind) {
        self.web_unavailable();
    }

    /// Keep the cut-export and artwork-only SVG commands distinct, as on desktop.
    pub(crate) fn web_export_svg(&mut self) {
        let bytes =
            stencilcraft_import::write_document(&self.engine.doc, "svg", file_menu::EXPORT_DPI)
                .map_err(|error| error.to_string());
        self.web_download_export("export.svg", bytes);
    }

    pub fn export_dialog(&mut self, kind: file_menu::ExportKind) {
        let name = format!("export.{}", kind.extension());
        self.web_download_export(&name, self.export_bytes(kind));
    }

    fn web_download_export(&mut self, name: &str, bytes: Result<Vec<u8>, String>) {
        self.status = match bytes.and_then(|bytes| download(name, &bytes).map_err(label_error)) {
            Ok(()) => format!("requested download of {name}"),
            Err(error) => error,
        };
    }

    pub fn save_copy_dialog(&mut self) {
        self.web_download_document(true);
    }

    pub fn save_selection_dialog(&mut self) {
        self.web_unavailable();
    }

    pub fn export_selection_dialog(&mut self) {
        let bytes = self.export_selection_bytes("svg");
        self.web_download_export("selection.svg", bytes);
    }

    pub fn request_revert_document(&mut self) {
        self.web_unavailable();
    }

    pub(crate) fn revert_question(&mut self, _ui: &mut eframe::egui::Ui) {}
}
