//! Hyprland's sockets in `$XDG_RUNTIME_DIR/hypr/$HYPRLAND_INSTANCE_SIGNATURE/`: `.socket.sock`
//! answers one request per connection (what `hyprctl` sends), `.socket2.sock` streams events.

use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::time::Duration;

use crate::binds::LiveBind;
use crate::input::{Devices, Value, option_value};
use crate::model::{Client, Monitor, Version, Workspace};

#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Not inside a Hyprland session.
    #[error("Hyprland isn't running")]
    NotRunning,
    #[error("{0}")]
    Io(#[from] std::io::Error),
    #[error("Hyprland's answer didn't make sense: {0}")]
    Json(#[from] serde_json::Error),
    /// Hyprland said no: the text it answered.
    #[error("{0}")]
    Refused(String),
}

/// A running Hyprland.
#[derive(Clone, Debug)]
pub struct Hyprland {
    dir: PathBuf,
}

impl Hyprland {
    /// The Hyprland this session runs in.
    pub fn from_env() -> Result<Self, Error> {
        let signature =
            std::env::var_os("HYPRLAND_INSTANCE_SIGNATURE").filter(|s| !s.is_empty()).ok_or(Error::NotRunning)?;
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).ok_or(Error::NotRunning)?;
        let dir = runtime.join("hypr").join(signature);
        if !dir.join(".socket.sock").exists() {
            return Err(Error::NotRunning);
        }
        Ok(Self { dir })
    }

    /// The Hyprland whose sockets are in `dir` (for tests).
    pub fn at(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// One request, as `hyprctl` sends it ("j/monitors all"), and the whole answer.
    pub fn request(&self, request: &str) -> Result<String, Error> {
        let mut socket = UnixStream::connect(self.dir.join(".socket.sock")).map_err(|_| Error::NotRunning)?;
        socket.set_read_timeout(Some(Duration::from_secs(5)))?;
        socket.write_all(request.as_bytes())?;
        // A window title cut in the middle of a character isn't UTF-8: the answer is read all the
        // same (the Fable review's C2-8).
        let mut answer = Vec::new();
        socket.read_to_end(&mut answer)?;
        Ok(String::from_utf8_lossy(&answer).into_owned())
    }

    fn json<T: serde::de::DeserializeOwned>(&self, request: &str) -> Result<T, Error> {
        Ok(serde_json::from_str(&self.request(&format!("j/{request}"))?)?)
    }

    /// The binds Hyprland has now.
    pub fn binds(&self) -> Result<Vec<LiveBind>, Error> {
        self.json("binds")
    }

    /// All monitors, disabled ones too.
    pub fn monitors(&self) -> Result<Vec<Monitor>, Error> {
        self.json("monitors all")
    }

    /// The windows.
    pub fn clients(&self) -> Result<Vec<Client>, Error> {
        self.json("clients")
    }

    /// Moves the window `window` ("title:^(Lituus quick)$") by `dx`, `dy`: with a Lua config
    /// through `hl.dsp.window.move`, before that with `movewindowpixel`.
    pub fn move_window_by(&self, window: &str, dx: i32, dy: i32, lua: bool) -> Result<(), Error> {
        if lua {
            self.eval(&format!(
                "hl.dispatch(hl.dsp.window.move({{ x = {dx}, y = {dy}, relative = true, window = {} }}))",
                crate::binds::lua_string(window)
            ))
        } else {
            ok(self.request(&format!("dispatch movewindowpixel {dx} {dy},{window}"))?)
        }
    }

    pub fn workspaces(&self) -> Result<Vec<Workspace>, Error> {
        self.json("workspaces")
    }

    pub fn version(&self) -> Result<Version, Error> {
        self.json("version")
    }

    /// What Hyprland reports wrong in its config since it last read it (`hyprctl configerrors`),
    /// one error each: `/home/me/.config/hypr/lituus.lua:12: …`. Empty: it read it all.
    pub fn config_errors(&self) -> Result<Vec<String>, Error> {
        let lines: Vec<String> = self.json("configerrors")?;
        Ok(lines.into_iter().map(|l| l.trim().to_owned()).filter(|l| !l.is_empty()).collect())
    }

    /// The keyboards and pointers.
    pub fn devices(&self) -> Result<Devices, Error> {
        Ok(Devices::parse(&self.request("j/devices")?)?)
    }

    /// The value of a setting ("input:repeat_rate"), or `None` if Hyprland has no such setting.
    pub fn option(&self, name: &str) -> Result<Option<Value>, Error> {
        Ok(option_value(&self.request(&format!("j/getoption {name}"))?))
    }

    /// Every keyboard to its next layout, as `hyprctl switchxkblayout all next`.
    pub fn switch_layout(&self) -> Result<(), Error> {
        ok(self.request("switchxkblayout all next")?)
    }

    /// Runs Lua in Hyprland's config (0.55 and later): `hl.monitor({ … })` applies at once.
    pub fn eval(&self, lua: &str) -> Result<(), Error> {
        ok(self.request(&format!("eval {lua}"))?)
    }

    /// Starts a program as Hyprland's `exec` does, so it runs on beside Hyprland (a daemon):
    /// with a Lua config through `hl.dsp.exec_cmd`, since there `dispatch X` is `hl.dispatch(X)`
    /// and hyprlang's `dispatch exec hyprsunset` isn't Lua (Hyprland 0.57, `dispatchRequest`).
    pub fn exec(&self, command: &str, lua: bool) -> Result<(), Error> {
        if lua {
            self.eval(&format!("hl.dispatch(hl.dsp.exec_cmd({}))", crate::binds::lua_string(command)))
        } else {
            ok(self.request(&format!("dispatch exec {command}"))?)
        }
    }

    /// Sets a hyprlang keyword live (before 0.55): `keyword monitor DP-1, preferred, auto, 1`.
    pub fn keyword(&self, keyword: &str, value: &str) -> Result<(), Error> {
        ok(self.request(&format!("keyword {keyword} {value}"))?)
    }

    /// Shows a note in the corner, as `hyprctl notify` does: icon 1 info, 5 ok; colour 0 is the
    /// default.
    pub fn notify(&self, icon: i32, millis: u32, text: &str) -> Result<(), Error> {
        ok(self.request(&format!("notify {icon} {millis} 0 {text}"))?)
    }

    /// Hyprland's own process: the first line of the lock file it keeps next to its sockets
    /// (what `hyprctl instances` reads).
    pub fn pid(&self) -> Option<u32> {
        std::fs::read_to_string(self.dir.join("hyprland.lock")).ok()?.lines().next()?.trim().parse().ok()
    }

    /// A variable as Hyprland was started with it. Hyprland runs every `exec` and bind in its own
    /// environment, not in the one of the program that wrote the line: a `PATH` set in a shell's
    /// rc file is in a terminal's Lituus and not in Hyprland started by a display manager. None
    /// when it can't be told. An `env = …` line in the config changes what Hyprland hands on
    /// without showing here, so the answer is what Hyprland has at least.
    pub fn started_with(&self, name: &str) -> Option<std::ffi::OsString> {
        let environ = std::fs::read(format!("/proc/{}/environ", self.pid()?)).ok()?;
        env_var(&environ, name)
    }

    /// Calls `event(name, data)` for each event ("monitoradded", "DP-1") until it returns false
    /// or Hyprland goes away.
    pub fn events(&self, mut event: impl FnMut(&str, &str) -> bool) -> Result<(), Error> {
        let socket = UnixStream::connect(self.dir.join(".socket2.sock")).map_err(|_| Error::NotRunning)?;
        let mut reader = BufReader::new(socket);
        let mut raw = Vec::new();
        loop {
            raw.clear();
            if reader.read_until(b'\n', &mut raw)? == 0 {
                return Ok(());
            }
            // One title that isn't UTF-8 (an XWayland app's, or one cut in the middle of a
            // character) no longer ends the stream (C2-8).
            let line = String::from_utf8_lossy(&raw);
            let line = line.trim_end_matches('\n');
            let (name, data) = line.split_once(">>").unwrap_or((line, ""));
            if !event(name, data) {
                return Ok(());
            }
        }
    }
}

/// One variable from a process's environment as `/proc/<pid>/environ` has it: `NAME=value`
/// entries, each ended by a NUL.
fn env_var(environ: &[u8], name: &str) -> Option<std::ffi::OsString> {
    use std::os::unix::ffi::OsStringExt;
    environ.split(|&b| b == 0).find_map(|entry| {
        let value = entry.strip_prefix(name.as_bytes())?.strip_prefix(b"=")?;
        Some(std::ffi::OsString::from_vec(value.to_vec()))
    })
}

fn ok(answer: String) -> Result<(), Error> {
    if answer.trim() == "ok" { Ok(()) } else { Err(Error::Refused(answer.trim().to_owned())) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    /// The PATH Hyprland runs binds with is its own, read from its process (R4-4 of the third
    /// review): the one named in its lock file, not the first variable that only starts like it.
    #[test]
    fn a_variable_as_hyprland_was_started_with_it() {
        let environ = b"XPATH=/no\0PATHS=/no\0PATH=/usr/local/bin:/usr/bin\0HOME=/home/me\0EMPTY=\0";
        assert_eq!(env_var(environ, "PATH"), Some("/usr/local/bin:/usr/bin".into()));
        assert_eq!(env_var(environ, "EMPTY"), Some("".into()));
        assert_eq!(env_var(environ, "TERM"), None);

        let dir = std::env::temp_dir().join(format!("lituus-hypr-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let hypr = Hyprland::at(&dir);
        assert_eq!(hypr.pid(), None, "no lock file");
        assert_eq!(hypr.started_with("PATH"), None);
        // This test's own process stands in for Hyprland.
        std::fs::write(dir.join("hyprland.lock"), format!("{}\nwayland-1\n", std::process::id())).unwrap();
        assert_eq!(hypr.pid(), Some(std::process::id()));
        let environ = std::fs::read("/proc/self/environ").unwrap();
        assert_eq!(hypr.started_with("PATH"), env_var(&environ, "PATH"));
        assert!(hypr.started_with("PATH").is_some());
        std::fs::write(dir.join("hyprland.lock"), "not a number\n").unwrap();
        assert_eq!(hypr.started_with("PATH"), None);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A stand-in Hyprland: answers each request with `answer(request)`, and sends `events`.
    fn fake(answer: fn(&str) -> String, events: &'static str) -> (Hyprland, std::thread::JoinHandle<Vec<String>>) {
        let dir =
            std::env::temp_dir().join(format!("lituus-hypr-{}-{:?}", std::process::id(), std::thread::current().id()));
        std::fs::create_dir_all(&dir).unwrap();
        let requests = UnixListener::bind(dir.join(".socket.sock")).unwrap();
        let events_socket = UnixListener::bind(dir.join(".socket2.sock")).unwrap();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = events_socket.accept() {
                let _ = s.write_all(events.as_bytes());
            }
        });
        let handle = std::thread::spawn(move || {
            let mut seen = Vec::new();
            for _ in 0..3 {
                let (mut s, _) = requests.accept().unwrap();
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap();
                let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                s.write_all(answer(&request).as_bytes()).unwrap();
                seen.push(request);
            }
            seen
        });
        (Hyprland::at(dir), handle)
    }

    /// Hyprland's config errors, as 0.57 sends them (`configErrorsRequest`): a JSON list of the
    /// lines, with one empty line when there's none.
    #[test]
    fn config_errors_are_hyprlands_lines() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        static ASKED: AtomicUsize = AtomicUsize::new(0);
        let (h, server) = fake(
            |r| {
                assert_eq!(r, "j/configerrors");
                match ASKED.fetch_add(1, Ordering::SeqCst) {
                    0 => "[\n\t\"\"\n]\n".to_owned(),
                    1 => "[\n\t\"/hy/p/lituus.lua:1: hl.bind: expected a dispatcher\",\n\t\"require(\\\"lituus\\\"): x\"\n]\n".to_owned(),
                    _ => "not json".to_owned(),
                }
            },
            "",
        );
        assert_eq!(h.config_errors().unwrap(), Vec::<String>::new());
        assert_eq!(
            h.config_errors().unwrap(),
            ["/hy/p/lituus.lua:1: hl.bind: expected a dispatcher", "require(\"lituus\"): x"]
        );
        assert!(h.config_errors().is_err());
        server.join().unwrap();
    }

    /// A title that isn't UTF-8 doesn't end the event stream (the Fable review's C2-8).
    #[test]
    fn an_event_that_isnt_utf8_doesnt_end_the_stream() {
        let dir = std::env::temp_dir().join(format!("lituus-hypr-{}-utf8", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let socket = UnixListener::bind(dir.join(".socket2.sock")).unwrap();
        std::thread::spawn(move || {
            if let Ok((mut s, _)) = socket.accept() {
                let _ = s.write_all(b"activewindow>>kitty,caf\xc3\nmonitoradded>>DP-1\n");
            }
        });
        let mut seen = Vec::new();
        Hyprland::at(&dir)
            .events(|name, data| {
                seen.push(format!("{name} {data}"));
                true
            })
            .unwrap();
        assert_eq!(seen, ["activewindow kitty,caf\u{fffd}", "monitoradded DP-1"]);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn requests_and_events() {
        let (h, server) = fake(
            |r| match r {
                "j/monitors all" => include_str!("../tests/fixtures/monitors.json").to_owned(),
                r if r.starts_with("eval hl.monitor") => "ok".to_owned(),
                _ => "unknown request".to_owned(),
            },
            "workspace>>2\nmonitoradded>>DP-1\nmonitorremoved>>HDMI-A-3\n",
        );
        assert_eq!(h.monitors().unwrap().len(), 4);
        h.eval(r#"hl.monitor({ output = "DP-1", disabled = true })"#).unwrap();
        assert!(matches!(h.keyword("monitor", "x"), Err(Error::Refused(t)) if t == "unknown request"));
        let mut seen = Vec::new();
        h.events(|name, data| {
            seen.push(format!("{name}:{data}"));
            seen.len() < 3
        })
        .unwrap();
        assert_eq!(seen, ["workspace:2", "monitoradded:DP-1", "monitorremoved:HDMI-A-3"]);
        assert_eq!(server.join().unwrap()[1], r#"eval hl.monitor({ output = "DP-1", disabled = true })"#);
    }

    #[test]
    fn a_program_starts_as_each_config_has_it() {
        let (h, server) = fake(
            |r| match r {
                r if r.starts_with("eval hl.dispatch(hl.dsp.exec_cmd(") => "ok".to_owned(),
                "dispatch exec hyprsunset" => "ok".to_owned(),
                // What Hyprland 0.57 answers to hyprlang's form under Lua.
                _ => "[string \"return hl.dispatch(exec hyprsunset)\"]:1: ')' expected near 'hyprsunset'".to_owned(),
            },
            "",
        );
        h.exec("hyprsunset", true).unwrap();
        h.exec("hyprsunset", false).unwrap();
        assert!(matches!(h.exec("hyprsunset -t 4000", false), Err(Error::Refused(_))));
        let seen = server.join().unwrap();
        assert_eq!(seen[0], r#"eval hl.dispatch(hl.dsp.exec_cmd("hyprsunset"))"#);
        assert_eq!(seen[1], "dispatch exec hyprsunset");
    }

    #[test]
    fn the_quick_popup_is_found_and_moved() {
        const CLIENTS: &str = r#"[{"address":"0x1","class":"kitty","title":"~","at":[10,50],"size":[800,600],"monitor":0},
            {"address":"0x2","class":"ch.giosuel.Lituus","title":"Lituus quick","at":[2170,794],"size":[380,600],"monitor":1,"floating":true}]"#;
        let (h, server) = fake(
            |r| match r {
                "j/clients" => CLIENTS.to_owned(),
                r if r.starts_with("eval hl.dispatch(hl.dsp.window.move(") => "ok".to_owned(),
                r if r.starts_with("dispatch movewindowpixel ") => "ok".to_owned(),
                _ => "unknown request".to_owned(),
            },
            "",
        );
        let popup = h.clients().unwrap().into_iter().find(|c| c.title == "Lituus quick").unwrap();
        assert_eq!((popup.at, popup.size, popup.monitor), ([2170, 794], [380, 600], 1));
        h.move_window_by("title:^(Lituus quick)$", 0, -100, true).unwrap();
        h.move_window_by("title:^(Lituus quick)$", 0, -100, false).unwrap();
        let seen = server.join().unwrap();
        assert_eq!(
            seen[1],
            r#"eval hl.dispatch(hl.dsp.window.move({ x = 0, y = -100, relative = true, window = "title:^(Lituus quick)$" }))"#
        );
        assert_eq!(seen[2], "dispatch movewindowpixel 0 -100,title:^(Lituus quick)$");
    }
}
