//! Which theme is in force: the one chosen in the settings, or the one
//! Windows is in when the choice is to go as Windows does.

use std::{ffi::c_void, mem::size_of};

use gpui::{App, Context, Window, WindowAppearance};
use windows::Win32::UI::{
    Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW},
    WindowsAndMessaging::{
        SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    },
};

use crate::{
    app::Estiba,
    settings::Look,
    theme::{self, Theme},
};

/// The theme a choice gives. `light` and `contrast` are what Windows is in,
/// which only one of the choices asks about.
pub fn theme_of(look: Look, light: bool, contrast: bool) -> Theme {
    match look {
        Look::Dark => Theme::Dark,
        Look::Light => Theme::Light,
        Look::Contrast => Theme::Contrast,
        Look::Windows if contrast => Theme::Contrast,
        Look::Windows if light => Theme::Light,
        Look::Windows => Theme::Dark,
    }
}

/// Whether Windows is in one of its contrast themes.
fn windows_contrast() -> bool {
    let mut state = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    let asked = unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            state.cbSize,
            Some(&mut state as *mut HIGHCONTRASTW as *mut c_void),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    asked.is_ok() && state.dwFlags.contains(HCF_HIGHCONTRASTON)
}

/// Puts the theme of a choice in force. True when it is another than
/// before, which is when the window has to be drawn again.
pub fn wear(look: Look, cx: &App) -> bool {
    let (light, contrast) = match look {
        Look::Windows => (
            matches!(
                cx.window_appearance(),
                WindowAppearance::Light | WindowAppearance::VibrantLight
            ),
            windows_contrast(),
        ),
        _ => (false, false),
    };
    theme::set_theme(theme_of(look, light, contrast))
}

impl Estiba {
    /// Keeps the theme as Windows is while that is the choice. Windows says
    /// when it goes light or dark. It does not say here when a contrast
    /// theme goes on or off, so that is asked again each time the window
    /// comes to the front, which it does after a visit to Windows' settings.
    pub fn follow_windows(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.observe_window_appearance(window, |this, _, cx| this.wear_theme(cx))
            .detach();
        cx.observe_window_activation(window, |this, _, cx| this.wear_theme(cx))
            .detach();
    }

    /// Puts the chosen theme in force, and draws the window again when that
    /// is another than before.
    pub fn wear_theme(&mut self, cx: &mut Context<Self>) {
        if wear(self.choices.theme, cx) {
            self.previews.draw_specimen_again();
            cx.refresh_windows();
        }
    }

    /// Puts the chosen text size in force, and draws the window again when
    /// that is another than before. The map is laid out again too: the
    /// strip with a folder's name is as tall as its text.
    pub fn wear_text_size(&mut self, cx: &mut Context<Self>) {
        if theme::set_text_size(self.choices.text_size.percent()) {
            self.disk.revision += 1;
            cx.refresh_windows();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_one_choice_asks_windows() {
        for (light, contrast) in [(false, false), (true, false), (false, true), (true, true)] {
            assert_eq!(theme_of(Look::Dark, light, contrast), Theme::Dark);
            assert_eq!(theme_of(Look::Light, light, contrast), Theme::Light);
            assert_eq!(theme_of(Look::Contrast, light, contrast), Theme::Contrast);
        }
        assert_eq!(theme_of(Look::Windows, false, false), Theme::Dark);
        assert_eq!(theme_of(Look::Windows, true, false), Theme::Light);
        assert_eq!(theme_of(Look::Windows, false, true), Theme::Contrast);
        assert_eq!(theme_of(Look::Windows, true, true), Theme::Contrast);
    }
}
