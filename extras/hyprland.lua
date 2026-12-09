-- Lituus – Hyprland integration (Hyprland 0.55 and newer, Lua config)
-- Paste into ~/.config/hypr/hyprland.lua, or save it next to it as lituus-extras.lua and add:
--   require("lituus-extras")
-- Not as lituus.lua: that's Lituus's own file, with what you change on Displays, Keyboard, Mouse &
-- touchpad, Shortcuts, Power, Appearance and Accessibility. Its line, require("lituus"), goes at the
-- very end of hyprland.lua, after your own settings and binds (Set up… on those pages adds it).
-- Using hyprland.conf instead? See hyprland.conf in this folder.

local lituus = [[^(ch\.giosuel\.Lituus)$]]

-- The window floats in the middle at the size it's designed for, instead of tiling.
hl.window_rule({
    match = { class = lituus, title = "^(Lituus)$" },
    float = true,
    size = "1200 760",
    center = true,
})

-- The quick popup (left-click on the tray icon, or `lituus --quick`) needs no rule here: Lituus
-- sets its own, which opens it under the tray icon, or in the corner by the bar from a key.

-- Start in the background with Hyprland, so NetworkManager can ask for the passwords kept in
-- your keyring when it connects at login. Or leave it out and turn on Start at login in Lituus's
-- Settings, which writes it into Lituus's file.
hl.on("hyprland.start", function()
    hl.exec_cmd("lituus --background")
end)

-- Open the window (of the one running in the background), the quick popup, or switch Wi-Fi.
hl.bind("SUPER + N", hl.dsp.exec_cmd("lituus"))
hl.bind("SUPER + SHIFT + N", hl.dsp.exec_cmd("lituus --quick"))
hl.bind("XF86WLAN", hl.dsp.exec_cmd("lituus --toggle-wifi"))
