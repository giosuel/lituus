//! Hyprland over its sockets, in pure Rust: the monitors and workspaces, keyboards and pointers,
//! live events, the monitor, workspace and input settings Lituus writes to its own config file
//! and applies live, and the keyboard shortcuts in the user's config.

mod binds;
mod config;
mod input;
mod ipc;
mod model;
mod popup;
mod rules;

pub use binds::{
    Action, Bind, Config as BindConfig, Flags, LiveBind, Ran, Require, Set, Setting, Source, Unbind, Value as LuaValue,
    conf_keys, lua_string, modifier_bit, normalized_keys, parse_conf, parse_lua, read as read_binds,
};
pub use config::{ConfigFile, Later, config_dir, reads_lua, same_lines, section, sections_of, with_section};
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
