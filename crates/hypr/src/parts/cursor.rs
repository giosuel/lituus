//! The Appearance part of Lituus's file: the cursor theme and size, for Hyprland and the apps it
//! starts (XCURSOR_*, and HYPRCURSOR_* for Hyprland's own cursors).

use crate::binds::lua_string;
use crate::config::same_lines;
use crate::rules::hyprlang_text;

/// The part's name in Lituus's file.
pub const SECTION: &str = "Appearance";

/// The part: the cursor `theme` at `size`, in Lua or hyprlang.
pub fn part(theme: &str, size: u32, lua: bool) -> String {
    let size = size.to_string();
    let vars =
        [("XCURSOR_THEME", theme), ("XCURSOR_SIZE", &size), ("HYPRCURSOR_THEME", theme), ("HYPRCURSOR_SIZE", &size)];
    let comment = if lua { "--" } else { "#" };
    let mut lines = vec![format!("{comment} Written by Lituus ({SECTION}). Change it in Lituus: the cursor.")];
    for (k, v) in vars {
        lines.push(if lua {
            format!("hl.env({}, {})", lua_string(k), lua_string(v))
        } else {
            format!("env = {k},{}", hyprlang_text(v))
        });
    }
    lines.join("\n") + "\n"
}

/// The part of lituus.conf as Lua, for when Hyprland moves to hyprland.lua (R2-4): the cursor it
/// names, written again. None for a part `part` didn't write.
pub fn conf_to_lua(text: &str) -> Option<String> {
    let env = |name: &str| {
        text.lines()
            .find_map(|l| l.trim().strip_prefix("env = ")?.strip_prefix(name)?.strip_prefix(',').map(str::to_owned))
    };
    let theme = env("XCURSOR_THEME")?.replace("##", "#");
    let size = env("XCURSOR_SIZE")?.parse().ok()?;
    same_lines(text, &part(&theme, size, false)).then(|| part(&theme, size, true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cursor_goes_to_hyprland_in_its_language() {
        let lua = part("Bibata-Modern-Ice", 32, true);
        assert!(lua.starts_with("-- Written by Lituus (Appearance)."), "{lua}");
        assert!(
            lua.contains(r#"hl.env("XCURSOR_THEME", "Bibata-Modern-Ice")"#)
                && lua.contains(r#"hl.env("HYPRCURSOR_SIZE", "32")"#),
            "{lua}"
        );
        let conf = part("Bibata-Modern-Ice", 32, false);
        assert!(
            conf.contains("env = XCURSOR_THEME,Bibata-Modern-Ice") && conf.contains("env = HYPRCURSOR_SIZE,32"),
            "{conf}"
        );
        assert_eq!(conf_to_lua(&conf), Some(lua));
    }

    /// A theme's name from outside stays on its line (the Fable review's S2-1), and comes over to
    /// Lua as it was.
    #[test]
    fn a_theme_name_stays_on_its_line() {
        let evil = "Evil #1\nexec = touch /tmp/pwned";
        let conf = part(evil, 24, false);
        assert!(!conf.lines().any(|l| l.starts_with("exec")), "{conf}");
        assert!(conf.contains("env = XCURSOR_THEME,Evil ##1 exec = touch /tmp/pwned"), "{conf}");
        let lua = conf_to_lua(&conf).unwrap();
        assert!(lua.contains(r#"hl.env("XCURSOR_THEME", "Evil #1 exec = touch /tmp/pwned")"#), "{lua}");
    }
}
