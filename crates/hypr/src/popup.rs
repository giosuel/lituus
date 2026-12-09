//! Where the quick popup opens. Hyprland has no popups for a bar's tray, so the popup is a window
//! of its own, and a window rule places it: under the tray icon that was clicked, kept on screen,
//! or in the corner by the bar when it was opened from a key.
//!
//! The rule's `move` is worked out by Hyprland as the window opens (muparser, with `cursor_x`,
//! `window_w`, `monitor_w` and so on, all on the monitor the window opens on). It knows nothing
//! of bars, so Lituus writes the space they keep free into it as numbers, and sets the rule again
//! when that changes.

/// The rule's name: setting it again changes it instead of adding another.
pub const QUICK_RULE: &str = "lituus-quick";

/// The space bars keep free on the monitor (left, top, right, bottom, as Hyprland's `reserved`),
/// and the gap to leave to them and to the monitor's edges.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct QuickPlace {
    pub reserved: [i32; 4],
    pub gap: i32,
}

impl QuickPlace {
    /// The popup's position, as the two expressions of a `move`.
    ///
    /// - The pointer on a bar at the top or the bottom (a tray icon, or a bar's own button that
    ///   runs `lituus --quick`): under the bar or above it, centred on the pointer, kept on screen.
    /// - On a bar at the side: next to it, centred on the pointer.
    /// - Anywhere else (a key): in the corner on the right, by the bar.
    ///
    /// Written without commas and spaces (muparser's `?:` rather than `min` and `max`), so the
    /// rule reads the same in any syntax.
    pub fn position(&self) -> (String, String) {
        let [l, t, r, b] = self.reserved.map(|v| v.max(0));
        let g = self.gap.max(0);
        let left = format!("{}", l + g);
        let right = format!("monitor_w-{}-window_w", r + g);
        let top = format!("{}", t + g);
        let bottom = format!("monitor_h-{}-window_h", b + g);
        let on_top = format!("cursor_y<{t}");
        let on_bottom = format!("cursor_y>=monitor_h-{b}");
        let on_left = format!("cursor_x<{l}");
        let on_right = format!("cursor_x>=monitor_w-{r}");
        let x = format!(
            "(({on_top})||({on_bottom}))?{}:(({on_left})?{left}:{right})",
            clamp("cursor_x-window_w/2", &left, &right)
        );
        let corner = if b > t { &bottom } else { &top };
        let y = format!(
            "({on_top})?{top}:(({on_bottom})?{bottom}:((({on_left})||({on_right}))?{}:{corner}))",
            clamp("cursor_y-window_h/2", &top, &bottom)
        );
        (x, y)
    }

    /// The height the popup has on a monitor `monitor_height` tall (logical): between the bars
    /// at the top and the bottom, with the gap to each.
    pub fn free_height(&self, monitor_height: i32) -> i32 {
        let [_, t, _, b] = self.reserved.map(|v| v.max(0));
        (monitor_height - t - b - 2 * self.gap.max(0)).max(0)
    }

    /// How far to move the popup down (up, when negative) after it went from `old` to `new`
    /// logical pixels tall, `at_y` being its top from the monitor's top: Hyprland keeps a floating
    /// window's top edge when the window changes its own size, so a popup above a bar at the
    /// bottom (or in the corner by it) would grow over the bar. That one keeps its bottom edge.
    pub fn shift_after_resize(&self, at_y: i32, old: i32, new: i32, monitor_height: i32) -> i32 {
        let [_, t, _, b] = self.reserved.map(|v| v.max(0));
        let g = self.gap.max(0);
        let on_the_bottom = (at_y + old - (monitor_height - b - g)).abs() <= 2;
        let on_the_top = (at_y - (t + g)).abs() <= 2;
        if on_the_bottom && !on_the_top { old - new } else { 0 }
    }

    /// The rule for Hyprland 0.55 and later, for `hyprctl eval`: floating, on every workspace,
    /// where [`QuickPlace::position`] says.
    pub fn lua_rule(&self, class: &str, title: &str) -> String {
        let (x, y) = self.position();
        format!(
            "hl.window_rule({{ name = {}, match = {{ class = {}, title = {} }}, float = true, pin = true, move = {{ {}, {} }} }})",
            crate::lua_string(QUICK_RULE),
            crate::lua_string(class),
            crate::lua_string(title),
            crate::lua_string(&x),
            crate::lua_string(&y),
        )
    }
}

/// `value` kept between `low` and `high`, as one expression.
fn clamp(value: &str, low: &str, high: &str) -> String {
    format!("(({value})<({low})?({low}):(({value})>({high})?({high}):({value})))")
}

/// Hyprland's `general:gaps_out`, as `getoption` gives it ("20", or "5 10 5 10" for top, right,
/// bottom, left): the gap between windows and the monitor's edges, so the popup lines up with
/// them. The top one, which is the one under a bar at the top.
pub fn gap_from_gaps_out(value: &str) -> Option<i32> {
    value.split_whitespace().next()?.parse::<f64>().ok().map(|v| v.round().clamp(0.0, 64.0) as i32)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small evaluator for the expressions' grammar (numbers, the variables, + - * /,
    /// comparisons, `||` and `?:`), so the tests check where the popup lands rather than how
    /// the text looks. Checked against muparser itself, which Hyprland uses, by hand.
    fn eval(expr: &str, vars: &[(&str, f64)]) -> f64 {
        struct P<'a> {
            s: &'a [u8],
            i: usize,
            vars: &'a [(&'a str, f64)],
        }
        impl P<'_> {
            fn peek(&self) -> Option<u8> {
                self.s.get(self.i).copied()
            }
            fn eat(&mut self, t: &str) -> bool {
                if self.s[self.i..].starts_with(t.as_bytes()) {
                    self.i += t.len();
                    true
                } else {
                    false
                }
            }
            fn ternary(&mut self) -> f64 {
                let c = self.or();
                if self.eat("?") {
                    let a = self.ternary();
                    assert!(self.eat(":"), "a ':' at {}", self.i);
                    let b = self.ternary();
                    if c != 0.0 { a } else { b }
                } else {
                    c
                }
            }
            fn or(&mut self) -> f64 {
                let mut v = self.cmp();
                while self.eat("||") {
                    let w = self.cmp();
                    v = f64::from(v != 0.0 || w != 0.0);
                }
                v
            }
            fn cmp(&mut self) -> f64 {
                let v = self.sum();
                if self.eat(">=") {
                    f64::from(v >= self.sum())
                } else if self.eat("<") {
                    f64::from(v < self.sum())
                } else if self.eat(">") {
                    f64::from(v > self.sum())
                } else {
                    v
                }
            }
            fn sum(&mut self) -> f64 {
                let mut v = self.product();
                loop {
                    if self.eat("+") {
                        v += self.product();
                    } else if self.eat("-") {
                        v -= self.product();
                    } else {
                        return v;
                    }
                }
            }
            fn product(&mut self) -> f64 {
                let mut v = self.atom();
                loop {
                    if self.eat("*") {
                        v *= self.atom();
                    } else if self.eat("/") {
                        v /= self.atom();
                    } else {
                        return v;
                    }
                }
            }
            fn atom(&mut self) -> f64 {
                if self.eat("(") {
                    let v = self.ternary();
                    assert!(self.eat(")"), "a ')' at {}", self.i);
                    return v;
                }
                let start = self.i;
                while self.peek().is_some_and(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'.') {
                    self.i += 1;
                }
                let word = std::str::from_utf8(&self.s[start..self.i]).unwrap();
                word.parse().unwrap_or_else(|_| {
                    self.vars.iter().find(|(n, _)| *n == word).unwrap_or_else(|| panic!("no variable {word:?}")).1
                })
            }
        }
        let mut p = P { s: expr.as_bytes(), i: 0, vars };
        let v = p.ternary();
        assert_eq!(p.i, expr.len(), "the whole of {expr:?}");
        v
    }

    /// Where the popup (380 × 600) lands on a 2560 × 1440 monitor, with the pointer at `cursor`.
    fn place(reserved: [i32; 4], cursor: (f64, f64)) -> (f64, f64) {
        let (x, y) = QuickPlace { reserved, gap: 10 }.position();
        let vars = [
            ("cursor_x", cursor.0),
            ("cursor_y", cursor.1),
            ("window_w", 380.0),
            ("window_h", 600.0),
            ("monitor_w", 2560.0),
            ("monitor_h", 1440.0),
        ];
        (eval(&x, &vars), eval(&y, &vars))
    }

    #[test]
    fn under_a_tray_icon_on_a_bar_at_the_top() {
        let bar = [0, 40, 0, 0];
        // Under the icon, centred on it.
        assert_eq!(place(bar, (1200.0, 20.0)), (1010.0, 50.0));
        // An icon near the right edge: the popup stays on screen, the gap from the edge.
        assert_eq!(place(bar, (2540.0, 20.0)), (2170.0, 50.0));
        // And near the left one.
        assert_eq!(place(bar, (30.0, 20.0)), (10.0, 50.0));
    }

    #[test]
    fn above_a_tray_icon_on_a_bar_at_the_bottom() {
        let bar = [0, 0, 0, 36];
        assert_eq!(place(bar, (2400.0, 1420.0)), (2170.0, 1440.0 - 36.0 - 10.0 - 600.0));
    }

    #[test]
    fn next_to_a_bar_at_the_side() {
        // On the left: to its right, centred on the pointer, kept on screen.
        assert_eq!(place([48, 0, 0, 0], (24.0, 700.0)), (58.0, 400.0));
        assert_eq!(place([48, 0, 0, 0], (24.0, 1430.0)), (58.0, 830.0));
        // On the right: to its left.
        assert_eq!(place([0, 0, 48, 0], (2540.0, 20.0)), (2560.0 - 48.0 - 10.0 - 380.0, 10.0));
    }

    #[test]
    fn from_a_key_in_the_corner_by_the_bar() {
        // The pointer anywhere on the windows: top right, under the bar.
        assert_eq!(place([0, 40, 0, 0], (900.0, 700.0)), (2170.0, 50.0));
        // With the bar at the bottom: bottom right, above it.
        assert_eq!(place([0, 0, 0, 36], (900.0, 700.0)), (2170.0, 794.0));
        // No bar: the top right corner.
        assert_eq!(place([0, 0, 0, 0], (900.0, 700.0)), (2170.0, 10.0));
    }

    #[test]
    fn the_rule_has_no_commas_or_spaces_in_its_expressions() {
        let (x, y) = QuickPlace { reserved: [0, 40, 0, 0], gap: 10 }.position();
        for e in [x, y] {
            assert!(!e.contains(',') && !e.contains(' '), "{e}");
        }
    }

    #[test]
    fn lua_rule() {
        let rule =
            QuickPlace { reserved: [0, 40, 0, 0], gap: 10 }.lua_rule("^(ch\\.giosuel\\.Lituus)$", "^(Lituus quick)$");
        assert!(rule.starts_with(
            r#"hl.window_rule({ name = "lituus-quick", match = { class = "^(ch\\.giosuel\\.Lituus)$", title = "^(Lituus quick)$" }, float = true, pin = true, move = { "(("#
        ));
        assert!(rule.ends_with(" } })"), "{rule}");
    }

    #[test]
    fn a_popup_above_a_bottom_bar_keeps_its_bottom_edge() {
        // Under a bar at the top: it grows downwards, as Hyprland does it.
        let top = QuickPlace { reserved: [0, 40, 0, 0], gap: 10 };
        assert_eq!(top.shift_after_resize(50, 600, 400, 1440), 0);
        // Above a bar at the bottom (1440 - 36 - 10 = 1394 is its bottom edge): it moves up as
        // it grows, and down as it shrinks.
        let bottom = QuickPlace { reserved: [0, 0, 0, 36], gap: 10 };
        assert_eq!(bottom.shift_after_resize(794, 600, 700, 1440), -100);
        assert_eq!(bottom.shift_after_resize(794, 600, 400, 1440), 200);
        // As tall as the screen allows: both edges at the limits; it stays where it is.
        assert_eq!(bottom.shift_after_resize(10, 1384, 1000, 1440), 0);
        // Next to a bar at the side, centred on the pointer: not on the bottom.
        let side = QuickPlace { reserved: [48, 0, 0, 0], gap: 10 };
        assert_eq!(side.shift_after_resize(300, 600, 400, 1440), 0);
    }

    #[test]
    fn free_height_between_the_bars() {
        assert_eq!(QuickPlace { reserved: [0, 40, 0, 0], gap: 10 }.free_height(1440), 1380);
        assert_eq!(QuickPlace { reserved: [0, 40, 0, 36], gap: 20 }.free_height(1080), 964);
        // A bar at the side takes no height.
        assert_eq!(QuickPlace { reserved: [48, 0, 0, 0], gap: 10 }.free_height(1440), 1420);
    }

    #[test]
    fn gaps_out() {
        assert_eq!(gap_from_gaps_out("20 20 20 20"), Some(20));
        assert_eq!(gap_from_gaps_out("5 10 5 10"), Some(5));
        assert_eq!(gap_from_gaps_out("8"), Some(8));
        assert_eq!(gap_from_gaps_out("200"), Some(64));
        assert_eq!(gap_from_gaps_out(""), None);
    }
}
