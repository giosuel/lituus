//! The Power part of Lituus's file: the lid's bind, which runs `lituus --lid` (Lituus then does
//! what the Power page chose for the lid), and the power button's. Both are locked, so they work
//! on the lock screen too.

use super::called_in_conf;
use crate::binds::lua_string;
use crate::config::same_lines;
use crate::rules::hyprlang_text;

/// The part's name in Lituus's file.
pub const SECTION: &str = "Power";

/// What the lid's bind runs after `lituus`.
pub const LID_ARGS: &str = "--lid";

/// The power button's choices that bind it; with any other, logind does what it does.
pub const POWER_KEY: [&str; 2] = ["suspend", "poweroff"];

/// The part: the lid's bind (`lid`: some lid choice does something), calling `lituus`, and the
/// power key's (`power_key`, one of `POWER_KEY`, or none), in Lua or hyprlang.
pub fn part(lid: bool, power_key: &str, lua: bool, lituus: &str) -> String {
    // The header names the part, so the next write replaces it (with_section).
    let comment = if lua { "--" } else { "#" };
    let mut lines =
        vec![format!("{comment} Written by Lituus ({SECTION}). Change it in Lituus: the lid and the power button.")];
    let mut bind = |keys: &str, command: &str| {
        lines.push(if lua {
            format!("hl.bind({}, hl.dsp.exec_cmd({}), {{ locked = true }})", lua_string(keys), lua_string(command))
        } else {
            format!("bindl = , {keys}, exec, {}", hyprlang_text(command))
        });
    };
    if lid {
        bind("switch:on:Lid Switch", &format!("{lituus} {LID_ARGS}"));
    }
    if POWER_KEY.contains(&power_key) {
        bind("XF86PowerOff", &format!("systemctl {power_key}"));
    }
    lines.join("\n") + "\n"
}

/// The part of lituus.conf as Lua, for when Hyprland moves to hyprland.lua (R2-4): the choices
/// whose hyprlang part it is, written again. Its lid bind may call another Lituus than this one
/// (`lituus`): the part is told by that one, and calls this one in Lua (T-195). None for a part
/// `part` didn't write.
pub fn conf_to_lua(text: &str, lituus: &str) -> Option<String> {
    let called = called_in_conf(text, LID_ARGS);
    let was = called.as_deref().unwrap_or(lituus);
    [false, true]
        .into_iter()
        .flat_map(|lid| ["", POWER_KEY[0], POWER_KEY[1]].map(|key| (lid, key)))
        .find(|(lid, key)| same_lines(text, &part(*lid, key, false, was)))
        .map(|(lid, key)| part(lid, key, true, lituus))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_part_in_both_languages_and_back() {
        let lua = part(true, "suspend", true, "lituus");
        assert_eq!(
            lua,
            "-- Written by Lituus (Power). Change it in Lituus: the lid and the power button.\n\
             hl.bind(\"switch:on:Lid Switch\", hl.dsp.exec_cmd(\"lituus --lid\"), { locked = true })\n\
             hl.bind(\"XF86PowerOff\", hl.dsp.exec_cmd(\"systemctl suspend\"), { locked = true })\n"
        );
        assert_eq!(
            part(false, "poweroff", false, "lituus"),
            "# Written by Lituus (Power). Change it in Lituus: the lid and the power button.\n\
             bindl = , XF86PowerOff, exec, systemctl poweroff\n"
        );
        // logind's own: no bind for the key.
        assert_eq!(part(false, "nothing", true, "lituus").lines().count(), 1);
        for lid in [false, true] {
            for key in ["", "suspend", "poweroff"] {
                let conf = part(lid, key, false, "/old/Lituus.AppImage");
                assert_eq!(conf_to_lua(&conf, "lituus"), Some(part(lid, key, true, "lituus")), "{conf}");
            }
        }
        assert_eq!(conf_to_lua("bindl = , XF86PowerOff, exec, systemctl hibernate\n", "lituus"), None);
    }
}
