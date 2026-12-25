use std::borrow::Cow;

use gpui_kit::{App, Result};

/// The faces that are part of the program: static files, because a system may not know variable ones. The tighter
/// ones are cut by `cut.py` beside them, because the toolkit has no letter spacing. Their licences
/// stand beside them in `assets/fonts` and are shown under Settings.
const FACES: [&[u8]; 12] = [
    include_bytes!("../../assets/fonts/FamiljenGrotesk-Regular.ttf"),
    include_bytes!("../../assets/fonts/FamiljenGrotesk-Medium.ttf"),
    include_bytes!("../../assets/fonts/FamiljenGrotesk-SemiBold.ttf"),
    include_bytes!("../../assets/fonts/FamiljenGrotesk-Bold.ttf"),
    include_bytes!("../../assets/fonts/FamiljenGrotesk-Italic.ttf"),
    include_bytes!("../../assets/fonts/FamiljenGrotesk-BoldItalic.ttf"),
    include_bytes!("../../assets/fonts/FamiljenGroteskTitle-SemiBold.ttf"),
    include_bytes!("../../assets/fonts/FamiljenGroteskTitle-Bold.ttf"),
    include_bytes!("../../assets/fonts/FamiljenGroteskDisplay-Bold.ttf"),
    include_bytes!("../../assets/fonts/AtkinsonHyperlegibleMonoTight-Regular.ttf"),
    include_bytes!("../../assets/fonts/AtkinsonHyperlegibleMonoTight-SemiBold.ttf"),
    include_bytes!("../../assets/fonts/AtkinsonHyperlegibleMonoTight-Italic.ttf"),
];

/// Gives the faces to the window system.
pub fn load(cx: &App) -> Result<()> {
    cx.text_system().add_fonts(FACES.into_iter().map(Cow::Borrowed).collect())
}
