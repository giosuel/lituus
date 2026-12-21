//! The Accessibility part of Lituus's file: Qt's text size, animations off, the cursor zoom, and
//! the page's keys, which run `lituus --zoom in|out` and `lituus --screen-reader`.

use super::called_in_conf;
use crate::binds::lua_string;
use crate::config::same_lines;
use crate::rules::hyprlang_text;

/// The part's name in Lituus's file.
pub const SECTION: &str = "Accessibility";

/// Text sizes, in percent of the toolkits' own.
pub const TEXT_SIZES: [u32; 6] = [100, 110, 125, 150, 175, 200];
/// The zoom's range.
pub const ZOOM_MIN: f64 = 1.0;
pub const ZOOM_MAX: f64 = 4.0;

/// One of the page's keys (Zoom in, Zoom out, the screen reader's Turn on and off).
pub struct Key {
    /// As Lua writes it, and as hyprlang does (modifiers, key).
    pub lua: &'static str,
    pub mods: &'static str,
    pub key: &'static str,
    /// As the page shows it.
    pub caps: &'static [&'static str],
    /// What it runs: `lituus` and these.
    pub args: &'static str,
}

/// The page's keys, in the order of `Settings::keys`.
pub const KEYS: [Key; 3] = [
    Key { lua: "SUPER + equal", mods: "SUPER", key: "equal", caps: &["Super", "="], args: "--zoom in" },
    Key { lua: "SUPER + minus", mods: "SUPER", key: "minus", caps: &["Super", "-"], args: "--zoom out" },
    Key { lua: "SUPER + ALT + S", mods: "SUPER ALT", key: "S", caps: &["Super", "Alt", "S"], args: "--screen-reader" },
];

/// What the part holds of the page's choices.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// Percent, one of `TEXT_SIZES`.
    pub text: u32,
    pub reduce_motion: bool,
    pub zoom: f64,
    /// Which of `KEYS` it binds.
    pub keys: [bool; 3],
}

impl Default for Settings {
    fn default() -> Self {
        Self { text: 100, reduce_motion: false, zoom: ZOOM_MIN, keys: [true; 3] }
    }
}

/// The zoom, clamped and on a step of 0.1 ("1.5"), as the part writes it.
pub fn zoom_text(z: f64) -> String {
    let z = (z.clamp(ZOOM_MIN, ZOOM_MAX) * 10.0).round() / 10.0;
    if z.fract() == 0.0 { format!("{z:.0}") } else { format!("{z:.1}") }
}

/// Qt's font DPI for a text size: 96 at 100 %.
fn qt_dpi(text: u32) -> u32 {
    96 * text / 100
}

/// The part, in Lua or hyprlang; `lituus` is how the keys start Lituus.
pub fn part(s: &Settings, lua: bool, lituus: &str) -> String {
    let comment = if lua { "--" } else { "#" };
    let mut lines = vec![format!(
        "{comment} Written by Lituus ({SECTION}). Change it in Lituus: text size, motion, zoom and the screen reader."
    )];
    if s.text != 100 {
        let dpi = qt_dpi(s.text).to_string();
        lines.push(if lua {
            format!("hl.env(\"QT_FONT_DPI\", {})", lua_string(&dpi))
        } else {
            format!("env = QT_FONT_DPI,{dpi}")
        });
    }
    if s.reduce_motion {
        lines.push(if lua {
            "hl.config({ animations = { enabled = false } })".into()
        } else {
            "animations:enabled = false".into()
        });
    }
    if s.zoom > ZOOM_MIN {
        let z = zoom_text(s.zoom);
        lines.push(if lua {
            format!("hl.config({{ cursor = {{ zoom_factor = {z} }} }})")
        } else {
            format!("cursor:zoom_factor = {z}")
        });
    }
    for k in KEYS.iter().zip(s.keys).filter_map(|(k, on)| on.then_some(k)) {
        let command = format!("{lituus} {}", k.args);
        lines.push(if lua {
            format!("hl.bind({}, hl.dsp.exec_cmd({}))", lua_string(k.lua), lua_string(&command))
        } else {
            format!("bind = {}, {}, exec, {}", k.mods, k.key, hyprlang_text(&command))
        });
    }
    lines.join("\n") + "\n"
}

/// The part of lituus.conf as Lua, for when Hyprland moves to hyprland.lua (R2-4): the settings it
/// holds, written again. Its keys may call another Lituus than this one (`lituus`): the part is
/// told by that one, and calls this one in Lua (T-195). None for a part `part` didn't write.
pub fn conf_to_lua(text: &str, lituus: &str) -> Option<String> {
    let value = |name: &str| {
        text.lines()
            .find_map(|l| l.trim().strip_prefix(name)?.trim_start().strip_prefix('=').map(|v| v.trim().to_owned()))
    };
    let text_size = match value("env") {
        Some(env) => {
            let dpi: u32 = env.strip_prefix("QT_FONT_DPI,")?.parse().ok()?;
            *TEXT_SIZES.iter().find(|t| qt_dpi(**t) == dpi)?
        }
        None => 100,
    };
    // The keys that are on, and the Lituus they call; with none on, there's none to tell.
    let called = KEYS.map(|k| called_in_conf(text, k.args));
    let settings = Settings {
        text: text_size,
        reduce_motion: value("animations:enabled").is_some(),
        zoom: value("cursor:zoom_factor").map_or(Some(ZOOM_MIN), |z| z.parse().ok())?,
        keys: called.clone().map(|c| c.is_some()),
    };
    let was = called.into_iter().flatten().next().unwrap_or_else(|| lituus.to_owned());
    same_lines(text, &part(&settings, false, &was)).then(|| part(&settings, true, lituus))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_part_in_both_languages() {
        let s = Settings { text: 125, reduce_motion: true, zoom: 1.5, ..Settings::default() };
        let lua = part(&s, true, "lituus");
        assert!(lua.starts_with("-- Written by Lituus (Accessibility)."), "{lua}");
        assert!(lua.contains("hl.env(\"QT_FONT_DPI\", \"120\")"), "{lua}");
        assert!(lua.contains("hl.config({ animations = { enabled = false } })"), "{lua}");
        assert!(lua.contains("hl.config({ cursor = { zoom_factor = 1.5 } })"), "{lua}");
        assert!(lua.contains(r#"hl.bind("SUPER + equal", hl.dsp.exec_cmd("lituus --zoom in"))"#), "{lua}");
        assert!(lua.contains(r#"hl.bind("SUPER + ALT + S", hl.dsp.exec_cmd("lituus --screen-reader"))"#), "{lua}");
        let conf = part(&s, false, "lituus");
        assert!(conf.contains("env = QT_FONT_DPI,120") && conf.contains("animations:enabled = false"), "{conf}");
        assert!(
            conf.contains("cursor:zoom_factor = 1.5") && conf.contains("bind = SUPER, minus, exec, lituus --zoom out"),
            "{conf}"
        );
        assert_eq!(conf_to_lua(&conf, "lituus"), Some(lua));
        // Nothing turned on: only the binds.
        let plain = part(&Settings::default(), true, "lituus");
        assert!(
            !plain.contains("QT_FONT_DPI") && !plain.contains("animations") && !plain.contains("zoom_factor"),
            "{plain}"
        );
    }

    /// A key turned off isn't in the part: the key is the user's again (D-115). Its part of
    /// lituus.conf is still told as Lituus's when Hyprland moves to Lua, whichever keys are on.
    #[test]
    fn a_key_turned_off_isnt_bound() {
        let s = Settings { keys: [true, false, false], ..Settings::default() };
        let lua = part(&s, true, "lituus");
        assert!(lua.contains("--zoom in") && !lua.contains("--zoom out") && !lua.contains("--screen-reader"), "{lua}");
        let two = Settings { keys: [false, true, true], ..Settings::default() };
        let conf = part(&two, false, "/opt/Lituus.AppImage");
        assert!(
            !conf.contains("--zoom in")
                && conf.contains("bind = SUPER ALT, S, exec, /opt/Lituus.AppImage --screen-reader")
        );
        assert_eq!(conf_to_lua(&conf, "lituus"), Some(part(&two, true, "lituus")));
        let none = Settings { zoom: 2.0, keys: [false; 3], ..Settings::default() };
        let conf = part(&none, false, "lituus");
        assert!(!conf.contains("bind"), "{conf}");
        assert_eq!(conf_to_lua(&conf, "lituus"), Some(part(&none, true, "lituus")));
    }

    #[test]
    fn sizes_and_zoom_steps() {
        assert_eq!(qt_dpi(125), 120);
        assert_eq!(zoom_text(1.5), "1.5");
        assert_eq!(zoom_text(2.0), "2");
        assert_eq!(zoom_text(9.0), "4");
        assert_eq!(zoom_text(0.5), "1");
    }
}
