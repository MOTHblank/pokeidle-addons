//! Shared font families and semantic typography sizes.
use eframe::egui::{self, FontData, FontDefinitions, FontFamily, FontId, TextStyle};
pub(super) const MICRO: f32 = 9.0;
pub(super) const CAPTION: f32 = 10.0;
pub(super) const SECONDARY: f32 = 11.0;
pub(super) const CONTROL: f32 = 12.0;
pub(super) const BODY: f32 = 13.0;
pub(super) const CARD_TITLE: f32 = 14.0;
pub(super) const SECTION_TITLE: f32 = 15.0;
pub(super) const METRIC: f32 = 17.0;
pub(super) const HEADING: f32 = 22.0;
pub(super) const DISPLAY: f32 = 23.0;

pub(super) fn text_styles() -> std::collections::BTreeMap<TextStyle, FontId> {
    [
        (TextStyle::Heading, FontId::proportional(HEADING)),
        (TextStyle::Body, FontId::proportional(BODY)),
        (TextStyle::Button, FontId::proportional(CONTROL)),
        (TextStyle::Small, FontId::proportional(SECONDARY)),
        (TextStyle::Monospace, FontId::monospace(SECONDARY)),
    ].into()
}

pub(super) fn install_fonts(ctx: &egui::Context) {
    let mut fonts = FontDefinitions::default();
    for (name, bytes) in [
        ("moth-ui", include_bytes!("../../assets/fonts/AtkinsonHyperlegible-Regular.ttf").as_slice()),
        ("moth-unicode", include_bytes!("../../assets/fonts/NotoSans.ttf").as_slice()),
        ("moth-symbols", include_bytes!("../../assets/fonts/NotoSansSymbols2-Regular.ttf").as_slice()),
    ] {
        fonts.font_data.insert(name.to_owned(), FontData::from_static(bytes).into());
    }
    let proportional = fonts.families.entry(FontFamily::Proportional).or_default();
    proportional.insert(0, "moth-ui".to_owned());
    proportional.insert(1, "moth-unicode".to_owned());
    proportional.push("moth-symbols".to_owned());
    let mono = fonts.families.entry(FontFamily::Monospace).or_default();
    mono.push("moth-unicode".to_owned());
    mono.push("moth-symbols".to_owned());
    ctx.set_fonts(fonts);
}
