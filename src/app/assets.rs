//! The icons, embedded in the binary and served to GPUI's `svg()` element.

use std::borrow::Cow;

use gpui::{AssetSource, SharedString};

pub const PLUS: &str = "icons/plus.svg";
pub const CLOSE: &str = "icons/close.svg";

const ICONS: [(&str, &[u8]); 2] = [
    (PLUS, include_bytes!("../../assets/icons/plus.svg")),
    (CLOSE, include_bytes!("../../assets/icons/close.svg")),
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(ICONS
            .iter()
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| SharedString::from(*name))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_are_embedded_svg() {
        for path in [PLUS, CLOSE] {
            let bytes = Assets.load(path).unwrap().expect("icon embedded");
            assert!(bytes.starts_with(b"<svg"), "{path}");
        }
        assert!(Assets.load("icons/nope.svg").unwrap().is_none());
        assert_eq!(Assets.list("icons/").unwrap().len(), 2);
    }
}
