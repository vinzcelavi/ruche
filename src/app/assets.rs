//! The icons, embedded in the binary and served to GPUI's `svg()` element,
//! and the bee of the app's icon, served to `img()`.

use std::borrow::Cow;

use gpui::{AssetSource, SharedString};

pub const PLUS: &str = "icons/plus.svg";
pub const CLOSE: &str = "icons/close.svg";
pub const GEAR: &str = "icons/gear-six.svg";
pub const FOLDER: &str = "icons/folder.svg";
pub const FOLDER_OPEN: &str = "icons/folder-open.svg";
pub const FOLDER_PLUS: &str = "icons/folder-plus.svg";
pub const GIT_BRANCH: &str = "icons/git-branch.svg";
pub const TERMINAL: &str = "icons/terminal.svg";
pub const PENCIL: &str = "icons/pencil-simple.svg";
pub const COPY: &str = "icons/copy.svg";
pub const CHECK: &str = "icons/check.svg";
pub const CARET_UP: &str = "icons/caret-up.svg";
pub const CARET_DOWN: &str = "icons/caret-down.svg";
pub const PROHIBIT: &str = "icons/prohibit.svg";
pub const COFFEE_BEAN: &str = "icons/coffee-bean.svg";

/// The bee of the app's icon, alone and in its colors: `svg()` would paint it
/// in one. Drawn by `scripts/icon-lab.html`, without the plate and its shadow.
pub const BEE: &str = "icon/bee.svg";

/// The same bee, its wings outlined from the inside in a gray: white, they
/// would not show on a light card.
pub const BEE_OUTLINED: &str = "icon/bee-outlined.svg";

const ICONS: [(&str, &[u8]); 17] = [
    (PLUS, include_bytes!("../../assets/icons/plus.svg")),
    (CLOSE, include_bytes!("../../assets/icons/close.svg")),
    (GEAR, include_bytes!("../../assets/icons/gear-six.svg")),
    (FOLDER, include_bytes!("../../assets/icons/folder.svg")),
    (
        FOLDER_OPEN,
        include_bytes!("../../assets/icons/folder-open.svg"),
    ),
    (
        FOLDER_PLUS,
        include_bytes!("../../assets/icons/folder-plus.svg"),
    ),
    (
        GIT_BRANCH,
        include_bytes!("../../assets/icons/git-branch.svg"),
    ),
    (TERMINAL, include_bytes!("../../assets/icons/terminal.svg")),
    (
        PENCIL,
        include_bytes!("../../assets/icons/pencil-simple.svg"),
    ),
    (COPY, include_bytes!("../../assets/icons/copy.svg")),
    (CHECK, include_bytes!("../../assets/icons/check.svg")),
    (CARET_UP, include_bytes!("../../assets/icons/caret-up.svg")),
    (
        CARET_DOWN,
        include_bytes!("../../assets/icons/caret-down.svg"),
    ),
    (PROHIBIT, include_bytes!("../../assets/icons/prohibit.svg")),
    (
        COFFEE_BEAN,
        include_bytes!("../../assets/icons/coffee-bean.svg"),
    ),
    (BEE, include_bytes!("../../assets/icon/bee.svg")),
    (
        BEE_OUTLINED,
        include_bytes!("../../assets/icon/bee-outlined.svg"),
    ),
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
        for path in [
            PLUS,
            CLOSE,
            GEAR,
            FOLDER,
            FOLDER_OPEN,
            FOLDER_PLUS,
            GIT_BRANCH,
            TERMINAL,
            PENCIL,
            COPY,
            CHECK,
            CARET_UP,
            CARET_DOWN,
            PROHIBIT,
            COFFEE_BEAN,
            BEE,
            BEE_OUTLINED,
        ] {
            let bytes = Assets.load(path).unwrap().expect("icon embedded");
            assert!(bytes.starts_with(b"<svg"), "{path}");
        }
        assert!(Assets.load("icons/nope.svg").unwrap().is_none());
        assert_eq!(Assets.list("icons/").unwrap().len(), 15);
    }
}
