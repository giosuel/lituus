//! Writing the user's files safely: config.toml, displays.toml, lituus.lua, mimeapps.list and the
//! rest. `std::fs::write` empties a file before it writes the new text, so a full disk, a kill or a
//! power cut in between leaves it empty or cut short. `write_atomic` writes a temporary file next
//! to it and renames that over it: the file is the old one or the new one, never half of either.
//! And `read_or_empty` keeps "there's no file yet" apart from "the file couldn't be read", so a
//! caller that changes a file and writes it back never takes an unreadable one for an empty one.

use std::fs::{File, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

/// A file's text; a file that isn't there is empty. Any other error (permissions, not UTF-8) is
/// returned: a caller that writes the file back must stop there, not write over what it couldn't
/// read.
pub fn read_or_empty(path: &Path) -> io::Result<String> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(text),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(String::new()),
        // read_to_string's own message doesn't say which file.
        Err(e) if e.kind() == ErrorKind::InvalidData => {
            Err(io::Error::new(ErrorKind::InvalidData, format!("{} isn't UTF-8 text", path.display())))
        }
        Err(e) => Err(e),
    }
}

/// Replaces the file at `path` with `contents`, whole or not at all. The file keeps its mode; a
/// new one gets the usual 0666 less the umask. The folder must exist.
///
/// - A link (into the user's dotfiles: stow, chezmoi, home-manager) stays a link: its target is
///   replaced. A target in a folder that can't be written (the Nix store) is an error, and the
///   link stays as it is.
/// - A file that can't be written (`chmod 444`) is an error, as `std::fs::write` would give: a
///   rename would otherwise go past it.
/// - The temporary file is in the same folder (a rename is atomic only within one file system),
///   under a name of its own for each write, so writers on other threads never share one. It is
///   removed again on any error.
/// - The text is on the disk before the rename, and the rename before this returns (fsync of
///   the file, then of the folder): otherwise a power cut can leave the new name on an empty file.
pub fn write_atomic(path: &Path, contents: impl AsRef<[u8]>) -> io::Result<()> {
    write(path, contents.as_ref(), None)
}

/// A name for a copy of `path` kept before it's written over, that no file (or link) has yet:
/// `<name>.bak`, else `<name>.bak.1`, `.bak.2`, …: an earlier copy is never written over.
pub fn backup_name(path: &Path) -> PathBuf {
    (0u32..)
        .map(|n| {
            let mut name = path.file_name().unwrap_or_default().to_os_string();
            name.push(if n == 0 { ".bak".to_owned() } else { format!(".bak.{n}") });
            path.with_file_name(name)
        })
        .find(|p| p.symlink_metadata().is_err())
        .expect("a free name")
}

/// Keeps a copy of `path` before it's written over, under `backup_name`, and gives where. The
/// copy is a new file (never over one that came since the name was chosen, nor through a link),
/// has the file's mode, and is on the disk before this returns: the write that follows replaces
/// the only other copy, and a power cut after it must not leave an empty one.
pub fn back_up(path: &Path) -> io::Result<PathBuf> {
    let mut from = File::open(path)?;
    let mode = from.metadata()?.permissions().mode() & 0o7777;
    for _ in 0..100 {
        let backup = backup_name(path);
        let mut to = match OpenOptions::new().write(true).create_new(true).mode(mode).open(&backup) {
            Ok(file) => file,
            // Taken since the name was chosen: the next one.
            Err(e) if e.kind() == ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        };
        if let Err(e) = io::copy(&mut from, &mut to).and_then(|_| to.sync_all()) {
            let _ = std::fs::remove_file(&backup);
            return Err(e);
        }
        if let Some(dir) = backup.parent()
            && let Ok(d) = File::open(dir)
        {
            let _ = d.sync_all();
        }
        return Ok(backup);
    }
    Err(io::Error::from(ErrorKind::AlreadyExists))
}

/// Whose a file Lituus writes whole (hypridle.conf, hyprsunset.conf) or partly (hyprpaper.conf)
/// is, before it writes it: one answer for all of them, so that no file is taken for Lituus's, and
/// written over without a copy, by one rule here and another there.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Owner {
    /// No file, or nothing in it but blanks: there's nothing to keep.
    #[default]
    Missing,
    /// It has Lituus's mark: Lituus may write it.
    Ours,
    /// Someone else's (the user's, the dotfiles'): kept with `back_up` before Lituus writes it. A
    /// file that can't be read, or isn't UTF-8 text, is someone else's too.
    Theirs,
}

/// Whose the file at `path` is; `mark` is the start of the line Lituus puts in it (`marked`).
pub fn owner(path: &Path, mark: &str) -> Owner {
    owner_of(&std::fs::read(path), mark)
}

/// `owner` for a read already made (a caller that also parses the bytes).
pub fn owner_of(read: &io::Result<Vec<u8>>, mark: &str) -> Owner {
    match read {
        Err(e) if e.kind() == ErrorKind::NotFound => Owner::Missing,
        Err(_) => Owner::Theirs,
        Ok(bytes) => match std::str::from_utf8(bytes) {
            Err(_) => Owner::Theirs,
            Ok(text) if text.trim().is_empty() => Owner::Missing,
            Ok(text) if marked(text, mark) => Owner::Ours,
            Ok(_) => Owner::Theirs,
        },
    }
}

/// A line of `text` starts with `mark`: Lituus wrote it. A start, not the whole line, so that the
/// rest of the line can change from one version to the next and the files of earlier versions
/// still count; any line, not only the first, because the user may put their own lines above it
/// in a file that's partly theirs (hyprpaper.conf). A `\r` at the end of a line doesn't matter.
pub fn marked(text: &str, mark: &str) -> bool {
    text.lines().any(|line| line.starts_with(mark))
}

/// `write_atomic` for a file only the user may read (private keys, certificates): mode 0600,
/// whatever the file had before. Its folder is made too, only the user's (0700), if it isn't there.
pub fn write_private(path: &Path, contents: impl AsRef<[u8]>) -> io::Result<()> {
    if let Some(dir) = path.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    }
    write(path, contents.as_ref(), Some(0o600))
}

fn write(path: &Path, contents: &[u8], mode: Option<u32>) -> io::Result<()> {
    let target = resolve(path)?;
    let name = target
        .file_name()
        .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, format!("{} isn't a file name", path.display())))?;
    let dir = match target.parent() {
        Some(d) if !d.as_os_str().is_empty() => d.to_owned(),
        _ => PathBuf::from("."),
    };
    let old_mode = match std::fs::metadata(&target) {
        Ok(meta) => {
            if meta.is_file() {
                // Fails as std::fs::write would on a file the user made read-only; it changes nothing.
                OpenOptions::new().write(true).open(&target)?;
            }
            Some(meta.permissions().mode() & 0o7777)
        }
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };
    let (tmp, mut file) = temp_file(&dir, &name.to_string_lossy(), mode.is_some())?;
    let written = (|| {
        // Only when it differs: usually it doesn't (0644, or 0600 for a private one), and the
        // document portal's files (an export from the Flatpak) may not take a chmod.
        if let Some(mode) = mode.or(old_mode)
            && file.metadata()?.permissions().mode() & 0o7777 != mode
        {
            file.set_permissions(Permissions::from_mode(mode))?;
        }
        file.write_all(contents)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, &target)
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    // The file is in place already; a file system that can't sync a folder (some FUSE ones)
    // isn't a reason to report a failure.
    if let Ok(d) = File::open(&dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

/// The file a path names, following links (relative ones from the link's folder). A path that
/// isn't there, or a link to nothing yet, names itself or the link's target.
fn resolve(path: &Path) -> io::Result<PathBuf> {
    let mut path = path.to_owned();
    // As the kernel's limit on links in a row (ELOOP).
    for _ in 0..40 {
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.file_type().is_symlink() => {
                let link = std::fs::read_link(&path)?;
                path = path.parent().map_or_else(|| link.clone(), |dir| dir.join(&link));
            }
            Ok(_) => return Ok(path),
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(path),
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(ErrorKind::InvalidInput, format!("{}: too many links in a row", path.display())))
}

/// A new, empty temporary file in `dir`: `.<name>.<pid>-<n>.tmp`, made only if no file has that
/// name. A private one is 0600 from the start.
fn temp_file(dir: &Path, name: &str, private: bool) -> io::Result<(PathBuf, File)> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut last = None;
    for _ in 0..100 {
        let n = COUNTER.fetch_add(1, Ordering::Relaxed);
        let tmp = dir.join(format!(".{name}.{}-{n}.tmp", std::process::id()));
        match OpenOptions::new().write(true).create_new(true).mode(if private { 0o600 } else { 0o666 }).open(&tmp) {
            Ok(file) => return Ok((tmp, file)),
            // Left over from an earlier process with the same pid.
            Err(e) if e.kind() == ErrorKind::AlreadyExists => last = Some(e),
            Err(e) => return Err(e),
        }
    }
    Err(last.unwrap_or_else(|| io::Error::from(ErrorKind::AlreadyExists)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lituus-fs-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    /// What's in the folder besides `keep`: temporary files left behind.
    fn others(d: &Path, keep: &[&str]) -> Vec<String> {
        std::fs::read_dir(d)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .filter(|n| !keep.contains(&n.as_str()))
            .collect()
    }

    #[test]
    fn writes_a_new_file_and_replaces_an_old_one() {
        let d = dir("plain");
        let path = d.join("config.toml");
        write_atomic(&path, "a = 1\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "a = 1\n");
        write_atomic(&path, "b = 2\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "b = 2\n");
        assert_eq!(others(&d, &["config.toml"]), Vec::<String>::new());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_link_stays_a_link() {
        let d = dir("link");
        let dotfiles = dir("link-dotfiles");
        std::fs::write(dotfiles.join("lituus.lua"), "old\n").unwrap();
        std::os::unix::fs::symlink(dotfiles.join("lituus.lua"), d.join("lituus.lua")).unwrap();
        // And a relative link, to that link.
        std::os::unix::fs::symlink("lituus.lua", d.join("again.lua")).unwrap();
        write_atomic(&d.join("again.lua"), "new\n").unwrap();
        assert!(std::fs::symlink_metadata(d.join("lituus.lua")).unwrap().file_type().is_symlink());
        assert!(std::fs::symlink_metadata(d.join("again.lua")).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(dotfiles.join("lituus.lua")).unwrap(), "new\n");
        // The temporary file was next to the target, and is gone.
        assert_eq!(others(&dotfiles, &["lituus.lua"]), Vec::<String>::new());
        // A link to a file that isn't there yet makes it there.
        std::os::unix::fs::symlink(dotfiles.join("new.toml"), d.join("new.toml")).unwrap();
        write_atomic(&d.join("new.toml"), "x = 1\n").unwrap();
        assert!(std::fs::symlink_metadata(d.join("new.toml")).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(dotfiles.join("new.toml")).unwrap(), "x = 1\n");
        std::fs::remove_dir_all(&d).unwrap();
        std::fs::remove_dir_all(&dotfiles).unwrap();
    }

    #[test]
    fn the_file_keeps_its_mode() {
        let d = dir("mode");
        let path = d.join("config.toml");
        std::fs::write(&path, "old\n").unwrap();
        std::fs::set_permissions(&path, Permissions::from_mode(0o600)).unwrap();
        write_atomic(&path, "new\n").unwrap();
        assert_eq!(mode(&path), 0o600);
        std::fs::set_permissions(&path, Permissions::from_mode(0o640)).unwrap();
        write_atomic(&path, "newer\n").unwrap();
        assert_eq!(mode(&path), 0o640);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_private_file_is_private_even_when_it_was_there() {
        let d = dir("private");
        let path = d.join("wg0.conf");
        std::fs::write(&path, "old").unwrap();
        std::fs::set_permissions(&path, Permissions::from_mode(0o644)).unwrap();
        write_private(&path, "PrivateKey = x").unwrap();
        assert_eq!(mode(&path), 0o600);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "PrivateKey = x");
        // A new folder for it is the user's only.
        let key = d.join("certificates/office/ca.pem");
        write_private(&key, "key").unwrap();
        assert_eq!((mode(&key), mode(&d.join("certificates/office"))), (0o600, 0o700));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn nothing_is_left_behind_after_an_error() {
        let d = dir("error");
        // A rename can't put a file over a folder.
        std::fs::create_dir(d.join("taken")).unwrap();
        assert!(write_atomic(&d.join("taken"), "x").is_err());
        assert_eq!(others(&d, &["taken"]), Vec::<String>::new());
        // No folder: nothing made.
        assert!(write_atomic(&d.join("missing/config.toml"), "x").is_err());
        assert_eq!(others(&d, &["taken"]), Vec::<String>::new());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_read_only_file_isnt_replaced() {
        let d = dir("read-only");
        let path = d.join("mimeapps.list");
        std::fs::write(&path, "mine\n").unwrap();
        std::fs::set_permissions(&path, Permissions::from_mode(0o444)).unwrap();
        // Root may write to it anyway.
        if OpenOptions::new().write(true).open(&path).is_ok() {
            return;
        }
        assert_eq!(write_atomic(&path, "x").unwrap_err().kind(), ErrorKind::PermissionDenied);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "mine\n");
        assert_eq!(others(&d, &["mimeapps.list"]), Vec::<String>::new());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn writers_on_other_threads_dont_get_in_each_others_way() {
        let d = dir("threads");
        let path = d.join("lituus.lua");
        let threads: Vec<_> = (0..8)
            .map(|t| {
                let path = path.clone();
                std::thread::spawn(move || {
                    (0..50).map(|i| write_atomic(&path, format!("{t} {i}\n"))).collect::<Vec<_>>()
                })
            })
            .collect();
        for t in threads {
            for result in t.join().unwrap() {
                result.unwrap();
            }
        }
        assert!(std::fs::read_to_string(&path).unwrap().ends_with(" 49\n"));
        assert_eq!(others(&d, &["lituus.lua"]), Vec::<String>::new());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_backup_name_is_one_no_file_has() {
        let d = dir("backup");
        let conf = d.join("hypridle.conf");
        assert_eq!(backup_name(&conf), d.join("hypridle.conf.bak"));
        std::fs::write(d.join("hypridle.conf.bak"), "").unwrap();
        std::os::unix::fs::symlink(d.join("nowhere"), d.join("hypridle.conf.bak.1")).unwrap();
        assert_eq!(backup_name(&conf), d.join("hypridle.conf.bak.2"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_copy_is_a_new_file_with_the_files_mode() {
        let d = dir("back-up");
        let conf = d.join("hypridle.conf");
        std::fs::write(&conf, "mine\n").unwrap();
        std::fs::set_permissions(&conf, Permissions::from_mode(0o600)).unwrap();
        // A link to nothing under the first name: the copy doesn't go through it.
        std::os::unix::fs::symlink(d.join("elsewhere"), d.join("hypridle.conf.bak")).unwrap();
        let backup = back_up(&conf).unwrap();
        assert_eq!(backup, d.join("hypridle.conf.bak.1"));
        assert_eq!((std::fs::read_to_string(&backup).unwrap().as_str(), mode(&backup)), ("mine\n", 0o600));
        assert!(!d.join("elsewhere").exists());
        // Again: the next name, and the first copy as it was.
        std::fs::write(&conf, "changed\n").unwrap();
        assert_eq!(back_up(&conf).unwrap(), d.join("hypridle.conf.bak.2"));
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), "mine\n");
        // A link is copied as the file it names; no file, no copy.
        std::os::unix::fs::symlink(&conf, d.join("link.conf")).unwrap();
        let of_link = back_up(&d.join("link.conf")).unwrap();
        assert!(std::fs::symlink_metadata(&of_link).unwrap().is_file());
        assert_eq!(std::fs::read_to_string(&of_link).unwrap(), "changed\n");
        assert_eq!(back_up(&d.join("none.conf")).unwrap_err().kind(), ErrorKind::NotFound);
        assert!(!d.join("none.conf.bak").exists());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn whose_a_file_is() {
        let d = dir("owner");
        let mark = "# Written by Lituus (Power).";
        let file = |name: &str, bytes: &[u8]| {
            std::fs::write(d.join(name), bytes).unwrap();
            owner(&d.join(name), mark)
        };
        assert_eq!(owner(&d.join("none.conf"), mark), Owner::Missing);
        assert_eq!(file("empty.conf", b" \n\n"), Owner::Missing);
        assert_eq!(file("ours.conf", format!("{mark} An older line.\n\ngeneral {{\n}}\n").as_bytes()), Owner::Ours);
        // Line ends of Windows, and a line of the user's above the mark.
        assert_eq!(file("crlf.conf", format!("# mine\r\n{mark}\r\n").as_bytes()), Owner::Ours);
        assert_eq!(file("theirs.conf", b"general {\n    lock_cmd = hyprlock\n}\n"), Owner::Theirs);
        // The mark inside a line isn't a line of Lituus's.
        assert_eq!(file("quoted.conf", format!("# not {mark}\n").as_bytes()), Owner::Theirs);
        // Not UTF-8, or not readable: someone else's, never taken for none.
        assert_eq!(file("latin1.conf", &[mark.as_bytes(), b"\n# caf\xe9\n"].concat()), Owner::Theirs);
        assert_eq!(owner(&d, mark), Owner::Theirs);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn only_a_missing_file_reads_as_empty() {
        let d = dir("read");
        assert_eq!(read_or_empty(&d.join("none.toml")).unwrap(), "");
        std::fs::write(d.join("latin1.toml"), b"# caf\xe9\n").unwrap();
        let e = read_or_empty(&d.join("latin1.toml")).unwrap_err();
        assert_eq!(e.kind(), ErrorKind::InvalidData);
        assert!(e.to_string().ends_with("latin1.toml isn't UTF-8 text"), "{e}");
        // A folder where the file should be.
        assert!(read_or_empty(&d).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }
}
