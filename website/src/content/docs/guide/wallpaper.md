---
title: Wallpaper
description: Setting wallpapers with awww or hyprpaper, per monitor, with transitions, a slideshow and a command after each change.
---

The Wallpaper page sets pictures through the program that draws them: **awww** (swww's new name,
0.12 and newer) or **hyprpaper** (0.8 and newer). With neither installed, it says so. With one
installed but not running, it offers to start it and shows the line that starts it with Hyprland.

![The Wallpaper page: the two monitors with their pictures, a folder of landscapes, and how the pictures are shown](../../../assets/screenshots/wallpaper.png)

## Pictures

The top of the page shows your monitors with the picture each one has now. Below is a folder of
pictures (`~/Pictures/Wallpapers` if you have one, else `~/Pictures`) in a grid: click one to set
it. <kbd>/</kbd> searches them, the order is **Newest first** or another you choose, and **Random**
sets one at random. Choose another folder, go back to one you used before, and include its
subfolders' pictures; a subfolder is a tile of its own, which opens it.

The star at a picture's top right (or <kbd>F</kbd> on a picture) makes it a favourite. **Favourites**
is the grid's first part, with your favourites from any folder; a second click on the star takes a
picture out.

## Settings

- **Monitors**: where a click sets the picture, on all monitors or the ones you pick.
- **Fill**: fill the screen (cropping what doesn't fit), fit inside, stretch, centre (awww) or tile
  (hyprpaper). With awww, **Bar colour** fills the rest of the screen around a picture that fits
  inside or is centred.
- **Slideshow**: **Enabled** changes the picture by itself, **Every** 5 minutes up to once a day,
  in a random order or in order. **Pictures** is **Favourites** or **A folder**; with A folder, **Folder** is the one it
  goes through (at first the folder the grid shows), and **Choose…** picks another. hyprpaper runs
  a folder's slideshow itself; otherwise Lituus has to run in the background (in the tray, or with
  `lituus --background`). With awww, the slideshow's **Transition** and
  **Duration** are set here too; a picture you click uses the same transition. Only awww animates
  GIFs; with hyprpaper they're dimmed in the grid.
- **Backend**: awww or hyprpaper, and **Run after a change**: a command run after each new
  picture, with `{file}` for the picture, such as `matugen image {file}` to make new colours from
  it. Pictures clicked while it still runs don't wait for it, and it then runs once more, for the
  last of them.
- **Hyprland's splash text** (hyprpaper): the text drawn over the picture.

awww shows the last pictures again by itself after a restart. hyprpaper forgets what it's told
while it runs, so Lituus also writes `~/.config/hypr/hyprpaper.conf`: a block for each monitor you
set, with the rest of the file left as it is. When you have one already, Lituus asks once first and
keeps it as `hyprpaper.conf.bak` (or `.bak.1` and on, if that name is taken).

The page's settings are kept in the `[wallpaper]` section of `~/.config/lituus/config.toml`.
