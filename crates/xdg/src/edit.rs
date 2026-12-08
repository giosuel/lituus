//! Changing an app: Lituus never edits a system file. A change is written to the user's own copy
//! (~/.local/share/applications/<id>, which apps read first), made from the package's file the
//! first time; the rest of the file (other keys, translations, comments) stays as it is.
//! Restoring deletes the copy. Hiding is `NoDisplay=true` in the copy.
//!
//! A copy of a package's file names the fields its user changed (`X-Lituus-Changed`, D-113):
//! when the package's file changes, those are put on its new version and everything else
//! follows the package, and each can be reset on its own. A checksum (`X-Lituus-Saved`) says the
//! copy is as Lituus saved it: one edited by hand since isn't put on the new version, as what it
//! changes then can't be told from what the package changed.

use std::path::{Path, PathBuf};

use crate::{Dirs, exec};

/// A desktop file's lines, edited key by key.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DesktopFile {
    lines: Vec<String>,
}

pub const ENTRY: &str = "Desktop Entry";

/// The key of a copy that names the fields its user changed (and any other key of the main group
/// that differs from the package's file).
pub const CHANGED: &str = "X-Lituus-Changed";

/// The key of a copy with a checksum of the rest of it, as Lituus saved it.
pub const SAVED: &str = "X-Lituus-Saved";

/// The fields the Apps page shows, and marks when they're changed: the file's keys, but for
/// `Wayland` (Electron's flag in the commands, which is part of `Exec`) and `Actions` (the quick
/// actions, as one).
pub const FIELDS: [&str; 12] = [
    "NoDisplay",
    "Name",
    "Comment",
    "Icon",
    "Exec",
    "Wayland",
    "PrefersNonDefaultGPU",
    "Terminal",
    "Categories",
    "Keywords",
    "Actions",
    "StartupWMClass",
];

fn is_action_header(line: &str) -> bool {
    line.trim().starts_with("[Desktop Action ")
}

/// A key's name without its locale: `Name` for `Name[de]`.
fn base_key(key: &str) -> &str {
    key.split('[').next().unwrap_or(key).trim()
}

impl DesktopFile {
    pub fn parse(text: &str) -> DesktopFile {
        DesktopFile { lines: text.lines().map(str::to_owned).collect() }
    }

    pub fn text(&self) -> String {
        let mut t = self.lines.join("\n");
        t.push('\n');
        t
    }

    /// The lines of a group, in each place it is (a file may have it twice; GLib reads them as
    /// one, the later's keys winning): (first line after its header, end).
    fn groups(&self, group: &str) -> Vec<(usize, usize)> {
        let header = format!("[{group}]");
        let mut out = Vec::new();
        for (i, line) in self.lines.iter().enumerate() {
            if line.trim() == header {
                let start = i + 1;
                let end = self.lines[start..]
                    .iter()
                    .position(|l| l.trim().starts_with('['))
                    .map_or(self.lines.len(), |p| start + p);
                out.push((start, end));
            }
        }
        out
    }

    /// The lines that set `key` in a group, and with `translations` its `key[de]` lines too.
    fn key_lines(&self, group: &str, key: &str, translations: bool) -> Vec<usize> {
        let is_key = |k: &str| {
            k == key || (translations && k.strip_prefix(key).is_some_and(|r| r.starts_with('[') && r.ends_with(']')))
        };
        self.groups(group)
            .into_iter()
            .flat_map(|(start, end)| start..end)
            .filter(|&i| self.lines[i].split_once('=').is_some_and(|(k, _)| is_key(k.trim())))
            .collect()
    }

    /// A key's value; the last one when the file has it twice, as GLib and `desktop::parse` read it.
    pub fn get(&self, group: &str, key: &str) -> Option<String> {
        let i = *self.key_lines(group, key, false).last()?;
        self.lines[i].split_once('=').map(|(_, v)| v.trim().to_owned())
    }

    /// Sets a key (`None` removes it); a new key goes after the group's last key. A new value
    /// also removes the key's translations (`Name[de]`): a launcher in German would show those
    /// instead. The same value changes nothing, translations included.
    ///
    /// A line break or tab in the value is written escaped (`\n`, `\r`, `\t`, as the spec's
    /// strings have them), and any other control character as a space: a raw one would end the
    /// line and start another (`Exec=…`) from an icon file's name (the Fable review's S2-2).
    pub fn set(&mut self, group: &str, key: &str, value: Option<&str>) {
        let value = value.map(escape_controls);
        let value = value.as_deref();
        if self.get(group, key).as_deref() == value {
            return;
        }
        if self.groups(group).is_empty() {
            if self.lines.last().is_some_and(|l| !l.trim().is_empty()) {
                self.lines.push(String::new());
            }
            self.lines.push(format!("[{group}]"));
        }
        // The last line of the key is changed; the rest go: its translations, and any earlier
        // line of it, which GLib reads as overwritten.
        let mut gone = self.key_lines(group, key, true);
        let last = self.key_lines(group, key, false).last().copied();
        match (last, value) {
            (Some(i), Some(v)) => {
                self.lines[i] = format!("{key}={v}");
                gone.retain(|&g| g != i);
            }
            (None, Some(v)) => {
                let (start, end) = *self.groups(group).last().expect("the group was added");
                let mut at = end;
                while at > start && self.lines[at - 1].trim().is_empty() {
                    at -= 1;
                }
                self.lines.insert(at, format!("{key}={v}"));
                for g in &mut gone {
                    if *g >= at {
                        *g += 1;
                    }
                }
            }
            (_, None) => {}
        }
        for i in gone.into_iter().rev() {
            self.lines.remove(i);
        }
    }

    /// The groups of the file's quick actions ("Desktop Action new").
    pub fn actions(&self) -> Vec<String> {
        self.lines
            .iter()
            .filter_map(|l| l.trim().strip_prefix('[')?.strip_suffix(']'))
            .filter(|g| g.starts_with("Desktop Action "))
            .map(str::to_owned)
            .collect()
    }

    pub fn set_bool(&mut self, key: &str, on: bool) {
        self.set(ENTRY, key, on.then_some("true"));
    }

    /// Electron's Wayland flag in the command (`entry`) and in the quick actions' (`actions`).
    pub fn set_wayland(&mut self, on: bool, entry: bool, actions: bool) {
        if entry && let Some(exec) = self.get(ENTRY, "Exec") {
            self.set(ENTRY, "Exec", Some(&with_wayland(&exec, on)));
        }
        if actions {
            for group in self.actions() {
                if let Some(exec) = self.get(&group, "Exec") {
                    self.set(&group, "Exec", Some(&with_wayland(&exec, on)));
                }
            }
        }
    }

    /// A key of the main group as `from` has it, its translations included; none when `from`
    /// hasn't it. It stays where it was in this file.
    pub fn copy_key(&mut self, from: &DesktopFile, key: &str) {
        let text = |f: &DesktopFile| -> Vec<String> {
            f.key_lines(ENTRY, key, true).into_iter().map(|i| f.lines[i].clone()).collect()
        };
        let lines = text(from);
        if text(self) == lines {
            return;
        }
        let at = self.key_lines(ENTRY, key, true);
        let start = match at.first() {
            Some(&i) => i,
            None => {
                if self.groups(ENTRY).is_empty() {
                    self.lines.insert(0, format!("[{ENTRY}]"));
                }
                let (start, end) = *self.groups(ENTRY).last().expect("the group is there");
                let mut at = end;
                while at > start && self.lines[at - 1].trim().is_empty() {
                    at -= 1;
                }
                at
            }
        };
        // All are at or after `start`: taking them out doesn't move it.
        for i in at.into_iter().rev() {
            self.lines.remove(i);
        }
        for (n, line) in lines.into_iter().enumerate() {
            self.lines.insert(start + n, line);
        }
    }

    /// Each quick action's group as written, its header first (the blank lines after it left
    /// out).
    fn action_groups(&self) -> Vec<Vec<String>> {
        let mut out = Vec::new();
        let mut i = 0;
        while i < self.lines.len() {
            if !is_action_header(&self.lines[i]) {
                i += 1;
                continue;
            }
            let end = self.lines[i + 1..]
                .iter()
                .position(|l| l.trim().starts_with('['))
                .map_or(self.lines.len(), |p| i + 1 + p);
            let mut group = self.lines[i..end].to_vec();
            while group.last().is_some_and(|l| l.trim().is_empty()) {
                group.pop();
            }
            out.push(group);
            i = end;
        }
        out
    }

    /// The quick actions as `from` has them: its `Actions` key and its actions' groups, at the
    /// end of the file.
    pub fn copy_actions(&mut self, from: &DesktopFile) {
        let mut i = 0;
        while i < self.lines.len() {
            if is_action_header(&self.lines[i]) {
                let end = self.lines[i + 1..]
                    .iter()
                    .position(|l| l.trim().starts_with('['))
                    .map_or(self.lines.len(), |p| i + 1 + p);
                self.lines.drain(i..end);
            } else {
                i += 1;
            }
        }
        while self.lines.last().is_some_and(|l| l.trim().is_empty()) {
            self.lines.pop();
        }
        self.copy_key(from, "Actions");
        for group in from.action_groups() {
            self.lines.push(String::new());
            self.lines.extend(group);
        }
    }

    /// The keys of the main group without their locales, once each, as written.
    fn entry_keys(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for (start, end) in self.groups(ENTRY) {
            for line in &self.lines[start..end] {
                if let Some((k, _)) = line.split_once('=')
                    && !k.trim().starts_with('#')
                    && !out.iter().any(|o| o == base_key(k))
                {
                    out.push(base_key(k).to_owned());
                }
            }
        }
        out
    }

    /// A checksum of the file but `CHANGED` and `SAVED` (FNV-1a, which stays the same from one
    /// Rust to the next, unlike the standard library's hasher).
    fn checksum(&self) -> String {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        let ours = |l: &str| l.split_once('=').is_some_and(|(k, _)| matches!(k.trim(), CHANGED | SAVED));
        for line in self.lines.iter().filter(|l| !ours(l)) {
            for b in line.trim().bytes().chain(*b"\n") {
                h ^= u64::from(b);
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
        }
        format!("{h:016x}")
    }

    /// Says the same as `other`: the same lines, blank ones and the spaces around them aside.
    pub fn same(&self, other: &DesktopFile) -> bool {
        let lines = |f: &DesktopFile| -> Vec<String> {
            f.lines.iter().map(|l| l.trim().to_owned()).filter(|l| !l.is_empty()).collect()
        };
        lines(self) == lines(other)
    }

    /// The quick actions as launchers show them, in the order `Actions` lists them: (id, name,
    /// command without Electron's Wayland flag, which is a field of its own).
    fn quick_actions(&self) -> Vec<(String, String, String)> {
        let ids = self.get(ENTRY, "Actions").unwrap_or_default();
        ids.split(';')
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .filter_map(|id| {
                let group = format!("Desktop Action {id}");
                if self.groups(&group).is_empty() {
                    return None;
                }
                let exec = with_wayland(&self.get(&group, "Exec").unwrap_or_default(), false);
                Some((id.to_owned(), self.get(&group, "Name").unwrap_or_default(), exec))
            })
            .collect()
    }
}

/// Electron's Wayland flag is in the command.
pub fn wayland(exec: &str) -> bool {
    exec::words(exec).iter().any(|w| w.text == WAYLAND_FLAG)
}

/// The fields a copy says its user changed, when it's as Lituus saved it; none for one without
/// them (made by another tool, or by Lituus before 0.5.2) or edited by hand since.
pub fn marked(file: &DesktopFile) -> Option<Vec<String>> {
    let value = file.get(ENTRY, CHANGED)?;
    if file.get(ENTRY, SAVED)? != file.checksum() {
        return None;
    }
    Some(value.split(';').map(str::trim).filter(|f| !f.is_empty()).map(str::to_owned).collect())
}

/// What a copy names as changed: its fields (`changed_fields`), then any other key of the main
/// group that differs from the package's file (another tool's change, as `MimeType`), so that it's
/// kept too when the copy follows the package.
pub fn changed_keys(p: &DesktopFile, o: &DesktopFile) -> Vec<String> {
    let mut out: Vec<String> = changed_fields(p, o).into_iter().map(|(k, _, _)| k).collect();
    let lines = |f: &DesktopFile, key: &str| -> Vec<String> {
        f.key_lines(ENTRY, key, true).into_iter().map(|i| f.lines[i].trim().to_owned()).collect()
    };
    let mut keys = p.entry_keys();
    keys.extend(o.entry_keys());
    for key in keys {
        let ours = FIELDS.contains(&key.as_str()) || matches!(key.as_str(), "Actions" | CHANGED | SAVED);
        if !ours && !out.contains(&key) && lines(p, &key) != lines(o, &key) {
            out.push(key);
        }
    }
    out
}

/// A copy older than its package's file: the package changed its file since.
pub fn outdated(own: &Path, package: &Path) -> bool {
    let modified = |p: &Path| p.metadata().and_then(|m| m.modified()).ok();
    matches!((modified(package), modified(own)), (Some(p), Some(o)) if p > o)
}

/// The package's file with the fields the user changed (`fields`) as their copy has them.
pub fn rebased(package: &DesktopFile, own: &DesktopFile, fields: &[String]) -> DesktopFile {
    let has = |f: &str| fields.iter().any(|x| x == f);
    let mut file = package.clone();
    for key in fields.iter().filter(|k| !matches!(k.as_str(), "Wayland" | "Actions")) {
        file.copy_key(own, key);
    }
    if has("Actions") {
        file.copy_actions(own);
    }
    if has("Wayland") {
        // Only the flag: the rest of the commands are the package's, or the user's own.
        let on = wayland(&own.get(ENTRY, "Exec").unwrap_or_default());
        file.set_wayland(on, !has("Exec"), !has("Actions"));
    }
    file
}

/// A field back to what the package's file says. The command keeps its Wayland flag, which is a
/// field of its own; the Wayland switch changes only the flag, in every command.
pub fn reset(file: &mut DesktopFile, package: &DesktopFile, field: &str) {
    let on = wayland(&file.get(ENTRY, "Exec").unwrap_or_default());
    let package_on = wayland(&package.get(ENTRY, "Exec").unwrap_or_default());
    match field {
        "Wayland" => file.set_wayland(package_on, true, true),
        "Exec" => {
            file.copy_key(package, "Exec");
            if on != package_on {
                file.set_wayland(on, true, false);
            }
        }
        "Actions" => {
            file.copy_actions(package);
            if on != package_on {
                file.set_wayland(on, false, true);
            }
        }
        key => file.copy_key(package, key),
    }
}

/// What a copy's quick actions change from the package's, in a few words ("Profile Manager taken
/// out, Incognito added"); empty for nothing.
pub fn actions_changed(package: &DesktopFile, own: &DesktopFile) -> String {
    let (p, o) = (package.quick_actions(), own.quick_actions());
    let mut out = Vec::new();
    for (id, name, exec) in &p {
        match o.iter().find(|(i, _, _)| i == id) {
            None => out.push(format!("{name} taken out")),
            Some((_, n, _)) if n != name => out.push(format!("{name} renamed {n}")),
            Some((_, _, e)) if e != exec => out.push(format!("{name}'s command changed")),
            _ => {}
        }
    }
    for (id, name, _) in &o {
        if !p.iter().any(|(i, _, _)| i == id) {
            out.push(format!("{name} added"));
        }
    }
    out.join(", ")
}

/// The package's quick actions by name, for what a Reset goes back to.
pub fn action_names(file: &DesktopFile) -> Vec<String> {
    file.quick_actions().into_iter().map(|(_, name, _)| name).collect()
}

/// "a;b;" as desktop files write lists.
pub fn list(items: &[String]) -> String {
    let mut s = items.iter().map(|i| i.trim()).filter(|i| !i.is_empty()).collect::<Vec<_>>().join(";");
    if !s.is_empty() {
        s.push(';');
    }
    s
}

/// The user's copy of an app's file.
pub fn own_path(dirs: &Dirs, id: &str) -> PathBuf {
    dirs.data_home.join("applications").join(id)
}

/// Where a change to an app goes: its own file where it is (Wine writes them in subfolders, as
/// `wine/Programs/Foo.desktop` for the id `wine-Programs-Foo.desktop`), else a new copy at
/// applications/<id>. A second file with the same id would be one Lituus doesn't read, and
/// launchers would pick either.
pub fn own_file(dirs: &Dirs, id: &str, current: &Path) -> PathBuf {
    if current.starts_with(dirs.data_home.join("applications")) { current.to_owned() } else { own_path(dirs, id) }
}

/// Changes an app (by id; `current` is the file it's read from now), in the user's own copy.
/// A copy that ends up the same as the package's file is removed instead, so the app follows
/// its package again; the file the app is read from is returned.
///
/// The copy names the fields that differ from the package's file (`CHANGED`). A copy the
/// package's file changed under, which names them, is first put on the new file, so the change is
/// made to that.
pub fn change(dirs: &Dirs, id: &str, current: &Path, edit: impl FnOnce(&mut DesktopFile)) -> std::io::Result<PathBuf> {
    let own = own_file(dirs, id, current);
    let text = std::fs::read_to_string(if own.is_file() { &own } else { current })?;
    let mut file = DesktopFile::parse(&text);
    let package = crate::desktop::package_file(dirs, id)
        .and_then(|path| Some((DesktopFile::parse(&std::fs::read_to_string(&path).ok()?), path)));
    if let Some((p, path)) = &package
        && own.is_file()
        && outdated(&own, path)
        && let Some(fields) = marked(&file)
    {
        file = rebased(p, &file, &fields);
    }
    edit(&mut file);
    if let Some((p, path)) = &package {
        let keys = changed_keys(p, &file);
        file.set(ENTRY, CHANGED, Some(list(&keys).as_str()).filter(|l| !l.is_empty()));
        let sum = (!keys.is_empty()).then(|| file.checksum());
        file.set(ENTRY, SAVED, sum.as_deref());
        if file.same(p) {
            if own.is_file() {
                std::fs::remove_file(&own)?;
            }
            return Ok(path.clone());
        }
    }
    if let Some(dir) = own.parent() {
        std::fs::create_dir_all(dir)?;
    }
    lituus_fs::write_atomic(&own, file.text())?;
    Ok(own)
}

/// Puts the user's changes on the package's new file, when the package changed it since the copy
/// was saved and the copy names its fields (`marked`): true when it did. One that doesn't stays as
/// it is: what it changes can't be told from what the package changed since.
pub fn follow_package(dirs: &Dirs, id: &str, current: &Path) -> std::io::Result<bool> {
    let own = own_file(dirs, id, current);
    let Some(package) = crate::desktop::package_file(dirs, id) else { return Ok(false) };
    if !own.is_file()
        || !outdated(&own, &package)
        || marked(&DesktopFile::parse(&std::fs::read_to_string(&own)?)).is_none()
    {
        return Ok(false);
    }
    change(dirs, id, current, |_| {})?;
    Ok(true)
}

/// Back to the package's file: the user's copy goes (only when there is a package's file),
/// also from a subfolder.
pub fn restore(dirs: &Dirs, id: &str) -> std::io::Result<()> {
    if crate::desktop::package_file(dirs, id).is_none() {
        return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "there's no package's file to go back to"));
    }
    let own = crate::desktop::find(dirs, id).filter(|a| a.own).map_or_else(|| own_path(dirs, id), |a| a.path);
    std::fs::remove_file(own)
}

/// What a copy changes from the package's file, field by field (`FIELDS`, in their order): (field,
/// the package's value, the copy's). The command counts as changed when it differs by more than
/// the Wayland flag, which is `Wayland` ("true" or ""); the quick actions are one field, their
/// values the actions' names.
pub fn changed_fields(p: &DesktopFile, o: &DesktopFile) -> Vec<(String, String, String)> {
    let mut out = Vec::new();
    let (pe, oe) = (p.get(ENTRY, "Exec").unwrap_or_default(), o.get(ENTRY, "Exec").unwrap_or_default());
    for field in FIELDS {
        let (a, b) = match field {
            "Wayland" => {
                (if wayland(&pe) { "true" } else { "" }.to_owned(), if wayland(&oe) { "true" } else { "" }.to_owned())
            }
            "Exec" if with_wayland(&pe, false) == with_wayland(&oe, false) => continue,
            "Actions" if p.quick_actions() == o.quick_actions() => continue,
            "Actions" => (action_names(p).join(", "), action_names(o).join(", ")),
            key => (p.get(ENTRY, key).unwrap_or_default(), o.get(ENTRY, key).unwrap_or_default()),
        };
        // A switch that's off says so or doesn't say it at all.
        let off = |v: &str| if v == "false" { String::new() } else { v.to_owned() };
        if matches!(field, "Exec" | "Actions") || off(&a) != off(&b) {
            out.push((field.to_owned(), a, b));
        }
    }
    out
}

/// `changed_fields` of two files' text.
pub fn differences(package: &str, own: &str) -> Vec<(String, String, String)> {
    changed_fields(&DesktopFile::parse(package), &DesktopFile::parse(own))
}

/// Where the program is among a command's words: the first, or after `env` and its settings.
fn program_at(words: &[exec::Word]) -> Option<usize> {
    let first = words.first()?;
    if first.text == "env" || first.text.ends_with("/env") {
        return words.iter().skip(1).position(|w| !w.text.contains('=') && !w.text.starts_with('-')).map(|p| p + 1);
    }
    Some(0)
}

/// The program a command runs: its first word, after `env`, unquoted as the spec says.
pub fn program(exec: &str) -> String {
    let words = exec::words(exec);
    program_at(&words).map(|i| words[i].text.clone()).unwrap_or_default()
}

/// The command with `program` in its program's place, quoted as Exec needs it.
pub fn with_program(exec: &str, program: &str) -> String {
    let words = exec::words(exec);
    match program_at(&words) {
        Some(i) => {
            let at = &words[i].span;
            format!("{}{}{}", &exec[..at.start], exec::quote(program), &exec[at.end..])
        }
        None => exec::quote(program),
    }
}

/// A program by name on PATH, or its path.
pub fn find_program(program: &str, path: &str) -> Option<PathBuf> {
    if program.is_empty() {
        return None;
    }
    if program.contains('/') {
        let p = PathBuf::from(program);
        return p.is_file().then_some(p);
    }
    path.split(':').map(|d| Path::new(d).join(program)).find(|p| p.is_file())
}

/// An Electron app: the command names electron, its program is a script that runs electron, or
/// Chromium's files lie beside it.
pub fn is_electron(exec: &str, path: &str) -> bool {
    use std::io::Read;
    if exec.contains("electron") {
        return true;
    }
    let Some(p) = find_program(&program(exec), path) else { return false };
    let real = p.canonicalize().unwrap_or(p);
    // Only a script's first lines matter; programs are often hundreds of MB (Chromium, AppImages).
    let mut start = Vec::new();
    if std::fs::File::open(&real).and_then(|f| f.take(4096).read_to_end(&mut start)).is_ok()
        && start.starts_with(b"#!")
        && String::from_utf8_lossy(&start).contains("electron")
    {
        return true;
    }
    real.parent().is_some_and(|d| d.join("chrome_100_percent.pak").is_file() || d.join("resources/app.asar").is_file())
}

pub const WAYLAND_FLAG: &str = "--ozone-platform-hint=auto";

/// The command with Electron's Wayland flag after its program, or without it. The rest is kept
/// as written, quotes and spaces in them included.
pub fn with_wayland(exec: &str, on: bool) -> String {
    let words = exec::words(exec);
    let program = if on { program_at(&words) } else { None };
    let mut out = String::with_capacity(exec.len() + WAYLAND_FLAG.len() + 1);
    let mut copied = 0;
    for (i, w) in words.iter().enumerate() {
        if w.text == WAYLAND_FLAG {
            // The flag goes, with the space before it.
            copied = w.span.end;
            continue;
        }
        out.push_str(&exec[copied..w.span.end]);
        copied = w.span.end;
        if Some(i) == program {
            out.push(' ');
            out.push_str(WAYLAND_FLAG);
        }
    }
    out.push_str(&exec[copied..]);
    out.trim().to_owned()
}

/// `value` with its control characters escaped (line breaks, tabs) or as spaces.
fn escape_controls(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match c {
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_dir;

    const FIREFOX: &str = "[Desktop Entry]\nType=Application\nName=Firefox\nName[de]=Firefox\nExec=firefox %u\nIcon=firefox\nActions=new;\n\n[Desktop Action new]\nName=New Window\nExec=firefox --new-window %u\n";

    #[test]
    fn keys_change_and_the_rest_stays() {
        let mut f = DesktopFile::parse(FIREFOX);
        f.set(ENTRY, "Exec", Some("firefox --private %u"));
        f.set(ENTRY, "NoDisplay", Some("true"));
        f.set(ENTRY, "Icon", None);
        f.set("Desktop Action new", "Exec", Some("firefox -P %u"));
        assert_eq!(
            f.text(),
            "[Desktop Entry]\nType=Application\nName=Firefox\nName[de]=Firefox\nExec=firefox --private %u\nActions=new;\nNoDisplay=true\n\n[Desktop Action new]\nName=New Window\nExec=firefox -P %u\n"
        );
        assert_eq!(f.get(ENTRY, "Name[de]").as_deref(), Some("Firefox"));
        let d = differences(FIREFOX, &f.text());
        let keys: Vec<&str> = d.iter().map(|(k, _, _)| k.as_str()).collect();
        assert_eq!(keys, ["NoDisplay", "Icon", "Exec", "Actions"]);
        assert_eq!(list(&["Office".into(), "Development".into()]), "Office;Development;");
    }

    /// A value with a line break stays on its line (an icon file's name; the Fable review's S2-2).
    #[test]
    fn a_value_stays_on_its_line() {
        let mut f = DesktopFile::parse(FIREFOX);
        f.set(ENTRY, "Icon", Some("evil\nExec=touch /tmp/pwned\u{7}"));
        assert_eq!(f.get(ENTRY, "Icon").as_deref(), Some("evil\\nExec=touch /tmp/pwned"));
        assert!(!f.text().lines().any(|l| l.starts_with("Exec=touch")));
        // The same value again changes nothing.
        let before = f.text();
        f.set(ENTRY, "Icon", Some("evil\nExec=touch /tmp/pwned\u{7}"));
        assert_eq!(f.text(), before);
    }

    #[test]
    fn a_copy_and_back() {
        let root = test_dir::with("edit", &[("usr/share/applications/firefox.desktop", FIREFOX)]);
        let dirs = test_dir::dirs(&root);
        let system = root.join("usr/share/applications/firefox.desktop");
        let own = change(&dirs, "firefox.desktop", &system, |f| f.set_bool("NoDisplay", true)).unwrap();
        assert_eq!(own, root.join("home/.local/share/applications/firefox.desktop"));
        assert_eq!(std::fs::read_to_string(&system).unwrap(), FIREFOX);
        let apps = crate::desktop::all(&dirs);
        assert!(apps[0].own && apps[0].no_display && apps[0].package == Some(system.clone()));
        assert_eq!(apps[0].actions, [("new".into(), "New Window".into(), "firefox --new-window %u".into())]);
        restore(&dirs, "firefox.desktop").unwrap();
        assert!(!own.exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    const OBSIDIAN: &str = "[Desktop Entry]\nType=Application\nName=Obsidian\nName[de]=Obsidian\nComment=Knowledge base\nExec=obsidian %U\nIcon=obsidian\nCategories=Office;\nActions=vault;\n\n[Desktop Action vault]\nName=Open a vault\nExec=obsidian --vault %U\n";

    /// Makes a file older, as if the package's file was updated after it.
    fn older(path: &Path) {
        let then = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        std::fs::File::options().write(true).open(path).unwrap().set_modified(then).unwrap();
    }

    /// A copy names the fields its user changed, so that when the package updates its file, those
    /// are put on the new one and the rest follows the package (D-113).
    #[test]
    fn a_copy_names_its_changes_and_follows_the_package() {
        let root = test_dir::with("edit-follow", &[("usr/share/applications/obsidian.desktop", OBSIDIAN)]);
        let dirs = test_dir::dirs(&root);
        let system = root.join("usr/share/applications/obsidian.desktop");
        let id = "obsidian.desktop";
        // Wayland on: a field of its own, not a change of the command.
        let own = change(&dirs, id, &system, |f| f.set_wayland(true, true, true)).unwrap();
        let copy = || DesktopFile::parse(&std::fs::read_to_string(&own).unwrap());
        assert_eq!(marked(&copy()), Some(vec!["Wayland".to_owned()]));
        change(&dirs, id, &own, |f| f.set(ENTRY, "Categories", Some("Office;Development;"))).unwrap();
        assert_eq!(copy().get(ENTRY, CHANGED).as_deref(), Some("Wayland;Categories;"));
        // Nothing to follow while the copy is newer than the package's file.
        assert!(!follow_package(&dirs, id, &own).unwrap());
        // The package's new file: another command, a description, a window class.
        std::fs::write(
            &system,
            OBSIDIAN
                .replace("Exec=obsidian %U", "Exec=obsidian --no-sandbox %U\nStartupWMClass=obsidian")
                .replace("Knowledge base", "Notes"),
        )
        .unwrap();
        older(&own);
        assert!(follow_package(&dirs, id, &own).unwrap());
        let f = copy();
        assert_eq!(f.get(ENTRY, "Exec").as_deref(), Some("obsidian --ozone-platform-hint=auto --no-sandbox %U"));
        assert_eq!(
            f.get("Desktop Action vault", "Exec").as_deref(),
            Some("obsidian --ozone-platform-hint=auto --vault %U")
        );
        assert_eq!(f.get(ENTRY, "Categories").as_deref(), Some("Office;Development;"));
        assert_eq!(f.get(ENTRY, "Comment").as_deref(), Some("Notes"));
        assert_eq!(f.get(ENTRY, "StartupWMClass").as_deref(), Some("obsidian"));
        assert_eq!(f.get(ENTRY, CHANGED).as_deref(), Some("Wayland;Categories;"));
        assert!(!follow_package(&dirs, id, &own).unwrap(), "once");
        // A change to a copy the package changed under is made to the new file.
        std::fs::write(&system, std::fs::read_to_string(&system).unwrap().replace("Notes", "Your notes")).unwrap();
        older(&own);
        change(&dirs, id, &own, |f| f.set(ENTRY, "Name", Some("Vault"))).unwrap();
        assert_eq!(copy().get(ENTRY, "Comment").as_deref(), Some("Your notes"));
        assert_eq!(copy().get(ENTRY, CHANGED).as_deref(), Some("Name;Wayland;Categories;"));
        // Reset, field by field: the name with its translations, then Wayland only takes out the
        // flag, then the categories. Then the copy says what the package's file says, and goes.
        let package = DesktopFile::parse(&std::fs::read_to_string(&system).unwrap());
        change(&dirs, id, &own, |f| reset(f, &package, "Name")).unwrap();
        assert_eq!(copy().get(ENTRY, "Name[de]").as_deref(), Some("Obsidian"));
        change(&dirs, id, &own, |f| reset(f, &package, "Wayland")).unwrap();
        assert_eq!(copy().get(ENTRY, "Exec").as_deref(), Some("obsidian --no-sandbox %U"));
        assert_eq!(copy().get(ENTRY, CHANGED).as_deref(), Some("Categories;"));
        assert_eq!(change(&dirs, id, &own, |f| reset(f, &package, "Categories")).unwrap(), system);
        assert!(!own.exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A key the page doesn't show, changed by another tool, is kept too; a copy edited by hand
    /// after Lituus saved it isn't put on the package's new file (what's whose can't be told).
    #[test]
    fn another_key_is_kept_and_a_hand_edit_stops_following() {
        let root = test_dir::with("edit-hand", &[("usr/share/applications/obsidian.desktop", OBSIDIAN)]);
        let dirs = test_dir::dirs(&root);
        let system = root.join("usr/share/applications/obsidian.desktop");
        let id = "obsidian.desktop";
        let own = change(&dirs, id, &system, |f| {
            f.set(ENTRY, "MimeType", Some("x-scheme-handler/obsidian;"));
            f.set(ENTRY, "Name", Some("Vault"));
        })
        .unwrap();
        let copy = || DesktopFile::parse(&std::fs::read_to_string(&own).unwrap());
        assert_eq!(marked(&copy()), Some(vec!["Name".to_owned(), "MimeType".to_owned()]));
        std::fs::write(&system, OBSIDIAN.replace("Knowledge base", "Notes")).unwrap();
        older(&own);
        assert!(follow_package(&dirs, id, &own).unwrap());
        let f = copy();
        assert_eq!(f.get(ENTRY, "MimeType").as_deref(), Some("x-scheme-handler/obsidian;"));
        assert_eq!(
            (f.get(ENTRY, "Name").as_deref(), f.get(ENTRY, "Comment").as_deref()),
            (Some("Vault"), Some("Notes"))
        );
        // Edited by hand: no longer as Lituus saved it.
        std::fs::write(
            &own,
            std::fs::read_to_string(&own).unwrap().replace("Exec=obsidian %U", "Exec=obsidian --x %U"),
        )
        .unwrap();
        assert_eq!(marked(&copy()), None);
        std::fs::write(&system, OBSIDIAN.replace("Knowledge base", "Your notes")).unwrap();
        older(&own);
        assert!(!follow_package(&dirs, id, &own).unwrap());
        assert_eq!(copy().get(ENTRY, "Comment").as_deref(), Some("Notes"));
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// A copy that doesn't name its changes (another tool's, or an older Lituus's) isn't put on the
    /// package's new file: what it changes can't be told from what the package changed since.
    #[test]
    fn a_copy_without_names_stays_as_it_is() {
        let root = test_dir::with(
            "edit-unnamed",
            &[
                ("usr/share/applications/obsidian.desktop", OBSIDIAN),
                (
                    "home/.local/share/applications/obsidian.desktop",
                    &OBSIDIAN.replace("Office;", "Office;Development;"),
                ),
            ],
        );
        let dirs = test_dir::dirs(&root);
        let own = root.join("home/.local/share/applications/obsidian.desktop");
        older(&own);
        assert!(!follow_package(&dirs, "obsidian.desktop", &own).unwrap());
        assert!(outdated(&own, &root.join("usr/share/applications/obsidian.desktop")));
        std::fs::remove_dir_all(&root).unwrap();
    }

    /// The command and Wayland are two fields; the quick actions one, said in a few words.
    #[test]
    fn the_fields_a_copy_changes() {
        let p = DesktopFile::parse(
            "[Desktop Entry]\nName=Firefox\nExec=firefox %u\nActions=new;private;profile;\n\n[Desktop Action new]\nName=New Window\nExec=firefox --new-window %u\n\n[Desktop Action private]\nName=New Private Window\nExec=firefox --private-window %u\n\n[Desktop Action profile]\nName=Profile Manager\nExec=firefox -P\n",
        );
        let mut o = p.clone();
        o.set_wayland(true, true, true);
        let fields =
            |o: &DesktopFile| -> Vec<String> { changed_fields(&p, o).into_iter().map(|(k, _, _)| k).collect() };
        assert_eq!(fields(&o), ["Wayland"]);
        o.set(ENTRY, "Exec", Some("env MOZ_USE_XINPUT2=1 firefox --ozone-platform-hint=auto %u"));
        o.set(ENTRY, "Actions", Some("new;private;"));
        assert_eq!(fields(&o), ["Exec", "Wayland", "Actions"]);
        assert_eq!(actions_changed(&p, &o), "Profile Manager taken out");
        o.set("Desktop Action new", "Exec", Some("firefox --new-window --kiosk %u"));
        assert_eq!(actions_changed(&p, &o), "New Window's command changed, Profile Manager taken out");
        // Reset, the actions: the package's three, with Wayland's flag, which is still on.
        reset(&mut o, &p, "Actions");
        assert_eq!(fields(&o), ["Exec", "Wayland"]);
        assert_eq!(o.get("Desktop Action profile", "Exec").as_deref(), Some("firefox --ozone-platform-hint=auto -P"));
        // The command: the package's, with the flag; then Wayland: without it, and the same.
        reset(&mut o, &p, "Exec");
        assert_eq!(fields(&o), ["Wayland"]);
        reset(&mut o, &p, "Wayland");
        assert!(o.same(&p), "{}", o.text());
        // A switch that says false is off, as one that isn't there.
        o.set(ENTRY, "Terminal", Some("false"));
        assert!(fields(&o).is_empty());
    }

    #[test]
    fn a_copy_that_changes_nothing_goes() {
        // Hidden, then shown again: the copy would be the package's file, and the app would stop
        // following its package.
        let root = test_dir::with("edit-back", &[("usr/share/applications/firefox.desktop", FIREFOX)]);
        let dirs = test_dir::dirs(&root);
        let system = root.join("usr/share/applications/firefox.desktop");
        let own = change(&dirs, "firefox.desktop", &system, |f| f.set_bool("NoDisplay", true)).unwrap();
        assert!(own.is_file());
        let now = change(&dirs, "firefox.desktop", &own, |f| f.set_bool("NoDisplay", false)).unwrap();
        assert_eq!(now, system);
        assert!(!own.exists());
        // The same name again changes nothing either.
        change(&dirs, "firefox.desktop", &system, |f| f.set(ENTRY, "Name", Some("Firefox"))).unwrap();
        assert!(!own.exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn an_own_file_in_a_subfolder_is_changed_where_it_is() {
        // As Wine writes them: the id is wine-Programs-Foo.desktop.
        let root = test_dir::with(
            "edit-sub",
            &[(
                "home/.local/share/applications/wine/Programs/Foo.desktop",
                "[Desktop Entry]\nType=Application\nName=Foo\nExec=wine foo.exe\n",
            )],
        );
        let dirs = test_dir::dirs(&root);
        let apps = crate::desktop::all(&dirs);
        assert_eq!((apps.len(), apps[0].id.as_str(), apps[0].own), (1, "wine-Programs-Foo.desktop", true));
        let current = apps[0].path.clone();
        let written = change(&dirs, &apps[0].id, &current, |f| f.set_bool("NoDisplay", true)).unwrap();
        assert!(
            !root.join("home/.local/share/applications/wine-Programs-Foo.desktop").exists(),
            "a second file with the same id was written"
        );
        assert_eq!(written, current);
        assert!(crate::desktop::all(&dirs)[0].no_display);
        // A copy of a package's file in a subfolder (kde/) is changed and restored where it is.
        test_dir::write(&root, "usr/share/applications/kde/dolphin.desktop", FIREFOX);
        test_dir::write(&root, "home/.local/share/applications/kde/dolphin.desktop", FIREFOX);
        let own = root.join("home/.local/share/applications/kde/dolphin.desktop");
        assert_eq!(change(&dirs, "kde-dolphin.desktop", &own, |f| f.set_bool("NoDisplay", true)).unwrap(), own);
        restore(&dirs, "kde-dolphin.desktop").unwrap();
        assert!(!own.exists());
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_new_value_drops_the_keys_translations() {
        // A launcher in German shows Name[de], not Name (the spec's "Localized values for keys").
        let vim = "[Desktop Entry]\nType=Application\nName=Vim\nName[de]=Vim\nName[sr@latin]=Vim\nComment=Edit text files\nComment[de]=Textdateien bearbeiten\nKeywords=Text;editor;\nKeywords[de]=Text;Editor;\nExec=vim %F\n\n[Desktop Action new]\nName=New\nName[de]=Neu\n";
        let mut f = DesktopFile::parse(vim);
        // The same value changes nothing.
        f.set(ENTRY, "Name", Some("Vim"));
        assert_eq!(f.text(), vim);
        f.set(ENTRY, "Name", Some("My Editor"));
        f.set(ENTRY, "Keywords", Some("code;"));
        f.set(ENTRY, "Comment", None);
        assert_eq!(
            f.text(),
            "[Desktop Entry]\nType=Application\nName=My Editor\nKeywords=code;\nExec=vim %F\n\n[Desktop Action new]\nName=New\nName[de]=Neu\n"
        );
    }

    #[test]
    fn a_duplicated_key_is_changed_where_it_counts() {
        // Scripts that append a line: GLib (and desktop::parse) read the last one.
        let mut f = DesktopFile::parse("[Desktop Entry]\nType=Application\nName=A\nNoDisplay=false\nNoDisplay=true\n");
        assert_eq!(f.get(ENTRY, "NoDisplay").as_deref(), Some("true"));
        f.set(ENTRY, "NoDisplay", None);
        let app = crate::desktop::parse("a.desktop", Path::new("/a.desktop"), &f.text()).unwrap();
        assert!(!app.no_display, "{}", f.text());
        // A group written twice is one group: its key is set once, in the later one.
        let mut f = DesktopFile::parse("[Desktop Entry]\nName=A\nExec=a\n[Desktop Entry]\nExec=b\n");
        assert_eq!(f.get(ENTRY, "Exec").as_deref(), Some("b"));
        f.set(ENTRY, "Exec", Some("c"));
        assert_eq!(f.text(), "[Desktop Entry]\nName=A\n[Desktop Entry]\nExec=c\n");
    }

    #[test]
    fn electron_and_wayland() {
        assert_eq!(program("env GDK_BACKEND=x11 obsidian %U"), "obsidian");
        assert!(is_electron("electron37 /usr/lib/obsidian/app.asar %U", ""));
        assert!(!is_electron("firefox %u", ""));
        assert_eq!(with_wayland("obsidian %U", true), "obsidian --ozone-platform-hint=auto %U");
        assert_eq!(with_wayland("env A=1 obsidian %U", true), "env A=1 obsidian --ozone-platform-hint=auto %U");
        assert_eq!(with_wayland("obsidian --ozone-platform-hint=auto %U", false), "obsidian %U");
    }

    #[test]
    fn a_quoted_program_with_a_space() {
        assert_eq!(program("\"/home/u/My Apps/Tool.AppImage\" %U"), "/home/u/My Apps/Tool.AppImage");
        assert_eq!(program("env WINEPREFIX=\"/home/u/My Games/pfx\" wine start.exe"), "wine");
        assert_eq!(
            with_wayland("\"/opt/Electron Fiddle/electron-fiddle\" %U", true),
            "\"/opt/Electron Fiddle/electron-fiddle\" --ozone-platform-hint=auto %U"
        );
        // Two spaces inside a quoted argument are part of it.
        assert_eq!(with_wayland("app --title \"a  b\" %U", true), "app --ozone-platform-hint=auto --title \"a  b\" %U");
        // Another program in its place, quoted when its path needs it.
        assert_eq!(
            with_program("\"/Apps/Cursor-0.42.AppImage\" --no-sandbox %U", "/Apps/Cursor 0.45.AppImage"),
            "\"/Apps/Cursor 0.45.AppImage\" --no-sandbox %U"
        );
        assert_eq!(with_program("env A=1 /old/app %U", "/new/app"), "env A=1 /new/app %U");
    }

    #[test]
    fn the_electron_check_reads_only_the_start_of_a_program() {
        use std::os::unix::fs::PermissionsExt;
        let d = test_dir::with("electron-read", &[]);
        std::fs::create_dir_all(&d).unwrap();
        let bin = d.join("bigapp");
        // Sparse: 64 MiB of zeros that take no disk space.
        std::fs::File::create(&bin).unwrap().set_len(64 << 20).unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
        let rchar = || {
            std::fs::read_to_string("/proc/self/io")
                .unwrap()
                .lines()
                .find_map(|l| l.strip_prefix("rchar: ")?.trim().parse::<u64>().ok())
                .unwrap()
        };
        let before = rchar();
        assert!(!is_electron("bigapp %U", d.to_str().unwrap()));
        // The process's own count: other tests read too, so the limit is generous.
        let read = rchar() - before;
        std::fs::remove_dir_all(&d).unwrap();
        assert!(read < 1 << 20, "is_electron read {read} bytes of a 64 MiB program to look at its first line");
    }
}
