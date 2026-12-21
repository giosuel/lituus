//! Hyprland over its sockets, in pure Rust: the monitors and workspaces, keyboards and pointers,
//! live events, the monitor, workspace and input settings Lituus writes to its own config file
//! and applies live, the keyboard shortcuts in the user's config, and the line that starts Lituus
//! at login. Every part Lituus writes to its own file is written here (`parts`).

mod autostart;
mod binds;
mod config;
mod input;
mod ipc;
mod model;
pub mod parts;
mod popup;
mod rules;

pub use autostart::{START_SECTION, background_command, start_conf_to_lua, start_line, starts_lituus};
pub use binds::{
    Action, Bind, Config as BindConfig, Exec, Flags, LiveBind, Ran, Require, Set, Setting, Source, Unbind,
    Value as LuaValue, conf_keys, lua_string, lua_text, modifier_bit, normalized_keys, parse_conf, parse_lua,
    read as read_binds, setting_value, settings_in,
};
pub use config::{
    Around, ConfigFile, Later, config_dir, page_at, reads_lua, same_file, same_lines, section, sections_of,
    with_section,
};
pub use input::{
    Device, DeviceSettings, Devices, InputSettings, Keyboard, KeyboardSettings, Layout, MouseSettings, OPTIONS,
    Pointer, TouchpadSettings, Value, option_name,
};
pub use ipc::{Error, Hyprland};
pub use model::{
    Client, HardwareDetails, Mode, Monitor, Version, Workspace, WorkspaceRef, scale_is_valid, valid_scales,
};
pub use popup::{QuickPlace, gap_from_gaps_out};
pub use rules::{MonitorRule, Unreported, WorkspaceRule, conf_to_lua, file, hyprlang_text, unreported};
