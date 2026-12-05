//! grit's own icons, then GPUI Kit's.

use std::borrow::Cow;

use gpui_kit::{AssetSource, SharedString};

/// Icons grit draws itself, at the paths GPUI loads them by.
const OWN: &[(&str, &[u8])] = &[
    (
        "icons/folder-solid.svg",
        include_bytes!("../assets/icons/folder-solid.svg"),
    ),
    (
        "icons/resize-corner.svg",
        include_bytes!("../assets/icons/resize-corner.svg"),
    ),
];

pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        match OWN.iter().find(|(name, _)| *name == path) {
            Some((_, bytes)) => Ok(Some(Cow::Borrowed(bytes))),
            None => gpui_kit::assets::AllAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        let mut list = gpui_kit::assets::AllAssets.list(path)?;
        list.extend(
            OWN.iter()
                .filter(|(name, _)| name.starts_with(path))
                .map(|(name, _)| SharedString::from(*name)),
        );
        Ok(list)
    }
}
