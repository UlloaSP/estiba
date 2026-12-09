use std::borrow::Cow;

use gpui::{App, AssetSource, SharedString};
use rust_embed::RustEmbed;

#[derive(RustEmbed)]
#[folder = "assets"]
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> anyhow::Result<Option<Cow<'static, [u8]>>> {
        Ok(Self::get(path).map(|file| file.data))
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        Ok(Self::iter()
            .filter(|name| name.starts_with(path))
            .map(|name| SharedString::from(name.to_string()))
            .collect())
    }
}

pub fn load_fonts(cx: &App) -> anyhow::Result<()> {
    let fonts = Assets::iter()
        .filter(|name| name.starts_with("fonts/") && name.ends_with(".ttf"))
        .filter_map(|name| Assets::get(&name).map(|file| file.data))
        .collect();
    cx.text_system().add_fonts(fonts)
}
