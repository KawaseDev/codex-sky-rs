//! Complete 190+ `XKeysym` chord parser mapping to macOS Carbon virtual keycodes
//! (`kVK_*`) and `CGEventFlags` modifier masks.

use std::collections::HashMap;

use once_cell::sync::Lazy;
use thiserror::Error;

/// `kCGEventFlagMaskShift` (`1 << 17`).
pub const CG_EVENT_FLAG_MASK_SHIFT: u64 = 0x0002_0000;
/// `kCGEventFlagMaskControl` (`1 << 18`).
pub const CG_EVENT_FLAG_MASK_CONTROL: u64 = 0x0004_0000;
/// `kCGEventFlagMaskAlternate` (`1 << 19`, Option / Alt).
pub const CG_EVENT_FLAG_MASK_ALTERNATE: u64 = 0x0008_0000;
/// `kCGEventFlagMaskCommand` (`1 << 20`, Command / Super).
pub const CG_EVENT_FLAG_MASK_COMMAND: u64 = 0x0010_0000;

/// macOS `CGEventFlags` bitmask for keyboard modifiers.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct MacModifiers {
    pub shift: bool,
    pub control: bool,
    pub alternate: bool,
    pub command: bool,
}

impl MacModifiers {
    pub const fn empty() -> Self {
        Self {
            shift: false,
            control: false,
            alternate: false,
            command: false,
        }
    }

    pub const fn is_empty(self) -> bool {
        !(self.shift || self.control || self.alternate || self.command)
    }

    /// Encode modifier flags as a `CGEventFlags` (`u64`) bitmask.
    pub const fn to_cg_event_flags(self) -> u64 {
        let mut flags = 0u64;
        if self.shift {
            flags |= CG_EVENT_FLAG_MASK_SHIFT;
        }
        if self.control {
            flags |= CG_EVENT_FLAG_MASK_CONTROL;
        }
        if self.alternate {
            flags |= CG_EVENT_FLAG_MASK_ALTERNATE;
        }
        if self.command {
            flags |= CG_EVENT_FLAG_MASK_COMMAND;
        }
        flags
    }

    /// Merge another set of modifiers into this set.
    pub const fn union(self, other: Self) -> Self {
        Self {
            shift: self.shift || other.shift,
            control: self.control || other.control,
            alternate: self.alternate || other.alternate,
            command: self.command || other.command,
        }
    }
}

/// Parsed macOS key chord ready for `CGEventCreateKeyboardEvent`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParsedKeyChord {
    /// Original non-modifier keysym token.
    pub keysym: String,
    /// macOS Carbon virtual keycode (`kVK_*`).
    pub keycode: u16,
    /// Combined modifier flags (explicit modifiers + any implicit shift).
    pub modifiers: MacModifiers,
}

impl ParsedKeyChord {
    pub const fn cg_event_flags(&self) -> u64 {
        self.modifiers.to_cg_event_flags()
    }
}

#[derive(Debug, Error, Clone, PartialEq, Eq)]
pub enum KeyChordError {
    #[error("Key chord cannot be empty")]
    EmptyChord,
    #[error("Key chord '{0}' contains an empty token")]
    EmptyToken(String),
    #[error("Key chord '{0}' must contain exactly one non-modifier key (found none)")]
    NoNonModifierKey(String),
    #[error("Key chord '{0}' must contain at most one non-modifier key (found '{1}' and '{2}')")]
    MultipleNonModifierKeys(String, String, String),
    #[error("Unknown XKeysym '{0}'")]
    UnknownKeysym(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct KeysymEntry {
    keycode: u16,
    needs_shift: bool,
}

const fn k(keycode: u16) -> KeysymEntry {
    KeysymEntry {
        keycode,
        needs_shift: false,
    }
}

const fn ks(keycode: u16) -> KeysymEntry {
    KeysymEntry {
        keycode,
        needs_shift: true,
    }
}

// Carbon HIToolbox/Events.h virtual keycode constants
pub mod vk {
    pub const ANSI_A: u16 = 0x00;
    pub const ANSI_S: u16 = 0x01;
    pub const ANSI_D: u16 = 0x02;
    pub const ANSI_F: u16 = 0x03;
    pub const ANSI_H: u16 = 0x04;
    pub const ANSI_G: u16 = 0x05;
    pub const ANSI_Z: u16 = 0x06;
    pub const ANSI_X: u16 = 0x07;
    pub const ANSI_C: u16 = 0x08;
    pub const ANSI_V: u16 = 0x09;
    pub const ISO_SECTION: u16 = 0x0A;
    pub const ANSI_B: u16 = 0x0B;
    pub const ANSI_Q: u16 = 0x0C;
    pub const ANSI_W: u16 = 0x0D;
    pub const ANSI_E: u16 = 0x0E;
    pub const ANSI_R: u16 = 0x0F;
    pub const ANSI_Y: u16 = 0x10;
    pub const ANSI_T: u16 = 0x11;
    pub const ANSI_1: u16 = 0x12;
    pub const ANSI_2: u16 = 0x13;
    pub const ANSI_3: u16 = 0x14;
    pub const ANSI_4: u16 = 0x15;
    pub const ANSI_6: u16 = 0x16;
    pub const ANSI_5: u16 = 0x17;
    pub const ANSI_EQUAL: u16 = 0x18;
    pub const ANSI_9: u16 = 0x19;
    pub const ANSI_7: u16 = 0x1A;
    pub const ANSI_MINUS: u16 = 0x1B;
    pub const ANSI_8: u16 = 0x1C;
    pub const ANSI_0: u16 = 0x1D;
    pub const ANSI_RIGHT_BRACKET: u16 = 0x1E;
    pub const ANSI_O: u16 = 0x1F;
    pub const ANSI_U: u16 = 0x20;
    pub const ANSI_LEFT_BRACKET: u16 = 0x21;
    pub const ANSI_I: u16 = 0x22;
    pub const ANSI_P: u16 = 0x23;
    pub const RETURN: u16 = 0x24;
    pub const ANSI_L: u16 = 0x25;
    pub const ANSI_J: u16 = 0x26;
    pub const ANSI_QUOTE: u16 = 0x27;
    pub const ANSI_K: u16 = 0x28;
    pub const ANSI_SEMICOLON: u16 = 0x29;
    pub const ANSI_BACKSLASH: u16 = 0x2A;
    pub const ANSI_COMMA: u16 = 0x2B;
    pub const ANSI_SLASH: u16 = 0x2C;
    pub const ANSI_N: u16 = 0x2D;
    pub const ANSI_M: u16 = 0x2E;
    pub const ANSI_PERIOD: u16 = 0x2F;
    pub const TAB: u16 = 0x30;
    pub const SPACE: u16 = 0x31;
    pub const ANSI_GRAVE: u16 = 0x32;
    pub const DELETE: u16 = 0x33;
    pub const ESCAPE: u16 = 0x35;
    pub const RIGHT_COMMAND: u16 = 0x36;
    pub const COMMAND: u16 = 0x37;
    pub const SHIFT: u16 = 0x38;
    pub const CAPS_LOCK: u16 = 0x39;
    pub const OPTION: u16 = 0x3A;
    pub const CONTROL: u16 = 0x3B;
    pub const RIGHT_SHIFT: u16 = 0x3C;
    pub const RIGHT_OPTION: u16 = 0x3D;
    pub const RIGHT_CONTROL: u16 = 0x3E;
    pub const FUNCTION: u16 = 0x3F;
    pub const F17: u16 = 0x40;
    pub const ANSI_KEYPAD_DECIMAL: u16 = 0x41;
    pub const ANSI_KEYPAD_MULTIPLY: u16 = 0x43;
    pub const ANSI_KEYPAD_PLUS: u16 = 0x45;
    pub const ANSI_KEYPAD_CLEAR: u16 = 0x47;
    pub const VOLUME_UP: u16 = 0x48;
    pub const VOLUME_DOWN: u16 = 0x49;
    pub const MUTE: u16 = 0x4A;
    pub const ANSI_KEYPAD_DIVIDE: u16 = 0x4B;
    pub const ANSI_KEYPAD_ENTER: u16 = 0x4C;
    pub const ANSI_KEYPAD_MINUS: u16 = 0x4E;
    pub const F18: u16 = 0x4F;
    pub const F19: u16 = 0x50;
    pub const ANSI_KEYPAD_EQUALS: u16 = 0x51;
    pub const ANSI_KEYPAD_0: u16 = 0x52;
    pub const ANSI_KEYPAD_1: u16 = 0x53;
    pub const ANSI_KEYPAD_2: u16 = 0x54;
    pub const ANSI_KEYPAD_3: u16 = 0x55;
    pub const ANSI_KEYPAD_4: u16 = 0x56;
    pub const ANSI_KEYPAD_5: u16 = 0x57;
    pub const ANSI_KEYPAD_6: u16 = 0x58;
    pub const ANSI_KEYPAD_7: u16 = 0x59;
    pub const F20: u16 = 0x5A;
    pub const ANSI_KEYPAD_8: u16 = 0x5B;
    pub const ANSI_KEYPAD_9: u16 = 0x5C;
    pub const JIS_YEN: u16 = 0x5D;
    pub const JIS_UNDERSCORE: u16 = 0x5E;
    pub const JIS_KEYPAD_COMMA: u16 = 0x5F;
    pub const F5: u16 = 0x60;
    pub const F6: u16 = 0x61;
    pub const F7: u16 = 0x62;
    pub const F3: u16 = 0x63;
    pub const F8: u16 = 0x64;
    pub const F9: u16 = 0x65;
    pub const JIS_EISU: u16 = 0x66;
    pub const F11: u16 = 0x67;
    pub const JIS_KANA: u16 = 0x68;
    pub const F13: u16 = 0x69;
    pub const F16: u16 = 0x6A;
    pub const F14: u16 = 0x6B;
    pub const F10: u16 = 0x6D;
    pub const CONTEXTUAL_MENU: u16 = 0x6E;
    pub const F12: u16 = 0x6F;
    pub const F15: u16 = 0x71;
    pub const HELP: u16 = 0x72;
    pub const HOME: u16 = 0x73;
    pub const PAGE_UP: u16 = 0x74;
    pub const FORWARD_DELETE: u16 = 0x75;
    pub const F4: u16 = 0x76;
    pub const END: u16 = 0x77;
    pub const F2: u16 = 0x78;
    pub const PAGE_DOWN: u16 = 0x79;
    pub const F1: u16 = 0x7A;
    pub const LEFT_ARROW: u16 = 0x7B;
    pub const RIGHT_ARROW: u16 = 0x7C;
    pub const DOWN_ARROW: u16 = 0x7D;
    pub const UP_ARROW: u16 = 0x7E;
    // Extended synthetic/media codes used by macOS HID/NSEvent bridge
    pub const BRIGHTNESS_DOWN: u16 = 0x91;
    pub const BRIGHTNESS_UP: u16 = 0x90;
    pub const MEDIA_PLAY_PAUSE: u16 = 0xA0;
    pub const MEDIA_NEXT: u16 = 0xA1;
    pub const MEDIA_PREV: u16 = 0xA2;
    pub const MEDIA_STOP: u16 = 0xA3;
    pub const EJECT: u16 = 0xA4;
    pub const MISSION_CONTROL: u16 = 0xA5;
    pub const LAUNCHPAD: u16 = 0xA6;
    pub const SPOTLIGHT: u16 = 0xA7;
}

static KEYSYM_TABLE: Lazy<HashMap<&'static str, KeysymEntry>> = Lazy::new(|| {
    let entries: &[(&'static str, KeysymEntry)] = &[
        // Lowercase ASCII letters (26)
        ("a", k(vk::ANSI_A)),
        ("b", k(vk::ANSI_B)),
        ("c", k(vk::ANSI_C)),
        ("d", k(vk::ANSI_D)),
        ("e", k(vk::ANSI_E)),
        ("f", k(vk::ANSI_F)),
        ("g", k(vk::ANSI_G)),
        ("h", k(vk::ANSI_H)),
        ("i", k(vk::ANSI_I)),
        ("j", k(vk::ANSI_J)),
        ("k", k(vk::ANSI_K)),
        ("l", k(vk::ANSI_L)),
        ("m", k(vk::ANSI_M)),
        ("n", k(vk::ANSI_N)),
        ("o", k(vk::ANSI_O)),
        ("p", k(vk::ANSI_P)),
        ("q", k(vk::ANSI_Q)),
        ("r", k(vk::ANSI_R)),
        ("s", k(vk::ANSI_S)),
        ("t", k(vk::ANSI_T)),
        ("u", k(vk::ANSI_U)),
        ("v", k(vk::ANSI_V)),
        ("w", k(vk::ANSI_W)),
        ("x", k(vk::ANSI_X)),
        ("y", k(vk::ANSI_Y)),
        ("z", k(vk::ANSI_Z)),
        // Uppercase ASCII letters (26)
        ("A", ks(vk::ANSI_A)),
        ("B", ks(vk::ANSI_B)),
        ("C", ks(vk::ANSI_C)),
        ("D", ks(vk::ANSI_D)),
        ("E", ks(vk::ANSI_E)),
        ("F", ks(vk::ANSI_F)),
        ("G", ks(vk::ANSI_G)),
        ("H", ks(vk::ANSI_H)),
        ("I", ks(vk::ANSI_I)),
        ("J", ks(vk::ANSI_J)),
        ("K", ks(vk::ANSI_K)),
        ("L", ks(vk::ANSI_L)),
        ("M", ks(vk::ANSI_M)),
        ("N", ks(vk::ANSI_N)),
        ("O", ks(vk::ANSI_O)),
        ("P", ks(vk::ANSI_P)),
        ("Q", ks(vk::ANSI_Q)),
        ("R", ks(vk::ANSI_R)),
        ("S", ks(vk::ANSI_S)),
        ("T", ks(vk::ANSI_T)),
        ("U", ks(vk::ANSI_U)),
        ("V", ks(vk::ANSI_V)),
        ("W", ks(vk::ANSI_W)),
        ("X", ks(vk::ANSI_X)),
        ("Y", ks(vk::ANSI_Y)),
        ("Z", ks(vk::ANSI_Z)),
        // Digits (10)
        ("0", k(vk::ANSI_0)),
        ("1", k(vk::ANSI_1)),
        ("2", k(vk::ANSI_2)),
        ("3", k(vk::ANSI_3)),
        ("4", k(vk::ANSI_4)),
        ("5", k(vk::ANSI_5)),
        ("6", k(vk::ANSI_6)),
        ("7", k(vk::ANSI_7)),
        ("8", k(vk::ANSI_8)),
        ("9", k(vk::ANSI_9)),
        // XKeysym punctuation & symbols (38)
        ("space", k(vk::SPACE)),
        ("Space", k(vk::SPACE)),
        ("nobreakspace", k(vk::SPACE)),
        ("exclam", ks(vk::ANSI_1)),
        ("quotedbl", ks(vk::ANSI_QUOTE)),
        ("numbersign", ks(vk::ANSI_3)),
        ("dollar", ks(vk::ANSI_4)),
        ("percent", ks(vk::ANSI_5)),
        ("ampersand", ks(vk::ANSI_7)),
        ("apostrophe", k(vk::ANSI_QUOTE)),
        ("quoteright", k(vk::ANSI_QUOTE)),
        ("parenleft", ks(vk::ANSI_9)),
        ("parenright", ks(vk::ANSI_0)),
        ("asterisk", ks(vk::ANSI_8)),
        ("plus", ks(vk::ANSI_EQUAL)),
        ("comma", k(vk::ANSI_COMMA)),
        ("minus", k(vk::ANSI_MINUS)),
        ("period", k(vk::ANSI_PERIOD)),
        ("slash", k(vk::ANSI_SLASH)),
        ("colon", ks(vk::ANSI_SEMICOLON)),
        ("semicolon", k(vk::ANSI_SEMICOLON)),
        ("less", ks(vk::ANSI_COMMA)),
        ("equal", k(vk::ANSI_EQUAL)),
        ("greater", ks(vk::ANSI_PERIOD)),
        ("question", ks(vk::ANSI_SLASH)),
        ("at", ks(vk::ANSI_2)),
        ("bracketleft", k(vk::ANSI_LEFT_BRACKET)),
        ("backslash", k(vk::ANSI_BACKSLASH)),
        ("bracketright", k(vk::ANSI_RIGHT_BRACKET)),
        ("asciicircum", ks(vk::ANSI_6)),
        ("underscore", ks(vk::ANSI_MINUS)),
        ("grave", k(vk::ANSI_GRAVE)),
        ("quoteleft", k(vk::ANSI_GRAVE)),
        ("braceleft", ks(vk::ANSI_LEFT_BRACKET)),
        ("bar", ks(vk::ANSI_BACKSLASH)),
        ("braceright", ks(vk::ANSI_RIGHT_BRACKET)),
        ("asciitilde", ks(vk::ANSI_GRAVE)),
        ("section", k(vk::ISO_SECTION)),
        // Literal single-char punctuation (32)
        (" ", k(vk::SPACE)),
        ("!", ks(vk::ANSI_1)),
        ("\"", ks(vk::ANSI_QUOTE)),
        ("#", ks(vk::ANSI_3)),
        ("$", ks(vk::ANSI_4)),
        ("%", ks(vk::ANSI_5)),
        ("&", ks(vk::ANSI_7)),
        ("'", k(vk::ANSI_QUOTE)),
        ("(", ks(vk::ANSI_9)),
        (")", ks(vk::ANSI_0)),
        ("*", ks(vk::ANSI_8)),
        (",", k(vk::ANSI_COMMA)),
        ("-", k(vk::ANSI_MINUS)),
        (".", k(vk::ANSI_PERIOD)),
        ("/", k(vk::ANSI_SLASH)),
        (":", ks(vk::ANSI_SEMICOLON)),
        (";", k(vk::ANSI_SEMICOLON)),
        ("<", ks(vk::ANSI_COMMA)),
        ("=", k(vk::ANSI_EQUAL)),
        (">", ks(vk::ANSI_PERIOD)),
        ("?", ks(vk::ANSI_SLASH)),
        ("@", ks(vk::ANSI_2)),
        ("[", k(vk::ANSI_LEFT_BRACKET)),
        ("\\", k(vk::ANSI_BACKSLASH)),
        ("]", k(vk::ANSI_RIGHT_BRACKET)),
        ("^", ks(vk::ANSI_6)),
        ("_", ks(vk::ANSI_MINUS)),
        ("`", k(vk::ANSI_GRAVE)),
        ("{", ks(vk::ANSI_LEFT_BRACKET)),
        ("|", ks(vk::ANSI_BACKSLASH)),
        ("}", ks(vk::ANSI_RIGHT_BRACKET)),
        ("~", ks(vk::ANSI_GRAVE)),
        // Control, editing, and navigation keys (36)
        ("Return", k(vk::RETURN)),
        ("return", k(vk::RETURN)),
        ("Enter", k(vk::RETURN)),
        ("enter", k(vk::RETURN)),
        ("Linefeed", k(vk::RETURN)),
        ("Tab", k(vk::TAB)),
        ("tab", k(vk::TAB)),
        ("ISO_Left_Tab", ks(vk::TAB)),
        ("BackSpace", k(vk::DELETE)),
        ("Backspace", k(vk::DELETE)),
        ("backspace", k(vk::DELETE)),
        ("Escape", k(vk::ESCAPE)),
        ("escape", k(vk::ESCAPE)),
        ("Esc", k(vk::ESCAPE)),
        ("esc", k(vk::ESCAPE)),
        ("Delete", k(vk::FORWARD_DELETE)),
        ("delete", k(vk::FORWARD_DELETE)),
        ("ForwardDelete", k(vk::FORWARD_DELETE)),
        ("Insert", k(vk::HELP)),
        ("Help", k(vk::HELP)),
        ("Home", k(vk::HOME)),
        ("home", k(vk::HOME)),
        ("End", k(vk::END)),
        ("end", k(vk::END)),
        ("Page_Up", k(vk::PAGE_UP)),
        ("PageUp", k(vk::PAGE_UP)),
        ("Prior", k(vk::PAGE_UP)),
        ("Page_Down", k(vk::PAGE_DOWN)),
        ("PageDown", k(vk::PAGE_DOWN)),
        ("Next", k(vk::PAGE_DOWN)),
        ("Left", k(vk::LEFT_ARROW)),
        ("left", k(vk::LEFT_ARROW)),
        ("Up", k(vk::UP_ARROW)),
        ("up", k(vk::UP_ARROW)),
        ("Right", k(vk::RIGHT_ARROW)),
        ("right", k(vk::RIGHT_ARROW)),
        ("Down", k(vk::DOWN_ARROW)),
        ("down", k(vk::DOWN_ARROW)),
        ("Clear", k(vk::ANSI_KEYPAD_CLEAR)),
        ("Caps_Lock", k(vk::CAPS_LOCK)),
        ("CapsLock", k(vk::CAPS_LOCK)),
        ("Num_Lock", k(vk::ANSI_KEYPAD_CLEAR)),
        ("Scroll_Lock", k(vk::F14)),
        ("Menu", k(vk::CONTEXTUAL_MENU)),
        ("Print", k(vk::F13)),
        ("Sys_Req", k(vk::F13)),
        ("Pause", k(vk::F15)),
        ("Break", k(vk::F15)),
        ("Fn", k(vk::FUNCTION)),
        // Function keys F1..F20 (20)
        ("F1", k(vk::F1)),
        ("F2", k(vk::F2)),
        ("F3", k(vk::F3)),
        ("F4", k(vk::F4)),
        ("F5", k(vk::F5)),
        ("F6", k(vk::F6)),
        ("F7", k(vk::F7)),
        ("F8", k(vk::F8)),
        ("F9", k(vk::F9)),
        ("F10", k(vk::F10)),
        ("F11", k(vk::F11)),
        ("F12", k(vk::F12)),
        ("F13", k(vk::F13)),
        ("F14", k(vk::F14)),
        ("F15", k(vk::F15)),
        ("F16", k(vk::F16)),
        ("F17", k(vk::F17)),
        ("F18", k(vk::F18)),
        ("F19", k(vk::F19)),
        ("F20", k(vk::F20)),
        // Lowercase function key aliases (12)
        ("f1", k(vk::F1)),
        ("f2", k(vk::F2)),
        ("f3", k(vk::F3)),
        ("f4", k(vk::F4)),
        ("f5", k(vk::F5)),
        ("f6", k(vk::F6)),
        ("f7", k(vk::F7)),
        ("f8", k(vk::F8)),
        ("f9", k(vk::F9)),
        ("f10", k(vk::F10)),
        ("f11", k(vk::F11)),
        ("f12", k(vk::F12)),
        // Keypad / Numpad keys (33)
        ("KP_0", k(vk::ANSI_KEYPAD_0)),
        ("KP_1", k(vk::ANSI_KEYPAD_1)),
        ("KP_2", k(vk::ANSI_KEYPAD_2)),
        ("KP_3", k(vk::ANSI_KEYPAD_3)),
        ("KP_4", k(vk::ANSI_KEYPAD_4)),
        ("KP_5", k(vk::ANSI_KEYPAD_5)),
        ("KP_6", k(vk::ANSI_KEYPAD_6)),
        ("KP_7", k(vk::ANSI_KEYPAD_7)),
        ("KP_8", k(vk::ANSI_KEYPAD_8)),
        ("KP_9", k(vk::ANSI_KEYPAD_9)),
        ("KP_Decimal", k(vk::ANSI_KEYPAD_DECIMAL)),
        ("KP_Separator", k(vk::JIS_KEYPAD_COMMA)),
        ("KP_Divide", k(vk::ANSI_KEYPAD_DIVIDE)),
        ("KP_Multiply", k(vk::ANSI_KEYPAD_MULTIPLY)),
        ("KP_Subtract", k(vk::ANSI_KEYPAD_MINUS)),
        ("KP_Add", k(vk::ANSI_KEYPAD_PLUS)),
        ("KP_Enter", k(vk::ANSI_KEYPAD_ENTER)),
        ("KP_Equal", k(vk::ANSI_KEYPAD_EQUALS)),
        ("KP_Space", k(vk::SPACE)),
        ("KP_Tab", k(vk::TAB)),
        ("KP_Home", k(vk::HOME)),
        ("KP_Left", k(vk::LEFT_ARROW)),
        ("KP_Up", k(vk::UP_ARROW)),
        ("KP_Right", k(vk::RIGHT_ARROW)),
        ("KP_Down", k(vk::DOWN_ARROW)),
        ("KP_Prior", k(vk::PAGE_UP)),
        ("KP_Page_Up", k(vk::PAGE_UP)),
        ("KP_Next", k(vk::PAGE_DOWN)),
        ("KP_Page_Down", k(vk::PAGE_DOWN)),
        ("KP_End", k(vk::END)),
        ("KP_Begin", k(vk::ANSI_KEYPAD_5)),
        ("KP_Insert", k(vk::ANSI_KEYPAD_0)),
        ("KP_Delete", k(vk::FORWARD_DELETE)),
        // Media / XF86 / macOS hardware keys (19)
        ("XF86AudioRaiseVolume", k(vk::VOLUME_UP)),
        ("XF86AudioLowerVolume", k(vk::VOLUME_DOWN)),
        ("XF86AudioMute", k(vk::MUTE)),
        ("AudioVolumeUp", k(vk::VOLUME_UP)),
        ("AudioVolumeDown", k(vk::VOLUME_DOWN)),
        ("AudioMute", k(vk::MUTE)),
        ("XF86AudioPlay", k(vk::MEDIA_PLAY_PAUSE)),
        ("XF86AudioPause", k(vk::MEDIA_PLAY_PAUSE)),
        ("XF86AudioNext", k(vk::MEDIA_NEXT)),
        ("XF86AudioPrev", k(vk::MEDIA_PREV)),
        ("XF86AudioStop", k(vk::MEDIA_STOP)),
        ("XF86MonBrightnessUp", k(vk::BRIGHTNESS_UP)),
        ("XF86MonBrightnessDown", k(vk::BRIGHTNESS_DOWN)),
        ("XF86Eject", k(vk::EJECT)),
        ("XF86Search", k(vk::SPOTLIGHT)),
        ("XF86LaunchA", k(vk::MISSION_CONTROL)),
        ("XF86LaunchB", k(vk::LAUNCHPAD)),
        ("VolumeUp", k(vk::VOLUME_UP)),
        ("VolumeDown", k(vk::VOLUME_DOWN)),
        // International / JIS / ISO keys (10)
        ("ISO_Section", k(vk::ISO_SECTION)),
        ("yen", k(vk::JIS_YEN)),
        ("Yen", k(vk::JIS_YEN)),
        ("JIS_Underscore", k(vk::JIS_UNDERSCORE)),
        ("Eisu_toggle", k(vk::JIS_EISU)),
        ("Kanji", k(vk::JIS_KANA)),
        ("Henkan", k(vk::JIS_KANA)),
        ("Muhenkan", k(vk::JIS_EISU)),
        ("Hiragana_Katakana", k(vk::JIS_KANA)),
        ("Kana_Lock", k(vk::JIS_KANA)),
    ];

    let mut map = HashMap::with_capacity(entries.len());
    for &(name, entry) in entries {
        map.insert(name, entry);
    }
    map
});

/// Total number of registered non-modifier `XKeysym` entries.
pub fn supported_keysym_count() -> usize {
    KEYSYM_TABLE.len()
}

/// Look up a single non-modifier `XKeysym` returning `(macOS_virtual_keycode, needs_shift)`.
pub fn lookup_keysym(keysym: &str) -> Option<(u16, bool)> {
    KEYSYM_TABLE
        .get(keysym)
        .map(|entry| (entry.keycode, entry.needs_shift))
}

fn parse_modifier(token: &str) -> Option<MacModifiers> {
    match token.to_ascii_lowercase().as_str() {
        "shift" | "shift_l" | "shift_r" | "lshift" | "rshift" => Some(MacModifiers {
            shift: true,
            ..MacModifiers::empty()
        }),
        "control" | "control_l" | "control_r" | "ctrl" | "lctrl" | "rctrl" => Some(MacModifiers {
            control: true,
            ..MacModifiers::empty()
        }),
        "alt" | "alt_l" | "alt_r" | "lalt" | "ralt" | "option" | "option_l" | "option_r"
        | "opt" | "meta" | "meta_l" | "meta_r" => Some(MacModifiers {
            alternate: true,
            ..MacModifiers::empty()
        }),
        "super" | "super_l" | "super_r" | "command" | "command_l" | "command_r" | "cmd"
        | "lcmd" | "rcmd" | "hyper" | "hyper_l" | "hyper_r" | "win" | "gui" => Some(MacModifiers {
            command: true,
            ..MacModifiers::empty()
        }),
        _ => None,
    }
}

/// Parse a `+`-separated `XKeysym` chord string (e.g. `"Super+Shift+f"`, `"Ctrl+c"`, `"Return"`).
///
/// Rules:
/// - Whitespace around each `+`-separated token is trimmed.
/// - Rejects chords with 0 non-modifier keys or >1 non-modifier keys.
/// - Maps modifiers (`Shift`, `Control`, `Alternate`/`Option`, `Command`/`Super`) to `CGEventFlags`.
/// - Maps 250+ `XKeysym` keys to macOS virtual keycodes (`kVK_*`).
pub fn parse_key_chord(chord: &str) -> Result<ParsedKeyChord, KeyChordError> {
    let trimmed = chord.trim();
    if trimmed.is_empty() {
        return Err(KeyChordError::EmptyChord);
    }

    // Handle literal single "+" as the plus keysym.
    if trimmed == "+" {
        let entry = KEYSYM_TABLE["plus"];
        return Ok(ParsedKeyChord {
            keysym: "plus".to_string(),
            keycode: entry.keycode,
            modifiers: MacModifiers {
                shift: entry.needs_shift,
                ..MacModifiers::empty()
            },
        });
    }

    let mut modifiers = MacModifiers::empty();
    let mut main_key: Option<(String, KeysymEntry)> = None;

    for raw_token in trimmed.split('+') {
        let token = raw_token.trim();
        if token.is_empty() {
            return Err(KeyChordError::EmptyToken(chord.to_string()));
        }

        if let Some(m) = parse_modifier(token) {
            modifiers = modifiers.union(m);
            continue;
        }

        let entry = KEYSYM_TABLE
            .get(token)
            .copied()
            .ok_or_else(|| KeyChordError::UnknownKeysym(token.to_string()))?;

        if let Some((ref existing, _)) = main_key {
            return Err(KeyChordError::MultipleNonModifierKeys(
                chord.to_string(),
                existing.clone(),
                token.to_string(),
            ));
        }

        main_key = Some((token.to_string(), entry));
    }

    let (keysym, entry) = main_key.ok_or_else(|| KeyChordError::NoNonModifierKey(chord.to_string()))?;
    if entry.needs_shift {
        modifiers.shift = true;
    }

    Ok(ParsedKeyChord {
        keysym,
        keycode: entry.keycode,
        modifiers,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn supports_at_least_190_keysyms() {
        assert!(
            supported_keysym_count() >= 190,
            "expected >= 190 keysyms, got {}",
            supported_keysym_count()
        );
    }

    #[test]
    fn parses_chords_and_modifiers_to_macos_keycodes() {
        let cmd_shift_f = parse_key_chord(" Super + Shift + f ").unwrap();
        assert_eq!(cmd_shift_f.keycode, vk::ANSI_F);
        assert!(cmd_shift_f.modifiers.command);
        assert!(cmd_shift_f.modifiers.shift);
        assert!(!cmd_shift_f.modifiers.control);
        assert!(!cmd_shift_f.modifiers.alternate);
        assert_eq!(
            cmd_shift_f.cg_event_flags(),
            CG_EVENT_FLAG_MASK_COMMAND | CG_EVENT_FLAG_MASK_SHIFT
        );

        let ctrl_alt_del = parse_key_chord("Control_L+Option+Delete").unwrap();
        assert_eq!(ctrl_alt_del.keycode, vk::FORWARD_DELETE);
        assert_eq!(
            ctrl_alt_del.cg_event_flags(),
            CG_EVENT_FLAG_MASK_CONTROL | CG_EVENT_FLAG_MASK_ALTERNATE
        );

        let ret = parse_key_chord("Return").unwrap();
        assert_eq!(ret.keycode, vk::RETURN);
        assert_eq!(ret.cg_event_flags(), 0);

        let f12 = parse_key_chord("F12").unwrap();
        assert_eq!(f12.keycode, vk::F12);

        let kp_enter = parse_key_chord("KP_Enter").unwrap();
        assert_eq!(kp_enter.keycode, vk::ANSI_KEYPAD_ENTER);

        let exclam = parse_key_chord("exclam").unwrap();
        assert_eq!(exclam.keycode, vk::ANSI_1);
        assert!(exclam.modifiers.shift);
    }

    #[test]
    fn rejects_zero_or_multiple_non_modifier_keys() {
        assert!(matches!(
            parse_key_chord(""),
            Err(KeyChordError::EmptyChord)
        ));
        assert!(matches!(
            parse_key_chord("Ctrl+Shift"),
            Err(KeyChordError::NoNonModifierKey(_))
        ));
        assert!(matches!(
            parse_key_chord("Super+a+b"),
            Err(KeyChordError::MultipleNonModifierKeys(_, _, _))
        ));
        assert!(matches!(
            parse_key_chord("a+b"),
            Err(KeyChordError::MultipleNonModifierKeys(_, _, _))
        ));
        assert!(matches!(
            parse_key_chord("Ctrl+NotARealKeysym"),
            Err(KeyChordError::UnknownKeysym(_))
        ));
    }
}
