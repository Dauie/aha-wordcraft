//! The fonts the font boxes list. They read the shared catalog, which finds installed fonts on a
//! thread of its own. A browser gives the page neither, and the boxes would say "Loading fonts…"
//! for good: the program's own fonts are listed here, and the user's as they arrive.

use craft::font_manager::craft_font_catalog::Limits;
use craft::font_manager::{Catalog, Source};

/// List the fonts the program brings. The catalog counts as read from then on.
pub fn start() {
    let catalog = Catalog::global();
    let own = wordcraft_fonts::bundled().iter().copied().chain(wordcraft_fonts::CRAFT_FONTS.iter().map(|f| f.bytes));
    for bytes in own {
        if let Err(e) = catalog.add_static(bytes, Source::Bundled) {
            log::warn!("a bundled font is not listed: {e}");
        }
    }
    catalog.rescan();
}

/// List a font the user added or let the page read. One removed again stays listed until the next visit.
pub fn add(name: &str, bytes: &[u8]) {
    if let Err(e) = Catalog::global().add_bytes(bytes.to_vec(), Source::User, &Limits::default()) {
        log::warn!("the font {name} is not listed: {e}");
    }
}
