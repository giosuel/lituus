//! The files Lituus writes, checked by a real Hyprland (`Hyprland --verify-config`): the one on
//! the PATH, or the command in LITUUS_HYPRLAND (`{dir}` in it is the config folder), such as a
//! container with Hyprland. Skipped when there's neither, unless LITUUS_REQUIRE_HYPRLAND is set.

use std::process::Command;

use std::path::Path;

use lituus_hypr::parts::{self, access, cursor, power, shortcuts, shortcuts::Mine};
use lituus_hypr::{
    ConfigFile, Device, DeviceSettings, InputSettings, KeyboardSettings, Layout, Monitor, MonitorRule, MouseSettings,
    TouchpadSettings, WorkspaceRule, file, parse_lua, with_section,
};

/// Input settings with every field Lituus writes, none at its default.
fn input() -> InputSettings {
    let touchpad = TouchpadSettings {
        natural_scroll: true,
        tap_to_click: false,
        disable_while_typing: false,
        scroll_method: "edge".into(),
        clickfinger: true,
    };
    InputSettings {
        keyboard: KeyboardSettings {
            layouts: vec![
                Layout { layout: "ch".into(), variant: String::new() },
                Layout { layout: "us".into(), variant: "intl".into() },
            ],
            options: "grp:win_space_toggle,ctrl:nocaps,compose:ralt".into(),
            repeat_rate: 33,
            repeat_delay: 280,
            numlock: true,
        },
        mouse: MouseSettings {
            sensitivity: -0.25,
            accel_profile: "flat".into(),
            natural_scroll: true,
            scroll_factor: 1.5,
            left_handed: true,
        },
        touchpad: touchpad.clone(),
        devices: vec![
            Device {
                name: "logitech-mx-master-3s".into(),
                settings: DeviceSettings::Mouse(MouseSettings {
                    sensitivity: 0.4,
                    accel_profile: "adaptive".into(),
                    ..MouseSettings::default()
                }),
            },
            Device {
                name: "elan0670:00-04f3:3150-touchpad".into(),
                settings: DeviceSettings::Touchpad(0.15, TouchpadSettings { scroll_method: "2fg".into(), ..touchpad }),
            },
        ],
    }
}

fn hyprland(dir: &std::path::Path) -> Option<Command> {
    if let Ok(template) = std::env::var("LITUUS_HYPRLAND") {
        let words: Vec<String> =
            template.split_whitespace().map(|w| w.replace("{dir}", &dir.display().to_string())).collect();
        let mut c = Command::new(&words[0]);
        c.args(&words[1..]);
        return Some(c);
    }
    let found = std::env::var_os("PATH")?
        .to_string_lossy()
        .split(':')
        .any(|p| std::path::Path::new(p).join("Hyprland").exists());
    found.then(|| {
        let runtime = dir.join("runtime");
        std::fs::create_dir_all(&runtime).unwrap();
        // Hyprland crashes with a runtime folder others can read, and as root (as in CI's
        // containers) it crashes once it's done, taking its report with it: there it runs as
        // nobody.
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&runtime, std::fs::Permissions::from_mode(0o700)).unwrap();
        let root = std::fs::read_to_string("/proc/self/status")
            .is_ok_and(|s| s.lines().any(|l| l.starts_with("Uid:") && l.split_whitespace().nth(1) == Some("0")));
        let mut c = if root {
            std::os::unix::fs::chown(&runtime, Some(65534), Some(65534)).unwrap();
            let mut c = Command::new("setpriv");
            c.args(["--reuid=65534", "--regid=65534", "--clear-groups", "Hyprland"]);
            c
        } else {
            Command::new("Hyprland")
        };
        // It also crashes without a home folder (CI's containers have none): it gets only what
        // it needs.
        c.env_clear()
            .env("PATH", std::env::var_os("PATH").unwrap_or_default())
            .env("XDG_RUNTIME_DIR", runtime)
            .env("HOME", dir)
            .args(["--verify-config", "-c"])
            .arg(dir.join("hyprland.lua"));
        c
    })
}

/// The check in the config folder `dir`; None: there's no Hyprland to check with, and the test
/// is skipped. CI's hyprland job installs it, so skipping there would pass without checking
/// anything; other runs (the test job, the AUR package's check()) have none.
fn checker(dir: &Path) -> Option<Command> {
    let verify = hyprland(dir);
    if verify.is_none() {
        assert!(
            std::env::var_os("LITUUS_REQUIRE_HYPRLAND").is_none(),
            "LITUUS_REQUIRE_HYPRLAND is set, but there's no Hyprland to check with"
        );
        eprintln!("no Hyprland to check with: skipped");
    }
    verify
}

/// Hyprland reads the config in `dir` (its hyprland.lua loads lituus.lua) without an error in
/// lituus.lua.
fn assert_config_ok(mut verify: Command, dir: &Path) {
    let out = verify.output().expect("Hyprland --verify-config");
    let report = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    let errors: Vec<&str> = report.lines().filter(|l| l.contains("lituus.lua")).collect();
    // Hyprland 0.57 run as root (as in CI's container) prints its verdict, then crashes on the way
    // out; the verdict is what counts.
    let text = std::fs::read_to_string(dir.join("lituus.lua")).unwrap_or_default();
    assert!(
        errors.is_empty() && report.contains("config ok"),
        "Hyprland found problems ({}):\n{report}\n{text}",
        out.status
    );
}

/// Lituus's part of Shortcuts with each kind of thing in it: a change, a bind turned off, a
/// change to a submap's bind, and binds of its own, on and off.
fn shortcuts() -> Vec<Mine> {
    let bind = |lua: &str| parse_lua(lua, Path::new("hyprland.lua")).binds.remove(0);
    let mut escape = bind(r#"hl.bind("escape", hl.dsp.submap("reset"))"#);
    escape.submap = "resize".into();
    vec![
        Mine::Over { keys: "SUPER + Q".into(), bind: Some(bind(r#"hl.bind("SUPER + Q", hl.dsp.exec_cmd("kitty"))"#)) },
        Mine::Over { keys: "SUPER + J".into(), bind: None },
        Mine::Over { keys: "escape".into(), bind: Some(escape) },
        Mine::Added { bind: bind(r#"hl.bind("SUPER + ALT + T", hl.dsp.exec_cmd("foot"))"#), on: true },
        Mine::Added { bind: bind(r#"hl.bind("SUPER + B", hl.dsp.window.close())"#), on: false },
    ]
}

#[test]
fn hyprland_accepts_the_lua_file() {
    let dir = std::env::temp_dir().join(format!("lituus-verify-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let Some(verify) = checker(&dir) else { return };
    let all: Vec<Monitor> = serde_json::from_str(include_str!("fixtures/monitors.json")).unwrap();
    let mut rules: Vec<MonitorRule> = all.iter().map(|m| MonitorRule::from_monitor(m, &all)).collect();
    // Every kind of field Lituus writes.
    rules[1].ten_bit = true;
    rules[1].cm = "hdr".into();
    rules[1].sdr_brightness = 1.2;
    rules[1].sdr_saturation = 0.98;
    rules[1].vrr = Some(2);
    rules[2].transform = 1;
    rules[2].reserved = [40, 0, 0, 0];
    rules[3].mirror = Some(rules[1].output.clone());
    rules.push(MonitorRule { output: "DP-9".into(), disabled: true, ..rules[0].clone() });
    let workspaces = vec![
        WorkspaceRule { workspace: "1".into(), monitor: rules[1].output.clone(), default: true, persistent: true },
        WorkspaceRule { workspace: "4".into(), monitor: rules[0].output.clone(), default: false, persistent: false },
    ];
    let mut text = file(true, Some("Desk + TV"), &rules, &workspaces);
    // Every other page's part, as its writer writes it (lituus_hypr::parts).
    text = with_section(&text, parts::INPUT, &input().file(true));
    text = with_section(&text, shortcuts::SECTION, &shortcuts::text(&shortcuts(), true));
    text = with_section(&text, power::SECTION, &power::part(true, "suspend", true, "lituus"));
    text = with_section(&text, cursor::SECTION, &cursor::part("Bibata-Modern-Ice", 24, true));
    let a11y = access::Settings { text: 125, reduce_motion: true, zoom: 1.5, keys: [true; 3] };
    text = with_section(&text, access::SECTION, &access::part(&a11y, true, "lituus"));
    let lituus = ConfigFile::new(&dir, true);
    std::fs::write(lituus.path(), &text).unwrap();
    lituus.set_start_at_login("lituus", true).unwrap();
    let mut text = std::fs::read_to_string(lituus.path()).unwrap();
    // The live forms too: they're what `hyprctl eval` runs.
    for r in &rules {
        text += &r.lua_live(Some(-1));
        text += "\n";
    }
    for w in &workspaces {
        text += &w.lua_live();
        text += "\n";
    }
    text += &WorkspaceRule::lua_unbind("4");
    text += "\n";
    for statement in input().lua_live() {
        text += &statement;
        text += "\n";
    }
    std::fs::write(dir.join("lituus.lua"), &text).unwrap();
    std::fs::write(dir.join("hyprland.lua"), "require(\"lituus\")\n").unwrap();
    assert_config_ok(verify, &dir);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// A bind of a submap, as Lituus writes it (`Bind::to_lua`), is in that submap for Hyprland, and a
/// submap defined a second time keeps the binds it had. `hl.bind` gives the bind back, and with it
/// the submap Hyprland put it in: the config counts them and reports them as its error.
/// (`{ submap = "resize" }`, as Lituus 0.6.0 wrote it, is no option of `hl.bind`: Hyprland ignored
/// it, and the bind took its keys everywhere.)
#[test]
fn hyprland_puts_a_submaps_bind_in_its_submap() {
    let dir = std::env::temp_dir().join(format!("lituus-verify-submap-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let Some(mut verify) = checker(&dir) else { return };
    // The user's resize submap, and Lituus's change to its Right key, as Shortcuts writes it.
    let conf = "submap = resize\nbinde = , right, exec, notify-send wider\nsubmap = reset\n";
    let changed = lituus_hypr::parse_conf(conf, std::path::Path::new("x.conf")).binds.remove(0);
    let lituus = format!(
        "-- Written by Lituus (Shortcuts). Change it in Lituus.\nhl.unbind(\"right\")\n{}\n",
        changed.to_lua().unwrap()
    );
    std::fs::write(dir.join("lituus.lua"), &lituus).unwrap();
    std::fs::write(
        dir.join("hyprland.lua"),
        "local bind, made = hl.bind, {}\n\
         hl.bind = function(keys, ...)\n\
           local b = bind(keys, ...)\n\
           made[#made + 1] = { keys = keys, bind = b }\n\
           return b\n\
         end\n\
         hl.define_submap(\"resize\", function()\n\
           hl.bind(\"right\", hl.dsp.window.resize({ x = 10, y = 0, relative = true }), { repeating = true })\n\
           hl.bind(\"escape\", hl.dsp.submap(\"reset\"))\n\
         end)\n\
         require(\"lituus\")\n\
         local said = {}\n\
         for _, m in ipairs(made) do\n\
           if m.bind:is_enabled() then\n\
             said[#said + 1] = m.keys .. \" in [\" .. tostring(m.bind.submap) .. \"]\"\n\
           end\n\
         end\n\
         error(\"binds: \" .. table.concat(said, \", \") .. \".\")\n",
    )
    .unwrap();
    let out = verify.output().expect("Hyprland --verify-config");
    let report = String::from_utf8_lossy(&out.stdout).into_owned() + &String::from_utf8_lossy(&out.stderr);
    // The binds Hyprland has in the end: the config's Escape (its Right was unbound by Lituus's
    // part) and Lituus's Right, both in the submap.
    assert!(
        report.contains("binds: escape in [resize], right in [resize]."),
        "Lituus's bind isn't in the submap, or the submap lost a bind:\n{report}\n{lituus}"
    );
    std::fs::remove_dir_all(&dir).unwrap();
}

/// hyprlang's binds as Lituus carries them over to Lua (`Bind::to_lua` of what `parse_conf`
/// reads): their arguments in the Lua forms' own fields (`window`, `monitor`, `x` and `y`, `next`,
/// `direction`, `action`), and a one-shot submap's reset name. Hyprland loads them without an
/// error: a field or dispatcher it doesn't have stops the rest of lituus.lua.
#[test]
fn hyprland_takes_the_binds_carried_over_from_hyprlang() {
    let dir = std::env::temp_dir().join(format!("lituus-verify-carried-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let Some(verify) = checker(&dir) else { return };
    let conf = "bind = SUPER, X, closewindow, class:mpv\n\
                bind = SUPER, K, killwindow, title:^(Firefox)$\n\
                bind = SUPER, V, togglefloating, class:mpv\n\
                bind = SUPER, T, settiled, class:mpv\n\
                bind = SUPER, P, pin, class:mpv\n\
                bind = SUPER, O, pseudo, class:mpv\n\
                bind = SUPER SHIFT, M, movewindow, mon:+1\n\
                bind = SUPER, M, movetoworkspace, 3,class:mpv\n\
                bind = SUPER, N, movetoworkspacesilent, name:mail\n\
                binde = SUPER, right, resizeactive, 10 -10\n\
                bind = SUPER, R, resizeactive, exact 800 600\n\
                bind = ALT, Tab, cyclenext,\n\
                bind = ALT SHIFT, Tab, cyclenext, prev\n\
                bind = SUPER CTRL, left, swapwindow, l\n\
                bindl = , F12, dpms, off eDP-1\n\
                bind = SUPER, F10, pass, class:^(obs)$\n\
                submap = open, reset\n\
                bind = , F, exec, firefox\n\
                submap = reset\n";
    let binds = lituus_hypr::parse_conf(conf, std::path::Path::new("lituus.conf")).binds;
    let lines: Vec<String> = binds.iter().map(|b| b.to_lua().unwrap_or_else(|| panic!("no Lua for {b:?}"))).collect();
    let text = format!("-- Written by Lituus (Shortcuts). Change it in Lituus.\n{}\n", lines.join("\n"));
    std::fs::write(dir.join("lituus.lua"), &text).unwrap();
    std::fs::write(dir.join("hyprland.lua"), "require(\"lituus\")\n").unwrap();
    assert_config_ok(verify, &dir);
    std::fs::remove_dir_all(&dir).unwrap();
}

/// Moving to hyprland.lua (R2-4) as a whole: a lituus.conf with a part from every page (and Start
/// at login's, starting a Lituus since moved) comes over to lituus.lua by `parts::carry_over`, and
/// Hyprland reads what it wrote without an error. An error would stop the rest of lituus.lua.
#[test]
fn hyprland_accepts_what_the_carry_over_writes() {
    let dir = std::env::temp_dir().join(format!("lituus-verify-carry-over-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let Some(verify) = checker(&dir) else { return };
    let conf = ConfigFile::new(&dir, false);
    std::fs::write(conf.path(), include_str!("fixtures/lituus.conf")).unwrap();
    conf.set_start_at_login("/old/Lituus.AppImage", true).unwrap();
    let carried = parts::carry_over(&dir, "lituus").unwrap();
    assert_eq!((carried.kept.len(), carried.error.as_deref(), carried.done.len()), (0, None, 7), "{carried:?}");
    std::fs::write(dir.join("hyprland.lua"), "require(\"lituus\")\n").unwrap();
    assert_config_ok(verify, &dir);
    std::fs::remove_dir_all(&dir).unwrap();
}
