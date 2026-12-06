//! A Bluetooth headset's audio profile (high quality, headset with microphone, or off), which
//! PipeWire owns, not BlueZ: the choices a card of the Sound thread's offers. The Bluetooth page
//! reads the cards from the Sound thread, which follows PipeWire, and switches them through it
//! (R5-7, R3-5): one client of the sound server. Without one, the choice is simply not shown.

use lituus_sound::{Card, Profile};

/// One of the three choices: the profile it switches to, and what the picker says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub profile: String,
    pub label: &'static str,
    pub sub: String,
}

/// The choices a card offers (High quality, Headset, Off, as far as it has them), and the one
/// in use.
pub fn choices(card: &Card) -> (Vec<Choice>, Option<usize>) {
    let active = card.active.as_deref().unwrap_or("off");
    // The best of a family: the active one if it's of the family, else PipeWire's plain profile
    // (it picks the codec itself), else the highest priority.
    let best = |prefix: &str| {
        let family: Vec<&Profile> = card.profiles.iter().filter(|p| p.name.starts_with(prefix)).collect();
        family
            .iter()
            .find(|p| p.name == active)
            .or_else(|| family.iter().find(|p| p.name == prefix))
            .or_else(|| family.iter().max_by_key(|p| p.priority))
            .copied()
    };
    let mut choices = Vec::new();
    if let Some(p) = best("a2dp-sink") {
        let sub = match codec(&p.description) {
            Some(codec) => format!("A2DP · {codec}"),
            None => "A2DP".to_owned(),
        };
        choices.push(Choice { profile: p.name.clone(), label: "High quality", sub });
    }
    if let Some(p) = best("headset-head-unit") {
        choices.push(Choice { profile: p.name.clone(), label: "Headset", sub: "HFP · microphone on".into() });
    }
    if choices.is_empty() {
        return (choices, None);
    }
    if card.profiles.iter().any(|p| p.name == "off") {
        choices.push(Choice { profile: "off".into(), label: "Off", sub: "Controls only".into() });
    }
    let selected = choices.iter().position(|c| {
        c.profile == active
            || (active.starts_with("a2dp-sink") && c.profile.starts_with("a2dp-sink"))
            || (active.starts_with("headset-head-unit") && c.profile.starts_with("headset-head-unit"))
    });
    (choices, selected)
}

/// The codec in a profile's description: "High Fidelity Playback (A2DP Sink, codec LDAC)".
fn codec(description: &str) -> Option<&str> {
    let (_, rest) = description.split_once("codec ")?;
    Some(rest.trim_end_matches(')').trim()).filter(|c| !c.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(name: &str, description: &str, priority: u32) -> Profile {
        Profile { name: name.into(), description: description.into(), available: true, priority }
    }

    /// What PipeWire shows for a pair of Sony headphones.
    fn headphones(active: &str) -> Card {
        Card {
            name: "bluez_card.AC_80_0A_3F_92_1D".into(),
            address: Some("AC:80:0A:3F:92:1D".into()),
            profiles: vec![
                profile("off", "Off", 0),
                profile("a2dp-sink-sbc", "High Fidelity Playback (A2DP Sink, codec SBC)", 18),
                profile("a2dp-sink-aac", "High Fidelity Playback (A2DP Sink, codec AAC)", 19),
                profile("a2dp-sink", "High Fidelity Playback (A2DP Sink, codec LDAC)", 20),
                profile("headset-head-unit-cvsd", "Headset Head Unit (HSP/HFP, codec CVSD)", 1),
                profile("headset-head-unit", "Headset Head Unit (HSP/HFP, codec mSBC)", 2),
            ],
            active: Some(active.into()),
            ..Card::default()
        }
    }

    #[test]
    fn three_choices_from_pipewires_profiles() {
        let (choices, selected) = choices(&headphones("a2dp-sink"));
        let shown: Vec<(&str, &str, &str)> =
            choices.iter().map(|c| (c.label, c.sub.as_str(), c.profile.as_str())).collect();
        assert_eq!(
            shown,
            [
                ("High quality", "A2DP · LDAC", "a2dp-sink"),
                ("Headset", "HFP · microphone on", "headset-head-unit"),
                ("Off", "Controls only", "off"),
            ]
        );
        assert_eq!(selected, Some(0));
        // A codec picked elsewhere (pavucontrol) is still "High quality", with that codec.
        let (choices, selected) = super::choices(&headphones("a2dp-sink-aac"));
        assert_eq!((choices[0].sub.as_str(), selected), ("A2DP · AAC", Some(0)));
        assert_eq!(super::choices(&headphones("headset-head-unit-cvsd")).1, Some(1));
        assert_eq!(super::choices(&headphones("off")).1, Some(2));
        // A keyboard's card (if it had one) has none of these.
        let mut other = headphones("off");
        other.profiles.retain(|p| p.name == "off");
        assert!(super::choices(&other).0.is_empty());
    }
}
