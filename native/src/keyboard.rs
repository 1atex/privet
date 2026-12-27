//! Keyboard input is opt-in and local to the mirror window. Forward Set 1
//! positions, never Windows text, so iOS uses its own hardware layout.

// Keep the physical keypad position even when Windows interprets it as
// navigation (Num Lock off, or temporarily inverted with Shift). Use VK only
// to distinguish those cases, never to infer the character being typed.
const KEYPAD_NAV: u16 = 0x200;
pub fn scan(code: u16, vk: u16) -> u16 {
    match (code, vk) {
        (0x47..=0x49 | 0x4b..=0x4d | 0x4f..=0x53, 0x0c | 0x21..=0x28 | 0x2d | 0x2e) => {
            code | KEYPAD_NAV
        }
        _ => code,
    }
}

fn usage(code: u16) -> Option<u16> {
    // The extended bit in lParam becomes bit 8 of the scan code.
    let key = match code {
        0x01 => 0x29, // Escape
        0x02..=0x0b => 0x1e + code - 2,
        0x0c => 0x2d,
        0x0d => 0x2e,
        0x0e => 0x2a, // Backspace
        0x0f => 0x2b, // Tab
        0x10..=0x19 => 4 + (b"QWERTYUIOP"[code as usize - 0x10] - b'A') as u16,
        0x1a => 0x2f,
        0x1b => 0x30,
        0x1c => 0x28, // Return
        0x1e..=0x26 => 4 + (b"ASDFGHJKL"[code as usize - 0x1e] - b'A') as u16,
        0x27 => 0x33,
        0x28 => 0x34,
        0x29 => 0x35,
        0x2b => 0x31,
        0x2c..=0x32 => 4 + (b"ZXCVBNM"[code as usize - 0x2c] - b'A') as u16,
        0x33..=0x35 => 0x36 + code - 0x33,
        0x37 => 0x55,
        0x39 => 0x2c, // Space
        0x3a => 0x39, // Caps Lock
        0x47..=0x53 => [
            0x5f, 0x60, 0x61, 0x56, 0x5c, 0x5d, 0x5e, 0x57, 0x59, 0x5a, 0x5b, 0x62, 0x63,
        ][code as usize - 0x47],
        0x56 => 0x64,  // ISO extra key
        0x11c => 0x58, // keypad Enter
        0x135 => 0x54,
        0x147 => 0x4a, // Home
        0x148 => 0x52, // Up
        0x149 => 0x4b, // Page Up
        0x14b => 0x50, // Left
        0x14d => 0x4f, // Right
        0x14f => 0x4d, // End
        0x150 => 0x51, // Down
        0x151 => 0x4e, // Page Down
        0x152 => 0x49, // Insert
        0x153 => 0x4c, // Delete
        _ => return None,
    };
    Some(key)
}

const CONTROL: u16 = 0xe0;
const SHIFT: u16 = 0xe1;
const OPTION: u16 = 0xe2;
const COMMAND: u16 = 0xe3;
const BACKSPACE: u16 = 0x2a;
const DELETE: u16 = 0x4c;
const HOME: u16 = 0x4a;
const END: u16 = 0x4d;
const RIGHT: u16 = 0x4f;
const LEFT: u16 = 0x50;
const DOWN: u16 = 0x51;
const UP: u16 = 0x52;

// Translate physical editing keys only. Keep Control-Space (hardware input
// source switch) and other unmapped Control chords in the iOS layout.
fn chord(key: u16, ctrl: bool, shift: bool) -> (u16, u16, bool) {
    match (key, ctrl) {
        (HOME, _) => (COMMAND, if ctrl { UP } else { LEFT }, shift),
        (END, _) => (COMMAND, if ctrl { DOWN } else { RIGHT }, shift),
        (BACKSPACE | DELETE | RIGHT..=UP, true) => (OPTION, key, shift),
        (0x1c, true) => (COMMAND, 0x1d, true), // Ctrl+Y -> Cmd+Shift+Z
        (0x27 | 0x62, true) => (COMMAND, 0x27, shift), // Ctrl+0, including keypad
        (0x56, true) => (COMMAND, 0x2d, shift), // keypad minus
        (0x57, true) => (COMMAND, 0x2e, true), // keypad plus -> Cmd+Shift+=
        // A F G I L S U X Z and -/= (selection, search, formatting, zoom).
        (0x04 | 0x09 | 0x0a | 0x0c | 0x0f | 0x16 | 0x18 | 0x1b | 0x1d | 0x2d | 0x2e, true) => {
            (COMMAND, key, shift)
        }
        _ => (CONTROL, key, shift),
    }
}

fn repeats(key: u16, ctrl: bool) -> bool {
    matches!(key, BACKSPACE | DELETE | RIGHT..=UP)
        || (!ctrl
            && matches!(key, 0x04..=0x27 | 0x2c..=0x38 | 0x4b | 0x4e | 0x54..=0x57 | 0x59..=0x64))
}

pub trait Sink {
    fn key(&mut self, usage: u16, down: bool);
    fn shortcut(&mut self, modifier: u16, target: u16, shifted: bool);
}
#[cfg(test)]
impl<F: FnMut(u16, bool)> Sink for F {
    fn key(&mut self, usage: u16, down: bool) {
        self(usage, down)
    }
    fn shortcut(&mut self, modifier: u16, target: u16, shifted: bool) {
        self(modifier, true);
        if shifted {
            self(SHIFT, true);
        }
        self(target, true);
        self(target, false);
        if shifted {
            self(SHIFT, false);
        }
        self(modifier, false);
    }
}

// Only a standalone pair counts. Any other input cancels the gesture
// before its first release, including a selection arrow or a mouse click.
#[derive(Default)]
struct LayoutGesture {
    first: Option<u16>,
    second: Option<u16>,
}

impl LayoutGesture {
    fn event(&mut self, scan: u16, down: bool, repeat: bool) -> bool {
        let shift = |key| matches!(key, 0x2a | 0x36);
        let partner = |key| matches!(key, 0x1d | 0x11d | 0x38); // no AltGr
        if !shift(scan) && !partner(scan) {
            *self = Self::default();
            return false;
        }
        if !down {
            let fire =
                self.second.is_some() && (self.first == Some(scan) || self.second == Some(scan));
            *self = Self::default();
            return fire;
        }
        if repeat {
            return false;
        }
        if let Some(first) = self.first {
            if self.second.is_none() && shift(first) != shift(scan) {
                self.second = Some(scan);
            } else {
                *self = Self::default();
            }
        } else {
            self.first = Some(scan);
        }
        false
    }
}

#[derive(Default)]
pub struct Keyboard {
    pub enabled: bool,
    // Set 1 positions map one-to-one to non-modifier usages below 128.
    // Keep physical ownership independent of synthetic targets (Home/Left,
    // Y/Z). Late Windows repeats cannot revive keys after a focus change.
    layout: LayoutGesture,
    pressed: u128,
    repeatable: u128,
    navigation: u128,
    held: u128,
    shifted: bool,
}

impl Keyboard {
    pub fn cancel_layout(&mut self) {
        self.layout = LayoutGesture::default();
    }
    pub fn layout_event(&mut self, scan: u16, down: bool, repeat: bool) -> bool {
        if !self.enabled || self.pressed != 0 {
            self.cancel_layout();
            return false;
        }
        self.layout.event(scan, down, repeat)
    }
    pub fn next_layout(&self, mut send: impl Sink) {
        // The caller resets physical state before a language change. Never
        // inject a modifier into an outstanding key if asked out of turn.
        if self.enabled && self.pressed == 0 && !self.shifted {
            send.shortcut(CONTROL, 0x2c, false);
        }
    }
    fn shift(&mut self, down: bool, send: &mut impl Sink) {
        if self.shifted != down {
            self.shifted = down;
            send.key(SHIFT, down);
        }
    }

    fn release(&mut self, key: u16, send: &mut impl Sink) {
        let mask = 1u128 << key;
        if self.held & mask != 0 {
            self.held &= !mask;
            send.key(key, false);
        }
    }

    fn emit(
        &mut self,
        scan: u16,
        ctrl: bool,
        shift: bool,
        repeat: bool,
        send: &mut impl Sink,
    ) -> bool {
        let Some(source) = usage(scan & !KEYPAD_NAV) else {
            return false;
        };
        let bit = 1u128 << source;
        if repeat {
            if self.pressed & bit == 0 {
                return false;
            }
        } else {
            self.cancel_layout();
            if self.pressed & bit != 0 {
                return true;
            }
            self.pressed |= bit;
            if scan & KEYPAD_NAV != 0 {
                self.navigation |= bit;
            }
        }
        // Pin the interpretation until key-up, even if Num Lock changes.
        let keypad = self.navigation & bit != 0;
        let key = if keypad {
            // Keypad 5 (Clear) has no navigation equivalent.
            let Some(target) = usage((scan & 0xff) | 0x100) else {
                return true;
            };
            target
        } else {
            source
        };
        if repeat {
            if self.repeatable & bit == 0 || !repeats(key, ctrl) {
                // A modifier changed while a letter was held. Don't repeat a
                // command (especially Cut) or leave a plain key repeating on iOS.
                self.repeatable &= !bit;
                self.release(source, send);
                if self.held == 0 {
                    self.shift(false, send);
                }
                return true;
            }
        } else if repeats(key, ctrl) {
            self.repeatable |= bit;
        }
        if ctrl || matches!(key, HOME | END) {
            // Complete each translated chord before returning. Do not apply a
            // synthetic Command/Option to an unrelated key still held on iOS.
            // Windows can resume the previous key after a chord, even after
            // Ctrl+Space changed its meaning. Require a fresh press instead.
            self.repeatable &= bit;
            while self.held != 0 {
                self.release(self.held.trailing_zeros() as u16, send);
            }
            self.shift(false, send);
            let (modifier, target, shifted) = chord(key, ctrl, shift);
            send.shortcut(modifier, target, shifted);
        } else {
            // Keep normal rollover until Windows starts repeating. Thereafter
            // use discrete taps so iOS doesn't run a second repeat timer.
            // A keypad alias fires as a tap. It must not stay held under
            // another physical key's identity or revive a held arrow.
            if keypad {
                self.repeatable &= !(1u128 << key);
            }
            self.release(key, send);
            self.shift(shift, send);
            self.held |= 1u128 << key;
            send.key(key, true);
            if keypad || !repeats(key, false) {
                // Ignoring WM_KEYDOWN repeats is insufficient for Enter, Tab,
                // etc. if iOS starts its own repeat while the key stays down.
                self.release(key, send);
                if self.held == 0 {
                    self.shift(false, send);
                }
            } else if repeat {
                self.release(key, send);
            }
        }
        true
    }

    pub fn down(&mut self, scan: u16, ctrl: bool, shift: bool, mut send: impl Sink) -> bool {
        self.enabled && self.emit(scan, ctrl, shift, false, &mut send)
    }

    /// Called only for WM_KEYDOWN with bit 30 set, after the same focus,
    /// modifier and mirror checks as down(). No local command is retriggered.
    pub fn repeat(&mut self, scan: u16, ctrl: bool, shift: bool, mut send: impl Sink) -> bool {
        self.enabled && self.emit(scan, ctrl, shift, true, &mut send)
    }

    pub fn up(&mut self, scan: u16, _ctrl: bool, shift: bool, mut send: impl Sink) {
        if let Some(key) = usage(scan & !KEYPAD_NAV) {
            let bit = 1u128 << key;
            self.pressed &= !bit;
            self.repeatable &= !bit;
            self.navigation &= !bit;
            self.release(key, &mut send);
        }
        if !shift || self.pressed == 0 {
            self.shift(false, &mut send);
        }
    }

    pub fn reset(&mut self) -> bool {
        self.cancel_layout();
        self.pressed = 0;
        self.repeatable = 0;
        self.navigation = 0;
        let active = self.held != 0 || self.shifted;
        self.held = 0;
        self.shifted = false;
        active
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn positions_are_independent_of_windows_language() {
        // Ф, Ы, Й, Ё, Ж, Б in the Russian PC layout.
        for (code, hid) in [
            (0x1e, 4),
            (0x1f, 22),
            (0x10, 20),
            (0x29, 0x35),
            (0x27, 0x33),
            (0x33, 0x36),
            (0x147, 0x4a),
            (0x47, 0x5f),
            (0x153, 0x4c),
            (0x11c, 0x58),
            (0x1c, 0x28),
        ] {
            assert_eq!(usage(code), Some(hid));
        }
        for code in [0x38, 0x138, 0x15b, 0x15c, 0x3c, 0x3d, 0x3e, 0] {
            assert_eq!(usage(code), None);
        }
    }

    #[test]
    fn standalone_layout_pairs_switch_once_in_both_orders() {
        for partner in [0x1d, 0x11d, 0x38] {
            for (a, b) in [(0x2a, partner), (partner, 0x36)] {
                for (up, other) in [(a, b), (b, a)] {
                    let mut k = enabled();
                    assert!(!k.layout_event(a, true, false));
                    assert!(!k.layout_event(b, true, false));
                    assert!(!k.layout_event(b, true, true));
                    assert!(k.layout_event(up, false, false));
                    assert!(!k.layout_event(other, false, false));
                }
            }
        }
        let mut events = vec![];
        enabled().next_layout(|u, d| events.push((u, d)));
        assert_eq!(
            events,
            [
                (CONTROL, true),
                (0x2c, true),
                (0x2c, false),
                (CONTROL, false)
            ]
        );
    }
    #[test]
    fn layout_change_does_not_consume_editing_or_altgr() {
        for key in [
            0x14b, 0x14d, 0x147, 0x14f, 0x2e, 0x2f, 0x2c, 0x138, 0x39, 0x15b,
        ] {
            let mut k = enabled();
            for (scan, down) in [
                (0x1d, true),
                (0x2a, true),
                (key, true),
                (0x2a, false),
                (0x1d, false),
            ] {
                assert!(!k.layout_event(scan, down, false));
            }
        }
        for cancel in [false, true] {
            let mut k = enabled();
            k.layout_event(0x38, true, false);
            k.layout_event(0x2a, true, false);
            if cancel {
                k.cancel_layout();
            } else {
                k.reset();
            }
            assert!(!k.layout_event(0x38, false, false));
        }
        let mut off = Keyboard::default();
        for (scan, down) in [(0x1d, true), (0x2a, true), (0x1d, false)] {
            assert!(!off.layout_event(scan, down, false));
        }
    }

    #[test]
    fn overlapping_keys_release_independently() {
        let mut k = Keyboard {
            enabled: true,
            ..Default::default()
        };
        let mut events = Vec::new();
        let mut send = |usage, down| events.push((usage, down));
        k.down(0x1e, false, true, &mut send);
        k.down(0x14b, false, true, &mut send);
        k.up(0x1e, false, true, &mut send);
        k.up(0x1e, false, true, &mut send);
        k.up(0x14b, false, false, &mut send);
        assert_eq!(
            events,
            [
                (0xe1, true),
                (4, true),
                (0x50, true),
                (4, false),
                (0x50, false),
                (0xe1, false),
            ]
        );
        assert!(!k.reset());
    }

    #[test]
    fn repeat_shortcuts_and_focus_loss() {
        let mut k = Keyboard::default();
        let mut events = vec![];
        let mut send = |key, down| events.push((key, down));
        assert!(!k.down(0x10, false, false, &mut send));
        k.enabled = true;
        assert!(!k.down(0x1d, true, false, &mut send));
        assert!(k.down(0x39, true, false, &mut send));
        assert!(k.down(0x39, true, false, &mut send));
        k.up(0x39, true, false, &mut send);
        k.up(0x1d, false, false, &mut send);
        assert!(!k.reset());
        k.down(0x1e, false, true, &mut send);
        assert!(k.reset());
        k.up(0x1e, false, false, &mut send);
        assert!(!k.reset());
        assert_eq!(
            events,
            [
                (0xe0, true),
                (0x2c, true),
                (0x2c, false),
                (0xe0, false),
                (0xe1, true),
                (4, true)
            ]
        );
    }

    fn enabled() -> Keyboard {
        Keyboard {
            enabled: true,
            ..Default::default()
        }
    }

    #[test]
    fn editing_chords_are_balanced_even_before_keyup() {
        for (scan, ctrl, shift, modifier, target, ios_shift) in [
            (0x1e, true, false, COMMAND, 4, false),  // A
            (0x2d, true, false, COMMAND, 27, false), // X
            (0x2c, true, false, COMMAND, 29, false), // Z
            (0x2c, true, true, COMMAND, 29, true),
            (0x15, true, false, COMMAND, 29, true),    // Y
            (0x21, true, false, COMMAND, 9, false),    // F
            (0x0b, true, false, COMMAND, 0x27, false), // 0
            (0x52, true, false, COMMAND, 0x27, false), // keypad 0
            (0x4a, true, false, COMMAND, 0x2d, false), // keypad minus
            (0x4e, true, false, COMMAND, 0x2e, true),  // keypad plus
            (scan(0x47, 0x24), true, true, COMMAND, UP, true),
            (scan(0x4f, 0x23), false, true, COMMAND, RIGHT, true),
            (scan(0x53, 0x2e), true, false, OPTION, DELETE, false),
            (0x147, false, false, COMMAND, LEFT, false),
            (0x14f, false, false, COMMAND, RIGHT, false),
            (0x147, false, true, COMMAND, LEFT, true),
            (0x14f, false, true, COMMAND, RIGHT, true),
            (0x147, true, false, COMMAND, UP, false),
            (0x14f, true, false, COMMAND, DOWN, false),
            (0x147, true, true, COMMAND, UP, true),
            (0x14f, true, true, COMMAND, DOWN, true),
            (0x14b, true, true, OPTION, LEFT, true),
            (0x14d, true, true, OPTION, RIGHT, true),
            (0x148, true, true, OPTION, UP, true),
            (0x150, true, true, OPTION, DOWN, true),
            (0x0e, true, false, OPTION, BACKSPACE, false),
            (0x153, true, false, OPTION, DELETE, false),
        ] {
            let mut k = enabled();
            let mut actual = vec![];
            assert!(k.down(scan, ctrl, shift, |u, d| actual.push((u, d))));
            let mut expected = vec![(modifier, true)];
            if ios_shift {
                expected.push((SHIFT, true));
            }
            expected.extend([(target, true), (target, false)]);
            if ios_shift {
                expected.push((SHIFT, false));
            }
            expected.push((modifier, false));
            assert_eq!(actual, expected, "scan {scan:x}");
            k.up(scan, false, false, |_, _| panic!("duplicate release"));
            assert!(!k.reset());
        }
    }

    #[test]
    fn repeats_follow_current_modifiers_but_cannot_replay_shortcuts() {
        let mut k = enabled();
        let mut events = vec![];
        let mut send = |u, d| events.push((u, d));
        k.down(0x14b, true, true, &mut send);
        k.repeat(0x14b, true, false, &mut send);
        k.repeat(0x14b, false, false, &mut send);
        k.up(0x14b, false, false, &mut send);
        assert_eq!(
            events,
            [
                (OPTION, true),
                (SHIFT, true),
                (LEFT, true),
                (LEFT, false),
                (SHIFT, false),
                (OPTION, false),
                (OPTION, true),
                (LEFT, true),
                (LEFT, false),
                (OPTION, false),
                (LEFT, true),
                (LEFT, false),
            ]
        );
        for scan in [0x1e, 0x2d, 0x2c, 0x15, 0x39, 0x1c, 0x3a] {
            k.down(scan, true, false, |_, _| {});
            for ctrl in [true, false] {
                assert!(k.repeat(scan, ctrl, false, |_, _| panic!("shortcut repeated")));
            }
            k.up(scan, false, false, |_, _| panic!("duplicate release"));
        }
    }

    #[test]
    fn repeated_printable_character_and_reset() {
        let mut k = enabled();
        let mut events = vec![];
        let mut send = |u, d| events.push((u, d));
        assert!(!k.repeat(0x1e, false, false, &mut send));
        k.down(0x1e, false, false, &mut send);
        k.repeat(0x1e, false, true, &mut send);
        k.repeat(0x1e, false, true, &mut send);
        k.up(0x1e, false, true, &mut send);
        assert_eq!(
            events,
            [
                (4, true),
                (4, false),
                (SHIFT, true),
                (4, true),
                (4, false),
                (4, true),
                (4, false),
                (SHIFT, false)
            ]
        );
        k.down(0x1e, false, false, |_, _| {});
        assert!(k.reset());
        assert!(!k.repeat(0x1e, false, false, |_, _| panic!("stale repeat")));
        k.up(0x1e, false, false, |_, _| panic!("stale keyup"));
    }

    #[test]
    fn collision_of_synthetic_and_physical_keys_never_double_presses() {
        let mut k = enabled();
        let mut remote = [false; 256];
        let mut check = |u: u16, d| {
            assert_ne!(remote[usize::from(u)], d, "duplicate change to {u:x}");
            remote[usize::from(u)] = d;
        };
        for (source, mapped) in [(0x14b, 0x147), (0x2c, 0x15)] {
            k.down(source, false, true, &mut check);
            k.down(mapped, mapped == 0x15, false, &mut check);
            k.up(source, false, false, &mut check);
            k.up(mapped, false, false, &mut check);
        }
        assert!(!remote.into_iter().any(|down| down));
        assert!(!k.reset());
    }

    #[test]
    fn keypad_navigation_follows_first_down_even_when_num_lock_changes() {
        for (code, vk, key) in [
            (0x48, 0x26, UP),
            (0x50, 0x28, DOWN),
            (0x4b, 0x25, LEFT),
            (0x4d, 0x27, RIGHT),
            (0x49, 0x21, 0x4b),
            (0x51, 0x22, 0x4e),
            (0x53, 0x2e, DELETE),
        ] {
            let mut k = enabled();
            let mut events = vec![];
            let mut send = |u, d| events.push((u, d));
            let nav = scan(code, vk);
            assert!(k.down(nav, false, false, &mut send));
            k.repeat(code, false, false, &mut send);
            k.up(code, false, false, &mut send);
            k.down(code, false, false, &mut send);
            k.repeat(nav, false, false, &mut send);
            k.up(nav, false, false, &mut send);
            let digit = usage(code).unwrap();
            assert_eq!(
                events,
                [
                    (key, true),
                    (key, false),
                    (key, true),
                    (key, false),
                    (digit, true),
                    (digit, false),
                    (digit, true),
                    (digit, false)
                ]
            );
            assert!(!k.reset());
        }
        assert_eq!(scan(0x147, 0x24), 0x147);
        assert_eq!(scan(0x47, 0x67), 0x47);
        assert_eq!(scan(0x1e, 0x25), 0x1e);
        let mut k = enabled();
        let clear = scan(0x4c, 0x0c);
        k.down(clear, false, false, |_, _| panic!("typed keypad 5"));
        k.repeat(0x4c, false, false, |_, _| panic!("typed keypad 5"));
        k.up(0x4c, false, false, |_, _| panic!("unexpected release"));
        assert!(!k.reset());
    }

    #[test]
    fn one_shot_keys_release_without_waiting_for_windows() {
        for code in [0x1c, 0x11c, 0x0f, 0x01, 0x3a, 0x152] {
            let mut k = enabled();
            let mut events = vec![];
            let mut send = |u, d| events.push((u, d));
            k.down(code, false, true, &mut send);
            assert_eq!(k.held, 0);
            assert!(!k.shifted);
            k.repeat(code, false, true, &mut send);
            k.up(code, false, false, &mut send);
            let key = usage(code).unwrap();
            assert_eq!(
                events,
                [(SHIFT, true), (key, true), (key, false), (SHIFT, false)]
            );
            assert!(!k.reset());
        }
    }

    #[test]
    fn switching_language_or_navigating_stops_previous_repeat() {
        for (code, ctrl) in [(0x39, true), (0x147, false), (0x14d, true)] {
            let mut k = enabled();
            k.down(0x1e, false, true, |_, _| {});
            k.next_layout(|_, _| panic!("switch overlapped held key"));
            k.down(code, ctrl, false, |_, _| {});
            k.up(code, false, false, |_, _| {});
            k.repeat(0x1e, false, false, |_, _| panic!("resumed key"));
            k.up(0x1e, false, false, |_, _| panic!("duplicate release"));
            assert!(!k.reset());
        }
        let mut k = enabled();
        k.down(0x2d, false, true, |_, _| {});
        k.repeat(0x2d, true, true, |_, d: bool| assert!(!d));
        k.repeat(0x2d, false, true, |_, _| panic!("resumed X"));
        assert!(!k.reset());
    }

    #[test]
    fn selecting_words_from_keypad_does_not_change_language() {
        let mut k = enabled();
        let left = scan(0x4b, 0x25);
        let mut events = vec![];
        let mut send = |u, d| events.push((u, d));
        k.layout_event(0x1d, true, false);
        k.layout_event(0x2a, true, false);
        k.down(left, true, true, &mut send);
        k.repeat(left, true, true, &mut send);
        k.up(left, true, true, &mut send);
        assert!(!k.layout_event(0x2a, false, false));
        let expected = [
            (OPTION, true),
            (SHIFT, true),
            (LEFT, true),
            (LEFT, false),
            (SHIFT, false),
            (OPTION, false),
        ];
        assert_eq!(events, expected.repeat(2));
        assert!(!k.reset());
    }

    #[test]
    fn mapped_positions_fit_distinct_physical_bits() {
        let mut bits = 0u128;
        for code in 0..=0x1ff {
            if let Some(key) = usage(code) {
                let bit = 1u128.checked_shl(key.into()).unwrap();
                assert_eq!(bits & bit, 0);
                bits |= bit;
            }
        }
    }
}
