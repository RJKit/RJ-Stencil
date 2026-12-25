use craft_ui::contract::Show as _;
use craft_ui::display::Text;
use eframe::egui;

#[test]
fn native_labels_use_installed_cjk_fallback_when_available() {
    use craft_ui::fonts::{FontCandidates, MAX_SCRIPT_READS, SystemCandidates};
    // Use a real installed face when available, rather than shipping fonts
    // or requiring one particular distribution's font package for tests.
    let candidates = SystemCandidates;
    if candidates.pending() {
        let (send, receive) = std::sync::mpsc::sync_channel(1);
        candidates.wake_when_ready(craft_host::Wake::new(move || {
            let _ = send.try_send(());
        }));
        receive
            .recv_timeout(std::time::Duration::from_secs(30))
            .expect("native CJK font discovery must finish");
    }
    let has_cjk = candidates
        .files("Hani", Some(craft_i18n::Han::Simplified))
        .into_iter()
        .filter_map(|path| {
            let size = std::fs::metadata(&path).ok()?.len();
            (size <= 128 * 1024 * 1024)
                .then(|| std::fs::read(path).ok())
                .flatten()
        })
        .take(MAX_SCRIPT_READS)
        .any(|bytes| {
            candidates.covers(&bytes, '中').is_some() && candidates.covers(&bytes, '文').is_some()
        });
    assert!(
        has_cjk || std::env::var_os("STENCILCRAFT_REQUIRE_CJK_TEST_FONT").is_none(),
        "a CJK font is required for this native smoke test"
    );
    let ctx = egui::Context::default();
    crate::framework::install_headless(&ctx).unwrap();
    let lang = crate::i18n::resolve("zh_CN.UTF-8");
    crate::framework::install_fonts(&ctx, lang);
    let label = format!("File · {} 中文", crate::i18n::shared().t(lang, "File"));
    for _ in 0..10 {
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let _ = Text::new(label.clone()).show(ui);
        });
        // This is a headless glyph check, not a GPU texture upload.
        output.textures_delta.clear();
    }
    let family = egui::FontId::proportional(14.0);
    assert!(ctx.fonts_mut(|fonts| fonts.has_glyph(&family, 'F')));
    if has_cjk {
        assert!(ctx.fonts_mut(|fonts| fonts.has_glyph(&family, '中')));
        assert!(ctx.fonts_mut(|fonts| fonts.has_glyph(&family, '文')));
        eprintln!(
            "Native CJK glyph smoke passed using an installed font; locale: {}",
            crate::i18n::code(lang)
        );
        eprintln!(
            "Registered fallback faces: {:?}",
            craft_ui::fonts::on_demand_registered(&ctx)
        );
    } else {
        eprintln!("No installed CJK candidate; only the Latin control was exercised.");
    }
}
