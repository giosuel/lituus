//! What the power services say.

/// Everything the Power page reads from D-Bus. Each part is `None` or empty when its service
/// isn't there.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// power-profiles-daemon's profiles.
    pub profiles: Option<Profiles>,
    /// The computer's own batteries: one, or two in some laptops (a ThinkPad's BAT0 and BAT1).
    pub batteries: Vec<Battery>,
    /// Their charge together, as UPower's DisplayDevice has it (what a panel shows); `None`
    /// without a battery.
    pub charge: Option<Charge>,
    /// Other devices' batteries: a mouse, a keyboard, a headset.
    pub devices: Vec<DeviceBattery>,
    /// Running on the battery right now.
    pub on_battery: bool,
    /// It has a lid: a laptop.
    pub lid: bool,
    /// What logind does itself with the lid and the power key.
    pub logind: Option<Logind>,
    /// UPower answered: without it, no battery is known (rather than "no battery").
    pub upower: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Profiles {
    /// "performance", "balanced" or "power-saver".
    pub active: String,
    pub available: Vec<String>,
    /// Why performance is held back ("lap-detected", "high-operating-temperature"); empty if it
    /// isn't.
    pub degraded: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum BatteryState {
    #[default]
    Unknown,
    Charging,
    Discharging,
    Empty,
    Full,
    /// Plugged in but not charging (held below a charge limit).
    PendingCharge,
    PendingDischarge,
}

impl BatteryState {
    pub(crate) fn from_upower(state: u32) -> Self {
        match state {
            1 => Self::Charging,
            2 => Self::Discharging,
            3 => Self::Empty,
            4 => Self::Full,
            5 => Self::PendingCharge,
            6 => Self::PendingDischarge,
            _ => Self::Unknown,
        }
    }
}

/// The batteries' charge together.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Charge {
    pub percent: f64,
    pub state: BatteryState,
    /// Seconds; 0 when UPower doesn't know.
    pub time_to_empty: i64,
    pub time_to_full: i64,
}

impl Charge {
    /// The batteries' charge together, as UPower's DisplayDevice adds them up
    /// (up_daemon_update_display_battery): one battery as it is; several by their energy, charging
    /// when one charges, else discharging when one does, full when all are.
    pub fn of(batteries: &[Battery]) -> Option<Self> {
        if let [b] = batteries {
            return Some(Self {
                percent: b.percent,
                state: b.state,
                time_to_empty: b.time_to_empty,
                time_to_full: b.time_to_full,
            });
        }
        if batteries.is_empty() {
            return None;
        }
        let mut state = BatteryState::Unknown;
        for b in batteries {
            state = match (b.state, state) {
                (BatteryState::Charging, _) => BatteryState::Charging,
                (BatteryState::Discharging, s) if s != BatteryState::Charging => BatteryState::Discharging,
                (BatteryState::Full, BatteryState::Unknown) => BatteryState::Full,
                (_, s) => s,
            };
        }
        // Full only when every one is.
        if state == BatteryState::Full && batteries.iter().any(|b| b.state != BatteryState::Full) {
            state = BatteryState::PendingCharge;
        }
        let energy: f64 = batteries.iter().map(|b| b.energy).sum();
        let full: f64 = batteries.iter().map(|b| b.energy_full).sum();
        let rate: f64 = batteries.iter().map(|b| b.energy_rate).sum();
        let percent = if full > 0.0 {
            100.0 * energy / full
        } else {
            batteries.iter().map(|b| b.percent).sum::<f64>() / batteries.len() as f64
        };
        let hours = |e: f64| if rate > 0.0 { (3600.0 * e / rate) as i64 } else { 0 };
        Some(Self {
            percent,
            state,
            time_to_empty: if state == BatteryState::Discharging { hours(energy) } else { 0 },
            time_to_full: if state == BatteryState::Charging { hours(full - energy) } else { 0 },
        })
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Battery {
    /// UPower's object path, for changing its charge limit.
    pub path: String,
    /// "BAT0".
    pub name: String,
    pub percent: f64,
    pub state: BatteryState,
    /// Seconds; 0 when UPower doesn't know.
    pub time_to_empty: i64,
    pub time_to_full: i64,
    /// Wh: what it holds now, and W: how fast that changes.
    pub energy: f64,
    pub energy_rate: f64,
    /// Wh: what it holds full now, and what it held new.
    pub energy_full: f64,
    pub energy_full_design: f64,
    /// What it holds full now, as a percentage of new.
    pub health: f64,
    pub cycles: Option<u32>,
    /// `None` when the laptop can't limit charging.
    pub charge_limit: Option<ChargeLimit>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ChargeLimit {
    pub enabled: bool,
    /// It stops charging here, in percent.
    pub end: u32,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DeviceKind {
    Mouse,
    Keyboard,
    Headset,
    Headphones,
    Speakers,
    Gamepad,
    Tablet,
    Phone,
    Touchpad,
    Pen,
    #[default]
    Other,
}

impl DeviceKind {
    /// UPower's device types.
    pub(crate) fn from_upower(kind: u32) -> Self {
        match kind {
            5 => Self::Mouse,
            6 => Self::Keyboard,
            8 => Self::Phone,
            10 => Self::Tablet,
            12 => Self::Gamepad,
            13 => Self::Pen,
            14 => Self::Touchpad,
            17 => Self::Headset,
            18 => Self::Speakers,
            19 => Self::Headphones,
            _ => Self::Other,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DeviceBattery {
    pub path: String,
    /// "MX Master 3S".
    pub name: String,
    pub kind: DeviceKind,
    pub percent: f64,
    pub state: BatteryState,
    /// How UPower reaches it, from its native path: "Bluetooth", "Logitech receiver", "USB" or "".
    pub link: String,
}

/// logind's HandleLidSwitch, HandleLidSwitchExternalPower, HandleLidSwitchDocked and
/// HandlePowerKey: "suspend", "poweroff", "ignore", "lock" and so on.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Logind {
    pub lid: String,
    pub lid_external_power: String,
    pub lid_docked: String,
    pub power_key: String,
}

impl Logind {
    /// logind leaves the lid to others (Hyprland's binds) in every case.
    pub fn leaves_lid(&self) -> bool {
        [&self.lid, &self.lid_external_power, &self.lid_docked].iter().all(|v| v.as_str() == "ignore")
    }

    pub fn leaves_power_key(&self) -> bool {
        self.power_key == "ignore"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ThinkPad's two batteries: the external one drains first, and the charge is both
    /// together, as UPower's DisplayDevice has it (R7-6).
    #[test]
    fn two_batteries_are_added_up_by_their_energy() {
        let bat0 = Battery {
            percent: 100.0,
            state: BatteryState::PendingDischarge,
            energy: 23.0,
            energy_full: 23.0,
            ..Battery::default()
        };
        let bat1 = Battery {
            percent: 10.0,
            state: BatteryState::Discharging,
            energy: 7.0,
            energy_full: 70.0,
            energy_rate: 10.0,
            ..Battery::default()
        };
        let both = Charge::of(&[bat0.clone(), bat1.clone()]).unwrap();
        assert!((both.percent - 30.0 / 93.0 * 100.0).abs() < 0.01, "{}", both.percent);
        assert_eq!((both.state, both.time_to_empty, both.time_to_full), (BatteryState::Discharging, 3 * 3600, 0));
        // One charging: they charge.
        let charging = Battery { state: BatteryState::Charging, energy_rate: 20.0, ..bat1.clone() };
        let both = Charge::of(&[bat0.clone(), charging]).unwrap();
        // 63 Wh to go at 20 W.
        assert_eq!((both.state, both.time_to_full), (BatteryState::Charging, 63 * 3600 / 20));
        // Full only when both are.
        let full = Battery { state: BatteryState::Full, ..bat0.clone() };
        assert_eq!(Charge::of(&[full.clone(), full.clone()]).unwrap().state, BatteryState::Full);
        let pending = Battery { state: BatteryState::PendingCharge, ..bat1 };
        assert_eq!(Charge::of(&[full, pending]).unwrap().state, BatteryState::PendingCharge);
        // One battery is as it says; none is none.
        assert_eq!(Charge::of(std::slice::from_ref(&bat0)).unwrap().percent, 100.0);
        assert_eq!(Charge::of(&[]), None);
    }
}
