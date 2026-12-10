use std::collections::HashMap;

use anyhow::{Result, bail};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::ConnectionExt as _;

/// Standard X11 keysym constants used across chord resolution and keyboard mapping.
pub const XK_SHIFT_L: u32 = 0xffe1;
pub const XK_SHIFT_R: u32 = 0xffe2;
pub const XK_CONTROL_L: u32 = 0xffe3;
pub const XK_CONTROL_R: u32 = 0xffe4;
pub const XK_CAPS_LOCK: u32 = 0xffe5;
pub const XK_META_L: u32 = 0xffe7;
pub const XK_META_R: u32 = 0xffe8;
pub const XK_ALT_L: u32 = 0xffe9;
pub const XK_ALT_R: u32 = 0xffea;
pub const XK_SUPER_L: u32 = 0xffeb;
pub const XK_SUPER_R: u32 = 0xffec;

/// Split a key chord expression on `+`, where `++` represents a literal `+` token.
///
/// Examples:
/// - `"ctrl+a"` -> `["ctrl", "a"]`
/// - `"ctrl+++"` -> `["ctrl", "+"]`
/// - `"++"` -> `["+"]`
/// - `"+"` -> `["+"]`
pub fn split_key_chord(input: &str) -> Vec<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed == "+" {
        return vec!["+".to_string()];
    }

    let bytes = trimmed.as_bytes();
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut i = 0;

    while i < bytes.len() {
        if bytes[i] == b'+' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'+' {
                // `++` -> if current is non-empty, `foo++` means token `foo` + literal `+`
                // wait: `ctrl+++` has `ctrl`, then `+` separator, then `++` literal `+`.
                // Specifically: if current is empty, `++` is a literal `+` token;
                // if current is non-empty and there's a third `+` (`ctrl+++`), the first `+`
                // is the delimiter and the remaining `++` is literal `+`.
                if !current.is_empty() {
                    tokens.push(current.trim().to_string());
                    current.clear();
                    if i + 2 < bytes.len() && bytes[i + 2] == b'+' {
                        // `foo+++` -> delimiter `+` followed by literal `++`
                        tokens.push("+".to_string());
                        i += 3;
                        // Skip an immediate delimiter after the literal `+` if followed by more tokens
                        if i < bytes.len() && bytes[i] == b'+' {
                            i += 1;
                        }
                        continue;
                    } else {
                        // `foo++bar` -> delimiter `+`, literal `+`? Or `foo` + `+` + `bar`
                        // Treat `++` as literal `+` appended/emitted
                        tokens.push("+".to_string());
                        i += 2;
                        continue;
                    }
                } else {
                    current.push('+');
                    i += 2;
                    continue;
                }
            } else {
                // Single `+` delimiter
                if !current.is_empty() {
                    tokens.push(current.trim().to_string());
                    current.clear();
                } else if i == bytes.len() - 1 {
                    // Trailing single `+` (e.g. "ctrl++")
                    tokens.push("+".to_string());
                }
                i += 1;
                continue;
            }
        }

        // Advance by full UTF-8 char
        let ch = trimmed[i..].chars().next().unwrap();
        current.push(ch);
        i += ch.len_utf8();
    }

    if !current.is_empty() {
        tokens.push(current.trim().to_string());
    }

    tokens.into_iter().filter(|t| !t.is_empty()).collect()
}

/// Parse a single key token into an X11 keysym matching `sky_linux_x64`.
///
/// Letters `a..=z` intentionally resolve to uppercase keysyms (`0x0041..=0x005a`)
/// so chord mode skips automatic Shift synthesis unless Shift is explicitly part of the chord.
pub fn parse_key_token(raw_token: &str) -> Result<u32> {
    let trimmed = raw_token.trim();
    if trimmed.is_empty() {
        bail!("unsupported key={raw_token}");
    }

    let lowered = trimmed.to_ascii_lowercase();
    let key = lowered.strip_prefix("xk_").unwrap_or(&lowered);

    // Single-character fast paths
    if key.len() == 1 {
        let b = key.as_bytes()[0];
        if b.is_ascii_lowercase() {
            // a..z -> 0x0041..0x005a (uppercase keysym, chord mode skips auto-Shift)
            return Ok(u32::from(b.to_ascii_uppercase()));
        }
        if (0x21..=0x7e).contains(&b) {
            return Ok(u32::from(b));
        }
        if b == b' ' {
            return Ok(0x0020);
        }
    }

    let sym = match key {
        // Whitespace
        "space" | "spacebar" | "sb" => 0x0020,

        // Named ASCII punctuation
        "exclam" => 0x0021,
        "quotedbl" => 0x0022,
        "numbersign" | "hash" => 0x0023,
        "dollar" => 0x0024,
        "percent" => 0x0025,
        "ampersand" => 0x0026,
        "apostrophe" | "quoteright" => 0x0027,
        "parenleft" => 0x0028,
        "parenright" => 0x0029,
        "asterisk" => 0x002a,
        "plus" => 0x002b,
        "comma" => 0x002c,
        "minus" => 0x002d,
        "period" => 0x002e,
        "slash" | "fslash" => 0x002f,
        "colon" => 0x003a,
        "semicolon" => 0x003b,
        "less" => 0x003c,
        "equal" => 0x003d,
        "greater" => 0x003e,
        "question" => 0x003f,
        "at" => 0x0040,
        "bracketleft" => 0x005b,
        "backslash" | "bslash" => 0x005c,
        "bracketright" => 0x005d,
        "asciicircum" | "caret" => 0x005e,
        "underscore" => 0x005f,
        "grave" | "quoteleft" | "backtick" => 0x0060,
        "braceleft" => 0x007b,
        "bar" | "pipe" => 0x007c,
        "braceright" => 0x007d,
        "asciitilde" | "tilde" => 0x007e,

        // Editing / control keys
        "backspace" | "bsp" => 0xff08,
        "tab" => 0xff09,
        "linefeed" => 0xff0a,
        "clear" => 0xff0b,
        "return" | "enter" => 0xff0d,
        "pause" => 0xff13,
        "scroll_lock" | "scrlk" => 0xff14,
        "sys_req" | "sysrq" => 0xff15,
        "escape" | "esc" => 0xff1b,
        "delete" | "del" => 0xffff,

        // Navigation
        "home" => 0xff50,
        "left" => 0xff51,
        "up" => 0xff52,
        "right" => 0xff53,
        "down" => 0xff54,
        "page_up" | "pgup" | "prior" => 0xff55,
        "page_down" | "pgdn" | "next" => 0xff56,
        "end" => 0xff57,
        "begin" => 0xff58,

        // Misc
        "select" => 0xff60,
        "print" | "print_screen" => 0xff61,
        "execute" => 0xff62,
        "insert" | "ins" => 0xff63,
        "undo" => 0xff65,
        "redo" => 0xff66,
        "menu" => 0xff67,
        "find" => 0xff68,
        "cancel" => 0xff69,
        "help" => 0xff6a,
        "break" => 0xff6b,
        "num_lock" | "numlk" => 0xff7f,

        // Keypad
        "kp_space" => 0xff80,
        "kp_tab" => 0xff89,
        "kp_enter" => 0xff8d,
        "kp_f1" => 0xff91,
        "kp_f2" => 0xff92,
        "kp_f3" => 0xff93,
        "kp_f4" => 0xff94,
        "kp_home" => 0xff95,
        "kp_left" => 0xff96,
        "kp_up" => 0xff97,
        "kp_right" => 0xff98,
        "kp_down" => 0xff99,
        "kp_prior" | "kp_page_up" => 0xff9a,
        "kp_next" | "kp_page_down" => 0xff9b,
        "kp_end" => 0xff9c,
        "kp_begin" => 0xff9d,
        "kp_insert" => 0xff9e,
        "kp_delete" => 0xff9f,
        "kp_equal" => 0xffbd,
        "kp_multiply" => 0xffaa,
        "kp_add" => 0xffab,
        "kp_separator" => 0xffac,
        "kp_subtract" => 0xffad,
        "kp_decimal" => 0xffae,
        "kp_divide" => 0xffaf,
        "kp_0" => 0xffb0,
        "kp_1" => 0xffb1,
        "kp_2" => 0xffb2,
        "kp_3" => 0xffb3,
        "kp_4" => 0xffb4,
        "kp_5" => 0xffb5,
        "kp_6" => 0xffb6,
        "kp_7" => 0xffb7,
        "kp_8" => 0xffb8,
        "kp_9" => 0xffb9,

        // Function keys F1..F20
        "f1" => 0xffbe,
        "f2" => 0xffbf,
        "f3" => 0xffc0,
        "f4" => 0xffc1,
        "f5" => 0xffc2,
        "f6" => 0xffc3,
        "f7" => 0xffc4,
        "f8" => 0xffc5,
        "f9" => 0xffc6,
        "f10" => 0xffc7,
        "f11" => 0xffc8,
        "f12" => 0xffc9,
        "f13" => 0xffca,
        "f14" => 0xffcb,
        "f15" => 0xffcc,
        "f16" => 0xffcd,
        "f17" => 0xffce,
        "f18" => 0xffcf,
        "f19" => 0xffd0,
        "f20" => 0xffd1,

        // Modifiers
        "shift" | "shift_l" | "lshift" => XK_SHIFT_L,
        "shift_r" | "rshift" => XK_SHIFT_R,
        "ctrl" | "control" | "control_l" | "lctrl" => XK_CONTROL_L,
        "control_r" | "rctrl" => XK_CONTROL_R,
        "caps_lock" | "caplk" => XK_CAPS_LOCK,
        "meta" | "meta_l" | "lmeta" => XK_META_L,
        "meta_r" | "rmeta" => XK_META_R,
        "alt" | "alt_l" | "lalt" => XK_ALT_L,
        "alt_r" | "ralt" => XK_ALT_R,
        "super" | "super_l" | "lsuper" => XK_SUPER_L,
        "super_r" | "rsuper" => XK_SUPER_R,

        _ => bail!("unsupported key={raw_token}"),
    };

    Ok(sym)
}

/// Parse a chord string into a non-empty list of X11 keysyms.
pub fn parse_key_chord(chord: &str) -> Result<Vec<u32>> {
    let tokens = split_key_chord(chord);
    if tokens.is_empty() {
        bail!("unsupported key={chord}");
    }
    let mut keysyms = Vec::with_capacity(tokens.len());
    for token in tokens {
        keysyms.push(parse_key_token(&token)?);
    }
    Ok(keysyms)
}

/// Convert a literal character (for `type_characters`) to an X11 keysym.
pub fn char_to_keysym(ch: char) -> Option<u32> {
    match ch {
        '\n' | '\r' => Some(0xff0d),
        '\t' => Some(0xff09),
        '\u{0008}' => Some(0xff08),
        '\u{001b}' => Some(0xff1b),
        '\u{007f}' => Some(0xffff),
        c if (' '..='~').contains(&c) => Some(c as u32),
        c => {
            let sym = xkeysym::Keysym::from_char(c);
            if sym.raw() != 0 {
                Some(sym.raw())
            } else {
                Some(0x0100_0000 | (c as u32))
            }
        }
    }
}

/// Resolved hardware keycode plus whether Shift must be synthesized.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResolvedKey {
    pub keycode: u8,
    pub needs_shift: bool,
}

/// Pure-Rust X11 keysym-to-keycode table built from `GetKeyboardMapping`.
#[derive(Debug, Clone)]
pub struct KeysymMap {
    min_keycode: u8,
    keysyms_per_keycode: usize,
    keysyms: Vec<u32>,
    shift_keycode: Option<u8>,
}

impl KeysymMap {
    /// Query the active X11 keyboard mapping without linking C `libX11`.
    pub fn from_x11<C: Connection>(conn: &C) -> Result<Self> {
        let setup = conn.setup();
        let min_keycode = setup.min_keycode;
        let max_keycode = setup.max_keycode;
        let count = max_keycode.saturating_sub(min_keycode).saturating_add(1);
        let reply = conn.get_keyboard_mapping(min_keycode, count)?.reply()?;
        Ok(Self::from_raw(
            min_keycode,
            reply.keysyms_per_keycode as usize,
            reply.keysyms,
        ))
    }

    /// Build a `KeysymMap` from raw `GetKeyboardMapping` reply data (also used in tests).
    pub fn from_raw(min_keycode: u8, keysyms_per_keycode: usize, keysyms: Vec<u32>) -> Self {
        let mut map = Self {
            min_keycode,
            keysyms_per_keycode: keysyms_per_keycode.max(1),
            keysyms,
            shift_keycode: None,
        };
        map.shift_keycode = map
            .lookup_exact(XK_SHIFT_L)
            .or_else(|| map.lookup_exact(XK_SHIFT_R))
            .map(|r| r.keycode);
        map
    }

    pub fn shift_keycode(&self) -> Option<u8> {
        self.shift_keycode
    }

    /// Exact keysym lookup across level 0 (unshifted) and level 1 (shifted).
    fn lookup_exact(&self, target: u32) -> Option<ResolvedKey> {
        let kpk = self.keysyms_per_keycode;
        if kpk == 0 {
            return None;
        }
        let num_codes = self.keysyms.len() / kpk;

        // Pass 1: level 0 (no shift needed)
        for idx in 0..num_codes {
            let base = idx * kpk;
            let sym0 = self.keysyms[base];
            if sym0 == target {
                let keycode = self.min_keycode.saturating_add(idx as u8);
                return Some(ResolvedKey {
                    keycode,
                    needs_shift: false,
                });
            }
        }

        // Pass 2: level 1 (requires Shift)
        if kpk >= 2 {
            for idx in 0..num_codes {
                let base = idx * kpk;
                let sym0 = self.keysyms[base];
                let sym1 = self.keysyms[base + 1];
                let effective_sym1 = if sym1 == 0 {
                    // Per X11 core protocol: if column 1 is NoSymbol and column 0 is alphabetic,
                    // column 1 is implicitly the uppercase form of column 0.
                    x11_uppercase_keysym(sym0)
                } else {
                    sym1
                };
                if effective_sym1 == target {
                    let keycode = self.min_keycode.saturating_add(idx as u8);
                    return Some(ResolvedKey {
                        keycode,
                        needs_shift: true,
                    });
                }
            }
        }

        // Pass 3: additional group columns (2 = unshifted group 2, 3 = shifted group 2)
        if kpk >= 3 {
            for idx in 0..num_codes {
                let base = idx * kpk;
                for col in 2..kpk {
                    if self.keysyms[base + col] == target {
                        let keycode = self.min_keycode.saturating_add(idx as u8);
                        return Some(ResolvedKey {
                            keycode,
                            needs_shift: col % 2 == 1,
                        });
                    }
                }
            }
        }

        None
    }

    /// Resolve a keysym in **chord mode** (`press_key`, `key_down`, `key_up`, modifier chords).
    ///
    /// In chord mode, letters `A..=Z` (`0x0041..=0x005a`) resolve to their base letter keycode
    /// WITHOUT synthesizing Shift, so `ctrl+c` sends Control + `c` keycode rather than Ctrl+Shift+C.
    pub fn resolve_chord(&self, keysym: u32) -> Option<ResolvedKey> {
        if (0x0041..=0x005a).contains(&keysym) {
            // Try lowercase letter at level 0 first to avoid auto-Shift
            let lower = keysym + 0x20;
            if let Some(res) = self.lookup_exact(lower) {
                return Some(ResolvedKey {
                    keycode: res.keycode,
                    needs_shift: false,
                });
            }
            if let Some(res) = self.lookup_exact(keysym) {
                return Some(ResolvedKey {
                    keycode: res.keycode,
                    needs_shift: false,
                });
            }
            return None;
        }

        self.lookup_exact(keysym)
    }

    /// Resolve a keysym in **literal mode** (`type_characters`), synthesizing Shift when needed.
    pub fn resolve_literal(&self, keysym: u32) -> Option<ResolvedKey> {
        self.lookup_exact(keysym)
    }
}

fn x11_uppercase_keysym(sym: u32) -> u32 {
    if (0x0061..=0x007a).contains(&sym) {
        sym - 0x20
    } else {
        sym
    }
}

/// X11 modifier state bit for a keysym (for background `SendEvent` KeyPress/KeyRelease masks).
pub fn keysym_to_x11_mod_mask(keysym: u32) -> u16 {
    match keysym {
        XK_SHIFT_L | XK_SHIFT_R => 1 << 0,       // ShiftMask
        XK_CAPS_LOCK => 1 << 1,                  // LockMask
        XK_CONTROL_L | XK_CONTROL_R => 1 << 2,   // ControlMask
        XK_ALT_L | XK_ALT_R | XK_META_L | XK_META_R => 1 << 3, // Mod1Mask
        XK_SUPER_L | XK_SUPER_R => 1 << 6,       // Mod4Mask
        _ => 0,
    }
}

/// Ref-counted held key tracker keyed by `(window_id, keycode)`.
///
/// Tracks monotonic press order so all held keys can be released in reverse press order on Drop.
#[derive(Debug, Default)]
pub struct KeyboardState {
    held: HashMap<(Option<u32>, u8), HeldKeyEntry>,
    next_order: u64,
}

#[derive(Debug, Clone, Copy)]
struct HeldKeyEntry {
    ref_count: u32,
    order: u64,
}

impl KeyboardState {
    pub fn new() -> Self {
        Self::default()
    }

    /// Increment ref count for `(window, keycode)`.
    /// Returns `Ok(true)` if the physical key-down event should be emitted (count went 0 -> 1).
    pub fn press(&mut self, window: Option<u32>, keycode: u8) -> Result<bool> {
        let key = (window, keycode);
        if let Some(entry) = self.held.get_mut(&key) {
            entry.ref_count = entry
                .ref_count
                .checked_add(1)
                .ok_or_else(|| anyhow::anyhow!("held key reference count overflow"))?;
            Ok(false)
        } else {
            let order = self.next_order;
            self.next_order = self.next_order.wrapping_add(1);
            self.held.insert(
                key,
                HeldKeyEntry {
                    ref_count: 1,
                    order,
                },
            );
            Ok(true)
        }
    }

    /// Decrement ref count for `(window, keycode)`.
    /// Returns `true` if the physical key-up event should be emitted (count went 1 -> 0 or wasn't held).
    pub fn release(&mut self, window: Option<u32>, keycode: u8) -> bool {
        let key = (window, keycode);
        match self.held.get_mut(&key) {
            Some(entry) if entry.ref_count > 1 => {
                entry.ref_count -= 1;
                false
            }
            Some(_) => {
                self.held.remove(&key);
                true
            }
            None => true,
        }
    }

    /// Drain all currently held `(window, keycode)` pairs in reverse monotonic press order.
    pub fn drain_reverse_order(&mut self) -> Vec<(Option<u32>, u8)> {
        let mut entries: Vec<((Option<u32>, u8), u64)> = self
            .held
            .drain()
            .map(|(k, v)| (k, v.order))
            .collect();
        entries.sort_by(|a, b| b.1.cmp(&a.1));
        entries.into_iter().map(|(k, _)| k).collect()
    }

    pub fn is_held(&self, window: Option<u32>, keycode: u8) -> bool {
        self.held.contains_key(&(window, keycode))
    }

    pub fn len(&self) -> usize {
        self.held.len()
    }

    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chord_splitting_handles_plus_escape() {
        assert_eq!(split_key_chord("ctrl+a"), vec!["ctrl", "a"]);
        assert_eq!(split_key_chord("ctrl+++"), vec!["ctrl", "+"]);
        assert_eq!(split_key_chord("++"), vec!["+"]);
        assert_eq!(split_key_chord("+"), vec!["+"]);
        assert_eq!(
            split_key_chord("  Ctrl + Shift + XK_Return "),
            vec!["Ctrl", "Shift", "XK_Return"]
        );
    }

    #[test]
    fn key_token_resolution_matches_sky_linux_spec() {
        // Letters map to uppercase keysyms 0x41..0x5a
        assert_eq!(parse_key_token("a").unwrap(), 0x0041);
        assert_eq!(parse_key_token("z").unwrap(), 0x005a);
        assert_eq!(parse_key_token("A").unwrap(), 0x0041);
        // Optional xk_ prefix
        assert_eq!(parse_key_token("xk_return").unwrap(), 0xff0d);
        assert_eq!(parse_key_token("XK_Escape").unwrap(), 0xff1b);
        // Punctuation & aliases
        assert_eq!(parse_key_token("spacebar").unwrap(), 0x0020);
        assert_eq!(parse_key_token("sb").unwrap(), 0x0020);
        assert_eq!(parse_key_token("fslash").unwrap(), 0x002f);
        assert_eq!(parse_key_token("bslash").unwrap(), 0x005c);
        assert_eq!(parse_key_token("pgup").unwrap(), 0xff55);
        assert_eq!(parse_key_token("pgdn").unwrap(), 0xff56);
        assert_eq!(parse_key_token("next").unwrap(), 0xff56);
        assert_eq!(parse_key_token("ins").unwrap(), 0xff63);
        assert_eq!(parse_key_token("del").unwrap(), 0xffff);
        assert_eq!(parse_key_token("numlk").unwrap(), 0xff7f);
        assert_eq!(parse_key_token("f20").unwrap(), 0xffd1);
        assert_eq!(parse_key_token("lsuper").unwrap(), XK_SUPER_L);
        assert_eq!(parse_key_token("rctrl").unwrap(), XK_CONTROL_R);
        // Unsupported key error format
        let err = parse_key_token("bogus_key").unwrap_err().to_string();
        assert_eq!(err, "unsupported key=bogus_key");
    }

    #[test]
    fn keysym_map_chord_vs_literal_shift_behavior() {
        // Fake mapping starting at keycode 8, 2 keysyms per keycode:
        // keycode 8: 'a', 'A'
        // keycode 9: '1', '!'
        // keycode 10: Shift_L, 0
        let map = KeysymMap::from_raw(8, 2, vec![0x61, 0x41, 0x31, 0x21, XK_SHIFT_L, 0]);
        assert_eq!(map.shift_keycode(), Some(10));

        // Chord mode for 'A' (0x41) skips auto-Shift!
        assert_eq!(
            map.resolve_chord(0x41),
            Some(ResolvedKey {
                keycode: 8,
                needs_shift: false
            })
        );
        // Literal mode for 'A' (0x41) synthesizes Shift!
        assert_eq!(
            map.resolve_literal(0x41),
            Some(ResolvedKey {
                keycode: 8,
                needs_shift: true
            })
        );
        // Literal '!' needs Shift
        assert_eq!(
            map.resolve_literal(0x21),
            Some(ResolvedKey {
                keycode: 9,
                needs_shift: true
            })
        );
        // Literal '1' does not need Shift
        assert_eq!(
            map.resolve_literal(0x31),
            Some(ResolvedKey {
                keycode: 9,
                needs_shift: false
            })
        );
    }

    #[test]
    fn keyboard_state_refcount_reverse_order_and_overflow() {
        let mut ks = KeyboardState::new();
        assert!(ks.press(None, 37).unwrap());
        assert!(!ks.press(None, 37).unwrap()); // refcount=2
        assert!(ks.press(None, 50).unwrap());
        assert!(ks.press(Some(100), 38).unwrap());

        assert!(!ks.release(None, 37)); // refcount=1
        let drained = ks.drain_reverse_order();
        assert_eq!(drained, vec![(Some(100), 38), (None, 50), (None, 37)]);

        // Overflow guard
        ks.held.insert(
            (None, 1),
            HeldKeyEntry {
                ref_count: u32::MAX,
                order: 0,
            },
        );
        let err = ks.press(None, 1).unwrap_err().to_string();
        assert_eq!(err, "held key reference count overflow");
    }
}
