//! Lituus's own file next to the user's Hyprland config: `lituus.lua`, which hyprland.lua loads
//! with `require("lituus")` (Hyprland puts its config folder on Lua's path), or `lituus.conf`
//! with `source =` before Hyprland 0.55. The user's own config is only read, never written,
//! except by Set up… (D-44): after asking, it adds the load line at the end, with a copy first.
//! Each page that writes to it has a part of its own, from its first line ("-- Written by Lituus
//! (Displays).") to the next page's, and writes only that part.

use std::path::{Path, PathBuf};

use crate::binds::{Bind, Config, Ran, Setting};
use crate::model::Version;

/// The user's binds and settings that run after Lituus's file (`ConfigFile::later_in`).
#[derive(Debug, Default, PartialEq)]
pub struct Later<'a> {
    pub binds: Vec<&'a Bind>,
    pub settings: Vec<&'a Setting>,
}

/// What the user's config does about Lituus's file, as the Displays and Input pages say it. It
/// reads the whole config, so the pages read it with Hyprland's state, off the window's thread
/// (R7-7).
#[derive(Clone, Debug, Default)]
pub struct Around {
    /// The config loads Lituus's file (`ConfigFile::loaded_in`).
    pub loaded: bool,
    /// The settings it makes after Lituus's file, which win whenever Hyprland reads it
    /// (`ConfigFile::later_in`).
    pub later: Vec<Setting>,
}

/// Whether the Hyprland running reads a Lua config: the one decision every page and Set up…
/// go by. Hyprland 0.57 and later read only Lua: a hyprland.conf alone is ignored, and a
/// hyprland.lua made in its place. 0.55 and 0.56 read hyprland.lua, or else a hyprland.conf alone
/// with the old (hyprlang) parser, and make a hyprland.lua when there's neither; older ones read
/// only hyprlang. `eval` works only on Lua and `keyword` only on hyprlang. Without a version (no
/// Hyprland to ask), the files decide.
pub fn reads_lua(version: Option<&Version>, dir: &Path) -> bool {
    match version {
        Some(v) if !v.lua() => false,
        Some(v) if !v.hyprlang() => true,
        _ => dir.join("hyprland.lua").exists() || !dir.join("hyprland.conf").exists(),
    }
}

/// `$XDG_CONFIG_HOME/hypr`, or `~/.config/hypr`.
pub fn config_dir() -> PathBuf {
    match std::env::var_os("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        Some(config) => PathBuf::from(config).join("hypr"),
        None => std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default().join(".config/hypr"),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfigFile {
    pub dir: PathBuf,
    /// Lua (Hyprland 0.55 and later) or hyprlang.
    pub lua: bool,
}

impl ConfigFile {
    pub fn new(dir: impl Into<PathBuf>, lua: bool) -> Self {
        Self { dir: dir.into(), lua }
    }

    /// `lituus.lua` or `lituus.conf`.
    pub fn path(&self) -> PathBuf {
        self.dir.join(if self.lua { "lituus.lua" } else { "lituus.conf" })
    }

    /// The user's main config.
    pub fn main_path(&self) -> PathBuf {
        self.dir.join(if self.lua { "hyprland.lua" } else { "hyprland.conf" })
    }

    /// The line the user's config needs to load Lituus's file: for hyprlang the file where it is
    /// (`XDG_CONFIG_HOME` may not be ~/.config), with `~` for the home folder.
    pub fn load_line(&self) -> String {
        if self.lua {
            "require(\"lituus\")".to_owned()
        } else {
            let path = self.path();
            let home = std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from);
            match home.as_deref().and_then(|h| path.strip_prefix(h).ok()) {
                Some(rest) => format!("source = ~/{}", rest.display()),
                None => format!("source = {}", path.display()),
            }
        }
    }

    /// The comment and the line Set up… adds at the end of the user's config (D-44).
    pub fn load_lines(&self) -> (String, String) {
        let comment = if self.lua { "--" } else { "#" };
        (format!("{comment} Lituus's settings, from the pages that change Hyprland"), self.load_line())
    }

    /// Where Set up… keeps a copy of the user's config first: hyprland.lua.bak, or .bak.1 and on
    /// when that's taken (the user's own copy, or an earlier one).
    pub fn backup_path(&self) -> PathBuf {
        lituus_fs::backup_name(&self.main_path())
    }

    /// Adds the load line at the end of the user's main config, after copying it to
    /// `backup_path` (D-44: only from the dialog that asks first). It appends to the file where
    /// it is, so a config that's a link into the user's dotfiles stays a link. Lituus's own file
    /// is made first if no page has written it yet: Hyprland shows a config error for a
    /// `require` or `source` of a file that isn't there. Returns the copy.
    pub fn add_load_line(&self) -> std::io::Result<PathBuf> {
        use std::io::Write;
        let main = self.main_path();
        let text = std::fs::read_to_string(&main)?;
        // Opened first: a config that can't be written to (read-only, a link into the Nix store)
        // gets no copy, so trying again doesn't leave one copy after another.
        let mut file = std::fs::OpenOptions::new().append(true).open(&main)?;
        if !self.path().exists() {
            let comment = if self.lua { "--" } else { "#" };
            self.write(&format!("{comment} Lituus's file: its pages add their settings here.\n"))?;
        }
        let backup = lituus_fs::back_up(&main)?;
        let (comment, line) = self.load_lines();
        // One empty line before it.
        let gap = match () {
            _ if text.is_empty() || text.ends_with("\n\n") => "",
            _ if text.ends_with('\n') => "\n",
            _ => "\n\n",
        };
        file.write_all(format!("{gap}{comment}\n{line}\n").as_bytes())?;
        Ok(backup)
    }

    /// Takes back what `add_load_line` added, when Hyprland can't read the config with it (a
    /// hyprland.lua that ends in `return`, R2-4): the config is cut back to its copy (`backup`),
    /// where it is, so a link stays a link, and the copy goes. Only when it still starts as the
    /// copy has it: otherwise it was changed since, and is left alone. Whether it was taken back.
    pub fn take_back_load_line(&self, backup: &Path) -> std::io::Result<bool> {
        let main = self.main_path();
        let was = std::fs::read(backup)?;
        if !std::fs::read(&main)?.starts_with(&was) {
            return Ok(false);
        }
        std::fs::OpenOptions::new().write(true).open(&main)?.set_len(was.len() as u64)?;
        std::fs::remove_file(backup)?;
        Ok(true)
    }

    /// Where the user's config loads Lituus's file: the file and line of the `require("lituus")`
    /// or of the `source` that names lituus.conf, in the main config or any file it loads in
    /// turn (dotfiles keep the user's own lines in one, as ML4W's conf/custom.conf). None: it
    /// doesn't. The config is read as Shortcuts reads it for its binds (`read_binds`), so every
    /// page and Set up… give one answer: a line in a comment, or in a file Hyprland never reads,
    /// loads nothing.
    pub fn loaded_at(&self) -> Option<(PathBuf, usize)> {
        self.loaded_in(&crate::binds::read(&self.dir, self.lua))
    }

    /// `loaded_at`, in a config read already.
    pub fn loaded_in(&self, config: &Config) -> Option<(PathBuf, usize)> {
        self.load_in(config).map(|(file, line, _)| (file, line))
    }

    /// Where the config loads Lituus's file, and how far it had run there.
    fn load_in(&self, config: &Config) -> Option<(PathBuf, usize, Ran)> {
        if self.lua {
            let at = config.requires.iter().find(|r| r.name == "lituus");
            at.map(|r| (r.file.clone(), r.line, r.before))
        } else {
            let own = self.path();
            let at = config.sources.iter().find(|s| same_file(&s.target, &own));
            at.map(|s| (s.file.clone(), s.line, s.before))
        }
    }

    /// What the user's own config sets again after it loads Lituus's file: its binds and
    /// settings that run later, in any file (the rest of the one with the load line, a file it
    /// sources or requires after it), and so win over Lituus's. Displays, Input and Shortcuts ask
    /// this one question, so each can name the line that overrides it. Empty when the config
    /// doesn't load Lituus's file.
    pub fn later_in<'a>(&self, config: &'a Config) -> Later<'a> {
        let Some((_, _, ran)) = self.load_in(config) else { return Later::default() };
        let own = self.path();
        let theirs = |file: &Path| !same_file(file, &own);
        Later {
            binds: config.binds.iter().skip(ran.binds).filter(|b| theirs(&b.file)).collect(),
            settings: config.settings.iter().skip(ran.settings).filter(|s| theirs(&s.file)).collect(),
        }
    }

    /// What the user's config does about Lituus's file (`Around`): it reads the whole config.
    pub fn around(&self) -> Around {
        let config = crate::binds::read(&self.dir, self.lua);
        Around {
            loaded: self.loaded_in(&config).is_some(),
            later: self.later_in(&config).settings.into_iter().cloned().collect(),
        }
    }

    /// Whether the user's config loads Lituus's file (`loaded_at`).
    pub fn loaded(&self) -> bool {
        self.loaded_at().is_some()
    }

    pub fn read(&self) -> Option<String> {
        std::fs::read_to_string(self.path()).ok()
    }

    /// The part of the file the page `name` wrote ("Displays", "Input").
    pub fn read_section(&self, name: &str) -> Option<String> {
        section(&self.read()?, name)
    }

    /// Writes the page's part of the file, keeping the other pages' parts. A file that's there
    /// but can't be read is an error, not an empty file: the other parts would be lost.
    pub fn write_section(&self, name: &str, part: &str) -> std::io::Result<()> {
        let _writing = WRITING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let text = lituus_fs::read_or_empty(&self.path())?;
        self.write_unlocked(&with_section(&text, name, part))
    }

    /// Writes the file whole, through a temporary file, so Hyprland never reads half of it. A
    /// file that's a link into the user's dotfiles stays a link.
    pub fn write(&self, text: &str) -> std::io::Result<()> {
        let _writing = WRITING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        self.write_unlocked(text)
    }

    fn write_unlocked(&self, text: &str) -> std::io::Result<()> {
        std::fs::create_dir_all(&self.dir)?;
        lituus_fs::write_atomic(&self.path(), text)
    }
}

/// Whether two paths name one file, also one that isn't there yet (in a folder that is): written
/// another way (`./lituus.conf`), or through a link to the folder or the file.
pub fn same_file(a: &Path, b: &Path) -> bool {
    let real = |p: &Path| p.canonicalize().ok().or_else(|| Some(p.parent()?.canonicalize().ok()?.join(p.file_name()?)));
    a == b || real(a).is_some_and(|a| Some(a) == real(b))
}

/// Held while the file is read, changed and written: Displays (on the window's thread), Input
/// (its worker) and Shortcuts (a thread per change) each write their part, and without it one
/// could write back another's part as it was before that one's change.
static WRITING: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// The page a part starts with: "Accessibility" for `-- Written by Lituus (Accessibility). …`.
fn part_header(line: &str) -> Option<String> {
    let trimmed = line.trim_start_matches(['-', '#']).trim_start();
    (line.starts_with("--") || line.starts_with('#'))
        .then(|| trimmed.strip_prefix("Written by Lituus (")?.split_once(')').map(|(p, _)| p.to_owned()))
        .flatten()
}

/// The page whose part of Lituus's file has line `line` (counted from 1): where a bind read from
/// the file was set. None before the first part.
pub fn page_at(text: &str, line: usize) -> Option<String> {
    text.lines().take(line).fold(None, |page, l| part_header(l).or(page))
}

/// The file's parts: (page, its lines). Text before the first part has no page.
fn sections(text: &str) -> Vec<(Option<String>, String)> {
    let mut parts: Vec<(Option<String>, String)> = vec![(None, String::new())];
    for line in text.lines() {
        let page = part_header(line);
        if page.is_some() {
            parts.push((page, String::new()));
        }
        let last = &mut parts.last_mut().expect("there's always a part").1;
        last.push_str(line);
        last.push('\n');
    }
    for (_, text) in &mut parts {
        let kept = text.trim_end().len();
        text.truncate(kept);
        if !text.is_empty() {
            text.push('\n');
        }
    }
    parts.retain(|(page, text)| page.is_some() || !text.is_empty());
    parts
}

/// The file's parts, in order: the page that wrote each ("Displays"; none for the lines before
/// the first), and its text.
pub fn sections_of(text: &str) -> Vec<(Option<String>, String)> {
    sections(text)
}

/// Whether two parts make the same lines, but for blank ones and comments (`#`, `--`): a part
/// read back and written again says all it said, so nothing was lost on the way.
pub fn same_lines(a: &str, b: &str) -> bool {
    let lines = |t: &str| -> Vec<String> {
        t.lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with("--"))
            .map(str::to_owned)
            .collect()
    };
    lines(a) == lines(b)
}

/// The part the page `name` wrote, if the file has one.
pub fn section(text: &str, name: &str) -> Option<String> {
    sections(text).into_iter().find(|(page, _)| page.as_deref() == Some(name)).map(|(_, text)| text)
}

/// The file with the page's part replaced by `part` (or added at the end), the rest as it was.
pub fn with_section(text: &str, name: &str, part: &str) -> String {
    let mut parts = sections(text);
    let part = format!("{}\n", part.trim_end());
    match parts.iter_mut().find(|(page, _)| page.as_deref() == Some(name)) {
        Some(p) => p.1 = part,
        None => parts.push((Some(name.to_owned()), part)),
    }
    parts.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>().join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lituus-hypr-config-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A bind read from Lituus's file says which page set it (Shortcuts' "Lituus's" group).
    #[test]
    fn a_line_of_lituus_file_is_in_the_part_of_the_page_that_wrote_it() {
        let text = "-- Lituus's file\n-- Written by Lituus (Shortcuts).\nhl.bind(\"SUPER + Q\", hl.dsp.window.close())\n\n\
                    -- Written by Lituus (Accessibility). Change it in Lituus.\nhl.bind(\"SUPER + equal\", hl.dsp.exec_cmd(\"lituus --zoom in\"))\n";
        assert_eq!(page_at(text, 1), None);
        assert_eq!(page_at(text, 3).as_deref(), Some("Shortcuts"));
        assert_eq!(page_at(text, 4).as_deref(), Some("Shortcuts"));
        assert_eq!(page_at(text, 6).as_deref(), Some("Accessibility"));
        assert_eq!(page_at(text, 60).as_deref(), Some("Accessibility"));
    }

    #[test]
    fn set_up_adds_the_line_at_the_end_after_a_copy() {
        let d = dir("setup-lua");
        let file = ConfigFile::new(&d, true);
        std::fs::write(file.main_path(), "hl.config({ general = { gaps_in = 4 } })").unwrap();
        assert!(!file.loaded());
        let backup = file.add_load_line().unwrap();
        assert_eq!(backup, d.join("hyprland.lua.bak"));
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), "hl.config({ general = { gaps_in = 4 } })");
        assert_eq!(
            std::fs::read_to_string(file.main_path()).unwrap(),
            "hl.config({ general = { gaps_in = 4 } })\n\n-- Lituus's settings, from the pages that change Hyprland\nrequire(\"lituus\")\n"
        );
        assert!(file.loaded());
        // A copy that's already there is kept.
        assert_eq!(file.backup_path(), d.join("hyprland.lua.bak.1"));
    }

    /// A name for the copy that's a link to nothing is taken too: a copy made "to" it goes through
    /// the link, to wherever it points, and the user's config is kept nowhere they'd look.
    #[test]
    fn set_up_doesnt_write_its_copy_through_a_link() {
        let d = dir("setup-bak-link");
        let file = ConfigFile::new(&d, true);
        std::fs::write(file.main_path(), "-- mine\n").unwrap();
        std::os::unix::fs::symlink(d.join("elsewhere"), d.join("hyprland.lua.bak")).unwrap();
        let backup = file.add_load_line().unwrap();
        assert_eq!(backup, d.join("hyprland.lua.bak.1"));
        assert!(!d.join("elsewhere").exists(), "the copy went through the link");
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), "-- mine\n");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The line Set up… adds doesn't name a file that isn't there: Hyprland shows a config error
    /// for a `require` of a missing module and a `source` of a missing file. A file that's there
    /// is kept.
    #[test]
    fn set_up_leaves_a_file_for_the_line_to_load() {
        for lua in [true, false] {
            let d = dir(if lua { "setup-new-lua" } else { "setup-new-conf" });
            let file = ConfigFile::new(&d, lua);
            std::fs::write(file.main_path(), "").unwrap();
            file.add_load_line().unwrap();
            assert!(file.path().exists(), "{} isn't there", file.path().display());
            assert_eq!(file.read_section("Displays"), None);
            std::fs::remove_dir_all(&d).unwrap();
        }
        let d = dir("setup-kept");
        let file = ConfigFile::new(&d, true);
        std::fs::write(file.main_path(), "").unwrap();
        file.write("-- Written by Lituus (Input).\n").unwrap();
        file.add_load_line().unwrap();
        assert_eq!(file.read().as_deref(), Some("-- Written by Lituus (Input).\n"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Lua or hyprlang: what the Hyprland running reads, by its version and the config there.
    #[test]
    fn lua_or_hyprlang_as_hyprland_reads_it() {
        let version = |v: &str| Version { version: v.into(), ..Default::default() };
        // 0.54 with a hyprland.lua written ahead of the upgrade: hyprlang.
        let d = dir("reads-054");
        std::fs::write(d.join("hyprland.conf"), "").unwrap();
        std::fs::write(d.join("hyprland.lua"), "").unwrap();
        assert!(!reads_lua(Some(&version("0.54.2")), &d));
        assert!(reads_lua(Some(&version("0.57.0")), &d));
        // 0.55 and 0.56 with only a hyprland.conf: the old parser. 0.57 has none: it reads the
        // hyprland.lua it makes.
        std::fs::remove_file(d.join("hyprland.lua")).unwrap();
        assert!(!reads_lua(Some(&version("0.56.2")), &d));
        assert!(!reads_lua(Some(&version("0.55.0")), &d));
        assert!(reads_lua(Some(&version("0.57.0")), &d));
        assert!(!reads_lua(None, &d));
        // Neither: Hyprland makes a hyprland.lua.
        std::fs::remove_file(d.join("hyprland.conf")).unwrap();
        assert!(reads_lua(None, &d));
        assert!(!reads_lua(Some(&version("0.53.3")), &d));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn set_up_writes_a_source_line_for_hyprlang() {
        let d = dir("setup-conf");
        let file = ConfigFile::new(&d, false);
        std::fs::write(file.main_path(), "monitor = , preferred, auto, 1\n").unwrap();
        file.add_load_line().unwrap();
        assert_eq!(
            std::fs::read_to_string(file.main_path()).unwrap(),
            format!(
                "monitor = , preferred, auto, 1\n\n# Lituus's settings, from the pages that change Hyprland\nsource = {}\n",
                d.join("lituus.conf").display()
            )
        );
        assert!(file.loaded());
    }

    /// The line counts in any file the config sources, not only in hyprland.conf itself: dotfiles
    /// keep the user's own lines in a file of their own (ML4W's conf/custom.conf), since they
    /// replace hyprland.conf when they update. Set up… would otherwise add the line a second
    /// time, and every bind in Lituus's file would run twice.
    #[test]
    fn a_source_line_in_a_sourced_file_counts() {
        let d = dir("loaded-sourced");
        let file = ConfigFile::new(&d, false);
        std::fs::create_dir_all(d.join("conf")).unwrap();
        std::fs::write(file.main_path(), "source = ./conf/custom.conf\n").unwrap();
        std::fs::write(d.join("conf/custom.conf"), "# mine\n").unwrap();
        assert!(!file.loaded());
        std::fs::write(d.join("conf/custom.conf"), format!("source = {}\n", file.path().display())).unwrap();
        assert!(file.loaded());
        // A file the config doesn't read doesn't count.
        std::fs::write(d.join("conf/custom.conf"), "# mine\n").unwrap();
        std::fs::write(d.join("conf/unused.conf"), format!("source = {}\n", file.path().display())).unwrap();
        assert!(!file.loaded());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_source_line_names_the_folder_the_file_is_in() {
        let f = ConfigFile::new("/x/cfg/hypr", false);
        assert_eq!(f.load_line(), "source = /x/cfg/hypr/lituus.conf");
        if let Some(home) = std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from) {
            let f = ConfigFile::new(home.join(".config/hypr"), false);
            assert_eq!(f.load_line(), "source = ~/.config/hypr/lituus.conf");
        }
    }

    #[test]
    fn a_config_that_cant_be_written_gets_no_copy() {
        use std::os::unix::fs::PermissionsExt;
        let d = dir("setup-readonly");
        let file = ConfigFile::new(&d, true);
        std::fs::write(file.main_path(), "-- mine\n").unwrap();
        std::fs::set_permissions(file.main_path(), std::fs::Permissions::from_mode(0o444)).unwrap();
        // Root may write to it anyway.
        if std::fs::OpenOptions::new().append(true).open(file.main_path()).is_ok() {
            return;
        }
        assert!(file.add_load_line().is_err());
        assert!(!d.join("hyprland.lua.bak").exists(), "a copy was left behind");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn set_up_keeps_a_linked_config_a_link() {
        let d = dir("setup-link");
        let dotfiles = dir("setup-link-dotfiles").join("hyprland.lua");
        std::fs::write(&dotfiles, "-- mine\n").unwrap();
        std::os::unix::fs::symlink(&dotfiles, d.join("hyprland.lua")).unwrap();
        let file = ConfigFile::new(&d, true);
        file.add_load_line().unwrap();
        assert!(std::fs::symlink_metadata(file.main_path()).unwrap().file_type().is_symlink());
        assert!(std::fs::read_to_string(&dotfiles).unwrap().ends_with("require(\"lituus\")\n"));
        // No config at all: nothing to add it to.
        assert!(ConfigFile::new(dir("setup-none"), true).add_load_line().is_err());
    }

    /// A load line Hyprland can't read (after a `return`, R2-4) is taken back: the config is as
    /// it was, still a link, and its copy goes. One changed since is left alone.
    #[test]
    fn a_load_line_is_taken_back_where_it_was_added() {
        let d = dir("setup-take-back");
        let dotfiles = dir("setup-take-back-dotfiles").join("hyprland.lua");
        let mine = "local M = {}\nreturn M";
        std::fs::write(&dotfiles, mine).unwrap();
        std::os::unix::fs::symlink(&dotfiles, d.join("hyprland.lua")).unwrap();
        let file = ConfigFile::new(&d, true);
        let backup = file.add_load_line().unwrap();
        assert!(std::fs::read_to_string(&dotfiles).unwrap().ends_with("require(\"lituus\")\n"));
        assert!(file.take_back_load_line(&backup).unwrap());
        assert_eq!(std::fs::read_to_string(&dotfiles).unwrap(), mine);
        assert!(std::fs::symlink_metadata(file.main_path()).unwrap().file_type().is_symlink());
        assert!(!backup.exists());
        // Changed in between: left as it is, with its copy.
        let backup = file.add_load_line().unwrap();
        std::fs::write(&dotfiles, "-- rewritten\n").unwrap();
        assert!(!file.take_back_load_line(&backup).unwrap());
        assert_eq!(std::fs::read_to_string(&dotfiles).unwrap(), "-- rewritten\n");
        assert!(backup.exists());
        std::fs::remove_dir_all(&d).unwrap();
        std::fs::remove_dir_all(dotfiles.parent().unwrap()).unwrap();
    }

    /// Only what Hyprland runs counts. A `require("lituus")` in a Lua file hyprland.lua never
    /// requires (an old copy kept in the folder), or inside a block comment, loads nothing: taken
    /// for loaded, no page says so, and what they saved is gone at Hyprland's next start. One in
    /// a module of a subfolder does load it.
    #[test]
    fn only_a_require_hyprland_runs_counts() {
        let d = dir("lua-followed");
        let f = ConfigFile::new(&d, true);
        std::fs::write(d.join("hyprland.lua"), "--[[\nrequire(\"lituus\")\n]]\nhl.config({})\n").unwrap();
        assert!(!f.loaded(), "a require in a block comment");
        std::fs::write(d.join("hyprland.lua"), "hl.config({})\n").unwrap();
        std::fs::write(d.join("old.lua"), "require(\"lituus\")\n").unwrap();
        assert!(!f.loaded(), "a file hyprland.lua doesn't require");
        std::fs::remove_file(d.join("old.lua")).unwrap();
        std::fs::create_dir_all(d.join("conf")).unwrap();
        std::fs::write(d.join("hyprland.lua"), "require(\"conf.custom\")\n").unwrap();
        std::fs::write(d.join("conf/custom.lua"), "require(\"lituus\")\n").unwrap();
        assert!(f.loaded(), "a module in a subfolder");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A `source` of another file that happens to be called lituus.conf isn't Lituus's file.
    #[test]
    fn only_a_source_of_lituuss_own_file_counts() {
        let d = dir("conf-other");
        let f = ConfigFile::new(&d, false);
        std::fs::create_dir_all(d.join("old")).unwrap();
        std::fs::write(d.join("old/lituus.conf"), "").unwrap();
        std::fs::write(d.join("hyprland.conf"), "source = ./old/lituus.conf\n").unwrap();
        assert!(!f.loaded());
        // Written another way, it's still the file.
        std::fs::write(d.join("hyprland.conf"), "$dir = .\nsource = $dir/lituus.conf\n").unwrap();
        assert!(f.loaded());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn finds_the_require_in_a_file_the_config_requires() {
        let d = dir("lua");
        let f = ConfigFile::new(&d, true);
        std::fs::write(d.join("hyprland.lua"), "-- require(\"lituus\") is commented out\nrequire(\"monitors\")\n")
            .unwrap();
        assert!(!f.loaded());
        std::fs::write(d.join("monitors.lua"), "require ( 'lituus' )\n").unwrap();
        assert!(f.loaded());
        // Our own file doesn't count.
        std::fs::remove_file(d.join("monitors.lua")).unwrap();
        f.write("require(\"lituus\")\n").unwrap();
        assert!(!f.loaded());
        assert_eq!(f.read().as_deref(), Some("require(\"lituus\")\n"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn each_page_writes_its_own_part() {
        let displays = "-- Written by Lituus (Displays). Change it in Lituus.\n\nhl.monitor({ output = \"DP-1\" })\n";
        let input = "-- Written by Lituus (Input). Change it in Lituus.\n\nhl.config({ input = {} })\n";
        // A file from before there were parts is the Displays part.
        assert_eq!(section(displays, "Displays").as_deref(), Some(displays));
        assert_eq!(section(displays, "Input"), None);
        let both = with_section(displays, "Input", input);
        assert_eq!(both, format!("{displays}\n{input}"));
        assert_eq!(section(&both, "Displays").as_deref(), Some(displays));
        assert_eq!(section(&both, "Input").as_deref(), Some(input));
        // Replacing one keeps the other and the order.
        let moved = displays.replace("DP-1", "DP-2");
        let again = with_section(&both, "Displays", &moved);
        assert_eq!(again, format!("{moved}\n{input}"));
        assert_eq!(with_section("", "Input", input), input);
        // hyprlang's comments too.
        let conf = "# Written by Lituus (Displays).\nmonitor = DP-1, preferred, auto, 1\n";
        assert_eq!(
            section(&with_section(conf, "Input", "# Written by Lituus (Input).\ninput {\n}\n"), "Displays").as_deref(),
            Some(conf)
        );
        let d = dir("sections");
        let f = ConfigFile::new(&d, true);
        f.write_section("Input", input).unwrap();
        f.write_section("Displays", displays).unwrap();
        assert_eq!(f.read_section("Input").as_deref(), Some(input));
        assert_eq!(f.read().unwrap(), format!("{input}\n{displays}"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn lituus_file_thats_a_link_stays_a_link() {
        let d = dir("own-link");
        let dotfiles = dir("own-link-dotfiles").join("lituus.lua");
        std::fs::write(&dotfiles, "").unwrap();
        std::os::unix::fs::symlink(&dotfiles, d.join("lituus.lua")).unwrap();
        let f = ConfigFile::new(&d, true);
        f.write_section("Input", "-- Written by Lituus (Input).\n").unwrap();
        assert!(std::fs::symlink_metadata(f.path()).unwrap().file_type().is_symlink());
        assert!(std::fs::read_to_string(&dotfiles).unwrap().contains("Input"));
        std::fs::remove_dir_all(&d).unwrap();
        std::fs::remove_dir_all(dotfiles.parent().unwrap()).unwrap();
    }

    /// A file that can't be read isn't taken as empty: writing one part would drop the others.
    #[test]
    fn a_file_that_cant_be_read_isnt_written_over() {
        let d = dir("own-unreadable");
        let f = ConfigFile::new(&d, true);
        let text = b"-- Written by Lituus (Displays).\n-- caf\xe9\nhl.monitor({ output = \"DP-1\" })\n";
        std::fs::write(f.path(), text).unwrap();
        assert!(f.write_section("Input", "-- Written by Lituus (Input).\n").is_err());
        assert_eq!(std::fs::read(f.path()).unwrap(), text);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Displays, Input and Shortcuts write their parts from their own threads: none is lost.
    #[test]
    fn pages_writing_at_once_keep_each_others_parts() {
        let d = dir("own-threads");
        let f = ConfigFile::new(&d, true);
        let threads: Vec<_> = ["Displays", "Input", "Shortcuts"]
            .into_iter()
            .map(|page| {
                let f = f.clone();
                std::thread::spawn(move || {
                    for i in 0..100 {
                        f.write_section(page, &format!("-- Written by Lituus ({page}).\n-- {i}\n")).unwrap();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        for page in ["Displays", "Input", "Shortcuts"] {
            assert_eq!(f.read_section(page), Some(format!("-- Written by Lituus ({page}).\n-- 99\n")));
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// What the user's config sets after Lituus's file wins over it, in whatever file it is: the
    /// rest of the file with the load line, and the files loaded after it. What comes before,
    /// and Lituus's own file, doesn't count.
    #[test]
    fn what_runs_after_lituuss_file() {
        use crate::binds::Set;
        let names = |later: &Later| -> Vec<(Set, String, usize)> {
            later
                .settings
                .iter()
                .map(|s| (s.what.clone(), s.file.file_name().unwrap().to_string_lossy().into_owned(), s.line))
                .collect()
        };
        let d = dir("later-lua");
        let f = ConfigFile::new(&d, true);
        std::fs::write(
            d.join("hyprland.lua"),
            "hl.monitor({ output = \"DP-2\", mode = \"preferred\" })\nhl.bind(\"SUPER + W\", hl.dsp.window.close())\n\
             require(\"lituus\")\nrequire(\"monitors\")\nhl.config({ input = { kb_layout = \"us\", touchpad = { tap_to_click = false } }, general = { gaps_in = 2 } })\n",
        )
        .unwrap();
        std::fs::write(
            d.join("monitors.lua"),
            "hl.monitor({ output = \"desc:Dell U2720Q\", mode = \"preferred\" })\nhl.device({ name = \"mouse\", sensitivity = 1 })\nhl.bind(\"SUPER + Q\", hl.dsp.window.close())\n",
        )
        .unwrap();
        f.write("hl.monitor({ output = \"DP-1\" })\nhl.bind(\"SUPER + Q\", hl.dsp.exit())\n").unwrap();
        let config = crate::binds::read(&d, true);
        let later = f.later_in(&config);
        assert_eq!(
            names(&later),
            [
                (
                    Set::Monitor("desc:Dell U2720Q".into(), vec![("mode".into(), "preferred".into())]),
                    "monitors.lua".into(),
                    1
                ),
                (Set::Device("mouse".into(), "sensitivity".into(), "1".into()), "monitors.lua".into(), 2),
                (Set::Input("kb_layout".into(), "us".into()), "hyprland.lua".into(), 5),
                (Set::Input("touchpad.tap_to_click".into(), "0".into()), "hyprland.lua".into(), 5),
            ]
        );
        let binds: Vec<(&str, usize)> = later.binds.iter().map(|b| (b.key.as_str(), b.line)).collect();
        assert_eq!(binds, [("Q", 3)]);
        // Loaded last, nothing wins over it.
        std::fs::write(d.join("hyprland.lua"), "require(\"monitors\")\nrequire(\"lituus\")\n").unwrap();
        assert_eq!(f.later_in(&crate::binds::read(&d, true)), Later::default());
        // Not loaded at all: nothing to say.
        std::fs::write(d.join("hyprland.lua"), "require(\"monitors\")\n").unwrap();
        assert_eq!(f.later_in(&crate::binds::read(&d, true)), Later::default());
        std::fs::remove_dir_all(&d).unwrap();

        let d = dir("later-conf");
        let f = ConfigFile::new(&d, false);
        std::fs::create_dir_all(d.join("conf")).unwrap();
        std::fs::write(
            d.join("hyprland.conf"),
            format!(
                "monitor = DP-2, preferred, auto, 1\nsource = {}\nsource = ./conf/after.conf\ninput {{\n    kb_layout = de\n    touchpad {{\n        tap-to-click = false\n    }}\n}}\n\
                 device {{\n    sensitivity = 1\n    name = mouse\n}}\ninput:repeat_rate = 30\nmonitor = , preferred, auto, 1\n",
                f.path().display()
            ),
        )
        .unwrap();
        std::fs::write(d.join("conf/after.conf"), "monitor = DP-1, preferred, auto, 1\nbind = SUPER, Q, killactive\n")
            .unwrap();
        f.write("monitor = DP-1, 1920x1080@60, 0x0, 1\nbind = SUPER, Q, exit\n").unwrap();
        let config = crate::binds::read(&d, false);
        let later = f.later_in(&config);
        assert_eq!(
            names(&later),
            [
                (
                    Set::Monitor(
                        "DP-1".into(),
                        vec![
                            ("mode".into(), "preferred".into()),
                            ("position".into(), "auto".into()),
                            ("scale".into(), "1".into())
                        ]
                    ),
                    "after.conf".into(),
                    1
                ),
                (Set::Input("kb_layout".into(), "de".into()), "hyprland.conf".into(), 5),
                (Set::Input("touchpad.tap_to_click".into(), "0".into()), "hyprland.conf".into(), 7),
                (Set::Device("mouse".into(), "sensitivity".into(), "1".into()), "hyprland.conf".into(), 11),
                (Set::Input("repeat_rate".into(), "30".into()), "hyprland.conf".into(), 14),
            ]
        );
        let binds: Vec<(&str, usize)> = later.binds.iter().map(|b| (b.key.as_str(), b.line)).collect();
        assert_eq!(binds, [("Q", 2)]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn finds_the_source_line() {
        let d = dir("conf");
        let f = ConfigFile::new(&d, false);
        std::fs::write(d.join("hyprland.conf"), "monitor = , preferred, auto, 1\n").unwrap();
        assert!(!f.loaded());
        std::fs::write(d.join("hyprland.conf"), format!("{}\n", f.load_line())).unwrap();
        assert_eq!(f.loaded_at(), Some((d.join("hyprland.conf"), 1)));
        // With a comment after it.
        std::fs::write(d.join("hyprland.conf"), format!("# mine\n{} # Lituus\n", f.load_line())).unwrap();
        assert_eq!(f.loaded_at(), Some((d.join("hyprland.conf"), 2)));
        assert_eq!(f.path(), d.join("lituus.conf"));
        std::fs::remove_dir_all(&d).unwrap();
    }
}
