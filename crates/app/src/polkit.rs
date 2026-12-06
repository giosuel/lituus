//! Changes to the computer through services on the system bus (hostnamed for System's names,
//! timedated and localed for Date & language, cups-pk-helper for Printers), which ask polkit, and
//! polkit asks the password through a prompt of the user's (an agent): whether one runs, and what
//! a refusal means, worded in this one place.

/// Why a change was refused, in words; `kept` says what stayed as it was ("nothing changed").
/// Any other error says itself.
pub fn problem(error: zbus::Error, kept: &str) -> String {
    match error {
        zbus::Error::MethodError(name, text, _) => {
            refusal(name.as_str(), kept).unwrap_or_else(|| text.unwrap_or_else(|| name.to_string()))
        }
        other => other.to_string(),
    }
}

/// A refusal by its D-Bus error name, in words; none for an error that isn't one. systemd answers
/// InteractiveAuthorizationRequired when polkit had no prompt to ask the password with, and
/// AccessDenied when the prompt was closed without it; cups-pk-helper answers NotPrivileged or
/// AuthFailed.
pub fn refusal(name: &str, kept: &str) -> Option<String> {
    match name.rsplit('.').next().unwrap_or_default() {
        "InteractiveAuthorizationRequired" => Some(format!(
            "No password prompt is running, so {kept}. Start a polkit agent, such as hyprpolkitagent, and try again."
        )),
        "AccessDenied" | "NotAuthorized" | "NotPrivileged" | "AuthFailed" => Some(not_given(kept)),
        _ => None,
    }
}

/// The password wasn't given: the prompt was closed, or its answer refused.
pub fn not_given(kept: &str) -> String {
    format!("The password wasn't given, so {kept}.")
}

/// A polkit agent runs for this user: hyprpolkitagent, polkit-gnome, KDE's, lxqt-policykit, soteria…
pub fn agent_running() -> bool {
    let me = std::fs::metadata("/proc/self").map(|m| std::os::unix::fs::MetadataExt::uid(&m)).ok();
    let Ok(dir) = std::fs::read_dir("/proc") else { return false };
    dir.flatten().any(|e| {
        e.file_name().to_str().is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
            && std::fs::metadata(e.path()).map(|m| std::os::unix::fs::MetadataExt::uid(&m)).ok() == me
            && std::fs::read_to_string(e.path().join("cmdline"))
                .ok()
                .and_then(|c| c.split('\0').next().map(str::to_owned))
                .is_some_and(|c| is_agent(&c))
    })
}

/// A program's path or name that is a polkit agent.
fn is_agent(program: &str) -> bool {
    let name = program.rsplit('/').next().unwrap_or(program).to_ascii_lowercase();
    // COSMIC's agent is its OSD: without it in this list, its users would find the page greyed out.
    (name.contains("polkit") || name.contains("policykit") || name == "soteria" || name == "cosmic-osd")
        && name != "polkitd"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refusals_by_their_names() {
        let no_prompt = refusal("org.freedesktop.DBus.Error.InteractiveAuthorizationRequired", "nothing changed");
        assert!(no_prompt.is_some_and(|t| t.starts_with("No password prompt is running, so nothing changed.")));
        for name in ["org.freedesktop.DBus.Error.AccessDenied", "org.opensuse.CupsPkHelper.Mechanism.NotPrivileged"] {
            assert_eq!(
                refusal(name, "nothing changed").as_deref(),
                Some("The password wasn't given, so nothing changed.")
            );
        }
        assert_eq!(refusal("org.freedesktop.DBus.Error.InvalidArgs", "nothing changed"), None);
    }

    #[test]
    fn agents_by_their_programs() {
        assert!(is_agent("/usr/lib/hyprpolkitagent/hyprpolkitagent"));
        assert!(is_agent("/usr/lib/polkit-gnome/polkit-gnome-authentication-agent-1"));
        assert!(is_agent("lxqt-policykit-agent"));
        assert!(is_agent("/usr/bin/cosmic-osd"));
        assert!(!is_agent("/usr/lib/polkit-1/polkitd"));
        assert!(!is_agent("firefox"));
    }
}
