use serde::{Deserialize, Serialize};
use sky_protocol::MouseButton;

// Standard Windows Virtual-Key Codes (`WinUser.h`).
pub const VK_BACK: u16 = 0x08;
pub const VK_TAB: u16 = 0x09;
pub const VK_CLEAR: u16 = 0x0C;
pub const VK_RETURN: u16 = 0x0D;
pub const VK_SHIFT: u16 = 0x10;
pub const VK_CONTROL: u16 = 0x11;
pub const VK_MENU: u16 = 0x12; // Alt
pub const VK_PAUSE: u16 = 0x13;
pub const VK_CAPITAL: u16 = 0x14;
pub const VK_ESCAPE: u16 = 0x1B;
pub const VK_SPACE: u16 = 0x20;
pub const VK_PRIOR: u16 = 0x21; // Page Up
pub const VK_NEXT: u16 = 0x22; // Page Down
pub const VK_END: u16 = 0x23;
pub const VK_HOME: u16 = 0x24;
pub const VK_LEFT: u16 = 0x25;
pub const VK_UP: u16 = 0x26;
pub const VK_RIGHT: u16 = 0x27;
pub const VK_DOWN: u16 = 0x28;
pub const VK_SNAPSHOT: u16 = 0x2C;
pub const VK_INSERT: u16 = 0x2D;
pub const VK_DELETE: u16 = 0x2E;
pub const VK_LWIN: u16 = 0x5B;
pub const VK_RWIN: u16 = 0x5C;
pub const VK_APPS: u16 = 0x5D;
pub const VK_NUMPAD0: u16 = 0x60;
pub const VK_NUMPAD1: u16 = 0x61;
pub const VK_NUMPAD2: u16 = 0x62;
pub const VK_NUMPAD3: u16 = 0x63;
pub const VK_NUMPAD4: u16 = 0x64;
pub const VK_NUMPAD5: u16 = 0x65;
pub const VK_NUMPAD6: u16 = 0x66;
pub const VK_NUMPAD7: u16 = 0x67;
pub const VK_NUMPAD8: u16 = 0x68;
pub const VK_NUMPAD9: u16 = 0x69;
pub const VK_MULTIPLY: u16 = 0x6A;
pub const VK_ADD: u16 = 0x6B;
pub const VK_SEPARATOR: u16 = 0x6C;
pub const VK_SUBTRACT: u16 = 0x6D;
pub const VK_DECIMAL: u16 = 0x6E;
pub const VK_DIVIDE: u16 = 0x6F;
pub const VK_F1: u16 = 0x70;
pub const VK_F2: u16 = 0x71;
pub const VK_F3: u16 = 0x72;
pub const VK_F4: u16 = 0x73;
pub const VK_F5: u16 = 0x74;
pub const VK_F6: u16 = 0x75;
pub const VK_F7: u16 = 0x76;
pub const VK_F8: u16 = 0x77;
pub const VK_F9: u16 = 0x78;
pub const VK_F10: u16 = 0x79;
pub const VK_F11: u16 = 0x7A;
pub const VK_F12: u16 = 0x7B;
pub const VK_F13: u16 = 0x7C;
pub const VK_F14: u16 = 0x7D;
pub const VK_F15: u16 = 0x7E;
pub const VK_F16: u16 = 0x7F;
pub const VK_F17: u16 = 0x80;
pub const VK_F18: u16 = 0x81;
pub const VK_F19: u16 = 0x82;
pub const VK_F20: u16 = 0x83;
pub const VK_F21: u16 = 0x84;
pub const VK_F22: u16 = 0x85;
pub const VK_F23: u16 = 0x86;
pub const VK_F24: u16 = 0x87;
pub const VK_NUMLOCK: u16 = 0x90;
pub const VK_SCROLL: u16 = 0x91;
pub const VK_LSHIFT: u16 = 0xA0;
pub const VK_RSHIFT: u16 = 0xA1;
pub const VK_LCONTROL: u16 = 0xA2;
pub const VK_RCONTROL: u16 = 0xA3;
pub const VK_LMENU: u16 = 0xA4;
pub const VK_RMENU: u16 = 0xA5;
pub const VK_VOLUME_MUTE: u16 = 0xAD;
pub const VK_VOLUME_DOWN: u16 = 0xAE;
pub const VK_VOLUME_UP: u16 = 0xAF;
pub const VK_MEDIA_NEXT_TRACK: u16 = 0xB0;
pub const VK_MEDIA_PREV_TRACK: u16 = 0xB1;
pub const VK_MEDIA_STOP: u16 = 0xB2;
pub const VK_MEDIA_PLAY_PAUSE: u16 = 0xB3;
pub const VK_OEM_1: u16 = 0xBA; // ;:
pub const VK_OEM_PLUS: u16 = 0xBB; // =+
pub const VK_OEM_COMMA: u16 = 0xBC; // ,<
pub const VK_OEM_MINUS: u16 = 0xBD; // -_
pub const VK_OEM_PERIOD: u16 = 0xBE; // .>
pub const VK_OEM_2: u16 = 0xBF; // /?
pub const VK_OEM_3: u16 = 0xC0; // `~
pub const VK_OEM_4: u16 = 0xDB; // [{
pub const VK_OEM_5: u16 = 0xDC; // \|
pub const VK_OEM_6: u16 = 0xDD; // ]}
pub const VK_OEM_7: u16 = 0xDE; // '"

pub const RIGHT_DOUBLE_CLICK_ERROR: &str = "right double click is not supported";

/// Supported Windows UIA secondary actions.
pub const VALID_SECONDARY_ACTIONS: &[&str] = &[
    "Raise",
    "Scroll Up",
    "Scroll Down",
    "Scroll Left",
    "Scroll Right",
    "Expand",
    "Collapse",
    "Scroll Into View",
];

/// Parsed Windows virtual-key chord (`modifiers` held while pressing `key`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyChord {
    pub modifiers: Vec<u16>,
    pub key: u16,
    pub requires_shift: bool,
    pub tokens: Vec<String>,
}

/// Split a key chord string on `+`, preserving a trailing or standalone `+` key (e.g. `Ctrl++`).
fn split_chord_tokens(chord: &str) -> Vec<String> {
    let trimmed = chord.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    if trimmed == "+" {
        return vec!["+".to_string()];
    }

    let mut tokens = Vec::new();
    let mut current = String::new();
    let chars: Vec<char> = trimmed.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        if chars[i] == '+' {
            let tok = current.trim();
            if !tok.is_empty() {
                tokens.push(tok.to_string());
                current.clear();
                // Check for `Ctrl++` where the final `+` is the key itself.
                if i + 1 < chars.len() && chars[i + 1] == '+' && i + 2 == chars.len() {
                    tokens.push("+".to_string());
                    break;
                }
            } else {
                // Leading or consecutive `+` represents literal `+`.
                tokens.push("+".to_string());
            }
        } else {
            current.push(chars[i]);
        }
        i += 1;
    }

    let tail = current.trim();
    if !tail.is_empty() {
        tokens.push(tail.to_string());
    }
    tokens
}

fn is_modifier_vk(vk: u16) -> bool {
    matches!(
        vk,
        VK_CONTROL
            | VK_LCONTROL
            | VK_RCONTROL
            | VK_SHIFT
            | VK_LSHIFT
            | VK_RSHIFT
            | VK_MENU
            | VK_LMENU
            | VK_RMENU
            | VK_LWIN
            | VK_RWIN
    )
}

/// Lookup a single key token into `(vk_code, requires_shift)`.
pub fn lookup_virtual_key(token: &str) -> Result<(u16, bool), String> {
    let trimmed = token.trim();
    if trimmed.is_empty() {
        return Err("Key token cannot be empty".to_string());
    }

    // Exact single-character symbols first before case normalization.
    if trimmed.chars().count() == 1 {
        let ch = trimmed.chars().next().unwrap();
        match ch {
            'a'..='z' => return Ok(((ch.to_ascii_uppercase() as u16), false)),
            'A'..='Z' => return Ok((ch as u16, false)),
            '0'..='9' => return Ok((ch as u16, false)),
            ' ' => return Ok((VK_SPACE, false)),
            '-' => return Ok((VK_OEM_MINUS, false)),
            '_' => return Ok((VK_OEM_MINUS, true)),
            '=' => return Ok((VK_OEM_PLUS, false)),
            '+' => return Ok((VK_OEM_PLUS, true)),
            ',' => return Ok((VK_OEM_COMMA, false)),
            '<' => return Ok((VK_OEM_COMMA, true)),
            '.' => return Ok((VK_OEM_PERIOD, false)),
            '>' => return Ok((VK_OEM_PERIOD, true)),
            '/' => return Ok((VK_OEM_2, false)),
            '?' => return Ok((VK_OEM_2, true)),
            ';' => return Ok((VK_OEM_1, false)),
            ':' => return Ok((VK_OEM_1, true)),
            '\'' => return Ok((VK_OEM_7, false)),
            '"' => return Ok((VK_OEM_7, true)),
            '`' => return Ok((VK_OEM_3, false)),
            '~' => return Ok((VK_OEM_3, true)),
            '[' => return Ok((VK_OEM_4, false)),
            '{' => return Ok((VK_OEM_4, true)),
            '\\' => return Ok((VK_OEM_5, false)),
            '|' => return Ok((VK_OEM_5, true)),
            ']' => return Ok((VK_OEM_6, false)),
            '}' => return Ok((VK_OEM_6, true)),
            '!' => return Ok(('1' as u16, true)),
            '@' => return Ok(('2' as u16, true)),
            '#' => return Ok(('3' as u16, true)),
            '$' => return Ok(('4' as u16, true)),
            '%' => return Ok(('5' as u16, true)),
            '^' => return Ok(('6' as u16, true)),
            '&' => return Ok(('7' as u16, true)),
            '*' => return Ok(('8' as u16, true)),
            '(' => return Ok(('9' as u16, true)),
            ')' => return Ok(('0' as u16, true)),
            _ => {}
        }
    }

    let norm = trimmed
        .to_ascii_uppercase()
        .replace(['-', ' '], "_");

    // Function keys F1..F24
    if let Some(rest) = norm.strip_prefix('F') {
        if let Ok(num) = rest.parse::<u16>() {
            if (1..=24).contains(&num) {
                return Ok((VK_F1 + (num - 1), false));
            }
        }
    }

    // Numpad digits KP_0..KP_9, NUMPAD_0..NUMPAD_9, NUMPAD0..NUMPAD9
    if let Some(rest) = norm
        .strip_prefix("KP_")
        .or_else(|| norm.strip_prefix("NUMPAD_"))
        .or_else(|| norm.strip_prefix("NUMPAD"))
    {
        if rest.len() == 1 {
            if let Some(d) = rest.chars().next().and_then(|c| c.to_digit(10)) {
                return Ok((VK_NUMPAD0 + (d as u16), false));
            }
        }
    }

    let vk = match norm.as_str() {
        // Modifiers
        "CONTROL" | "CTRL" => VK_CONTROL,
        "LCONTROL" | "LCTRL" | "CONTROL_L" | "CTRL_L" => VK_LCONTROL,
        "RCONTROL" | "RCTRL" | "CONTROL_R" | "CTRL_R" => VK_RCONTROL,
        "SHIFT" => VK_SHIFT,
        "LSHIFT" | "SHIFT_L" => VK_LSHIFT,
        "RSHIFT" | "SHIFT_R" => VK_RSHIFT,
        "ALT" | "MENU" | "OPTION" => VK_MENU,
        "LALT" | "ALT_L" | "LMENU" => VK_LMENU,
        "RALT" | "ALT_R" | "RMENU" | "ALTGR" => VK_RMENU,
        "WIN" | "WINDOWS" | "SUPER" | "META" | "CMD" | "COMMAND" | "LWIN" | "SUPER_L"
        | "META_L" => VK_LWIN,
        "RWIN" | "SUPER_R" | "META_R" => VK_RWIN,

        // Enter / Tab / Space / Backspace / Escape
        "ENTER" | "RETURN" | "LINEFEED" | "KP_ENTER" | "NUMPAD_ENTER" => VK_RETURN,
        "TAB" | "ISO_LEFT_TAB" | "KP_TAB" => VK_TAB,
        "SPACE" | "SPACEBAR" | "KP_SPACE" => VK_SPACE,
        "BACKSPACE" | "BACK" => VK_BACK,
        "ESCAPE" | "ESC" => VK_ESCAPE,
        "CLEAR" => VK_CLEAR,

        // Navigation
        "PRIOR" | "PAGE_UP" | "PAGEUP" | "PGUP" | "KP_PRIOR" | "KP_PAGE_UP" => VK_PRIOR,
        "NEXT" | "PAGE_DOWN" | "PAGEDOWN" | "PGDN" | "KP_NEXT" | "KP_PAGE_DOWN" => VK_NEXT,
        "HOME" | "KP_HOME" => VK_HOME,
        "END" | "KP_END" => VK_END,
        "INSERT" | "INS" | "KP_INSERT" => VK_INSERT,
        "DELETE" | "DEL" | "KP_DELETE" => VK_DELETE,

        // Arrows
        "UP" | "ARROWUP" | "ARROW_UP" | "KP_UP" => VK_UP,
        "DOWN" | "ARROWDOWN" | "ARROW_DOWN" | "KP_DOWN" => VK_DOWN,
        "LEFT" | "ARROWLEFT" | "ARROW_LEFT" | "KP_LEFT" => VK_LEFT,
        "RIGHT" | "ARROWRIGHT" | "ARROW_RIGHT" | "KP_RIGHT" => VK_RIGHT,

        // Locks / System
        "CAPSLOCK" | "CAPS_LOCK" | "CAPITAL" => VK_CAPITAL,
        "NUMLOCK" | "NUM_LOCK" => VK_NUMLOCK,
        "SCROLLLOCK" | "SCROLL_LOCK" => VK_SCROLL,
        "PRINTSCREEN" | "PRINT_SCREEN" | "PRINT" | "SNAPSHOT" | "SYSRQ" => VK_SNAPSHOT,
        "PAUSE" | "BREAK" => VK_PAUSE,
        "APPS" | "CONTEXTMENU" | "CONTEXT_MENU" => VK_APPS,

        // Numpad operators
        "KP_ADD" | "NUMPAD_ADD" | "NUMPADADD" | "ADD" => VK_ADD,
        "KP_SUBTRACT" | "NUMPAD_SUBTRACT" | "NUMPADSUBTRACT" | "SUBTRACT" => VK_SUBTRACT,
        "KP_MULTIPLY" | "NUMPAD_MULTIPLY" | "NUMPADMULTIPLY" | "MULTIPLY" => VK_MULTIPLY,
        "KP_DIVIDE" | "NUMPAD_DIVIDE" | "NUMPADDIVIDE" | "DIVIDE" => VK_DIVIDE,
        "KP_DECIMAL" | "NUMPAD_DECIMAL" | "NUMPADDECIMAL" | "DECIMAL" => VK_DECIMAL,
        "KP_SEPARATOR" | "SEPARATOR" => VK_SEPARATOR,

        // Punctuation names (X11 + Windows aliases)
        "MINUS" | "HYPHEN" | "UNDERSCORE" => {
            return Ok((VK_OEM_MINUS, norm == "UNDERSCORE"));
        }
        "EQUAL" | "EQUALS" | "PLUS" => {
            return Ok((VK_OEM_PLUS, norm == "PLUS"));
        }
        "COMMA" | "LESS" => {
            return Ok((VK_OEM_COMMA, norm == "LESS"));
        }
        "PERIOD" | "DOT" | "GREATER" => {
            return Ok((VK_OEM_PERIOD, norm == "GREATER"));
        }
        "SLASH" | "QUESTION" => {
            return Ok((VK_OEM_2, norm == "QUESTION"));
        }
        "BACKSLASH" | "BAR" | "PIPE" => {
            return Ok((VK_OEM_5, norm != "BACKSLASH"));
        }
        "SEMICOLON" | "COLON" => {
            return Ok((VK_OEM_1, norm == "COLON"));
        }
        "APOSTROPHE" | "QUOTE" | "QUOTEDBL" | "SINGLEQUOTE" | "DOUBLEQUOTE" => {
            let shifted = matches!(norm.as_str(), "QUOTEDBL" | "DOUBLEQUOTE");
            return Ok((VK_OEM_7, shifted));
        }
        "GRAVE" | "BACKTICK" | "ASCIITILDE" | "TILDE" => {
            let shifted = matches!(norm.as_str(), "ASCIITILDE" | "TILDE");
            return Ok((VK_OEM_3, shifted));
        }
        "BRACKETLEFT" | "LBRACKET" | "LEFTBRACKET" | "BRACELEFT" => {
            return Ok((VK_OEM_4, norm == "BRACELEFT"));
        }
        "BRACKETRIGHT" | "RBRACKET" | "RIGHTBRACKET" | "BRACERIGHT" => {
            return Ok((VK_OEM_6, norm == "BRACERIGHT"));
        }

        // Media keys
        "VOLUME_MUTE" | "AUDIOMUTE" | "MUTE" => VK_VOLUME_MUTE,
        "VOLUME_DOWN" | "AUDIOLOWERVOLUME" => VK_VOLUME_DOWN,
        "VOLUME_UP" | "AUDIORAISEVOLUME" => VK_VOLUME_UP,
        "MEDIA_NEXT_TRACK" | "AUDIONEXT" => VK_MEDIA_NEXT_TRACK,
        "MEDIA_PREV_TRACK" | "AUDIOPREV" => VK_MEDIA_PREV_TRACK,
        "MEDIA_STOP" | "AUDIOSTOP" => VK_MEDIA_STOP,
        "MEDIA_PLAY_PAUSE" | "AUDIOPLAY" => VK_MEDIA_PLAY_PAUSE,

        _ => return Err(format!("Unsupported Windows virtual key: '{token}'")),
    };

    Ok((vk, false))
}

/// Parse a Windows/X11 key chord like `Ctrl+Shift+P`, `WIN+R`, `Alt+F4`, `Prior`, `ArrowDown`.
pub fn parse_key_chord(chord: &str) -> Result<KeyChord, String> {
    let tokens = split_chord_tokens(chord);
    if tokens.is_empty() {
        return Err("Key chord cannot be empty".to_string());
    }

    let mut modifiers = Vec::new();
    let requires_shift;

    for (idx, tok) in tokens.iter().enumerate() {
        let (vk, needs_shift) = lookup_virtual_key(tok)?;
        let is_last = idx + 1 == tokens.len();
        if !is_last {
            if !is_modifier_vk(vk) {
                return Err(format!(
                    "Non-modifier key '{tok}' cannot appear before the final key in chord '{chord}'"
                ));
            }
            if !modifiers.contains(&vk) {
                modifiers.push(vk);
            }
        } else {
            requires_shift = needs_shift;
            if needs_shift
                && !modifiers.iter().any(|m| matches!(*m, VK_SHIFT | VK_LSHIFT | VK_RSHIFT))
            {
                modifiers.push(VK_SHIFT);
            }
            return Ok(KeyChord {
                modifiers,
                key: vk,
                requires_shift,
                tokens,
            });
        }
    }

    Err(format!("Invalid key chord: '{chord}'"))
}

/// Virtual desktop bounds from `GetSystemMetrics(SM_XVIRTUALSCREEN..SM_CYVIRTUALSCREEN)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VirtualDesktopBounds {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

impl Default for VirtualDesktopBounds {
    fn default() -> Self {
        Self {
            left: 0,
            top: 0,
            width: 1920,
            height: 1080,
        }
    }
}

/// Coordinate mapping space between a captured screenshot image and Windows physical/virtual desktop space.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowsScreenshotSpace {
    pub screenshot_id: String,
    pub image_width: u32,
    pub image_height: u32,
    pub physical_origin_x: i32,
    pub physical_origin_y: i32,
    pub physical_width: u32,
    pub physical_height: u32,
    pub dpi_scale: f64,
}

impl WindowsScreenshotSpace {
    pub fn new(
        screenshot_id: impl Into<String>,
        image_width: u32,
        image_height: u32,
        physical_origin_x: i32,
        physical_origin_y: i32,
        physical_width: u32,
        physical_height: u32,
        dpi_scale: f64,
    ) -> Self {
        Self {
            screenshot_id: screenshot_id.into(),
            image_width,
            image_height,
            physical_origin_x,
            physical_origin_y,
            physical_width,
            physical_height,
            dpi_scale: if dpi_scale.is_finite() && dpi_scale > 0.0 {
                dpi_scale
            } else {
                1.0
            },
        }
    }

    /// Validate `(x, y)` lies within `[0..=image_width, 0..=image_height]` and map to physical screen pixels.
    pub fn map_to_physical(&self, x: f64, y: f64) -> Result<(i32, i32), String> {
        if !x.is_finite() || !y.is_finite() {
            return Err("Coordinates must be finite numbers".to_string());
        }
        if self.image_width == 0 || self.image_height == 0 {
            return Err("Screenshot space has zero dimensions".to_string());
        }
        let max_x = f64::from(self.image_width);
        let max_y = f64::from(self.image_height);
        if x < 0.0 || x > max_x || y < 0.0 || y > max_y {
            return Err(format!(
                "Coordinate ({x}, {y}) is outside screenshot bounds [0..{max_x}, 0..{max_y}]"
            ));
        }

        let scale_x = f64::from(self.physical_width) / max_x;
        let scale_y = f64::from(self.physical_height) / max_y;

        let phys_x = self.physical_origin_x + (x * scale_x).round() as i32;
        let phys_y = self.physical_origin_y + (y * scale_y).round() as i32;
        Ok((phys_x, phys_y))
    }

    /// Normalize a physical screen coordinate to Windows `MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK`
    /// range `[0..=65535]`.
    pub fn normalize_to_virtual_desktop(
        phys_x: i32,
        phys_y: i32,
        desktop: VirtualDesktopBounds,
    ) -> Result<(i32, i32), String> {
        if desktop.width <= 0 || desktop.height <= 0 {
            return Err("Virtual desktop bounds must have positive width and height".to_string());
        }

        let norm_x = if desktop.width <= 1 {
            0
        } else {
            (((phys_x - desktop.left) as f64) * 65535.0 / ((desktop.width - 1) as f64))
                .round()
                .clamp(0.0, 65535.0) as i32
        };

        let norm_y = if desktop.height <= 1 {
            0
        } else {
            (((phys_y - desktop.top) as f64) * 65535.0 / ((desktop.height - 1) as f64))
                .round()
                .clamp(0.0, 65535.0) as i32
        };

        Ok((norm_x, norm_y))
    }

    /// Map screenshot coordinates all the way to `[0..=65535]` virtual desktop normalized coordinates.
    pub fn map_to_virtual_desktop(
        &self,
        x: f64,
        y: f64,
        desktop: VirtualDesktopBounds,
    ) -> Result<(i32, i32), String> {
        let (px, py) = self.map_to_physical(x, y)?;
        Self::normalize_to_virtual_desktop(px, py, desktop)
    }
}

/// Build an exact Windows `CF_HTML` clipboard payload with 10-digit zero-padded UTF-8 byte offsets.
pub fn build_cf_html(html_fragment: &str) -> String {
    const HEADER_TEMPLATE_LEN: usize = "Version:1.0\r\n".len()
        + "StartHTML:0000000000\r\n".len()
        + "EndHTML:0000000000\r\n".len()
        + "StartFragment:0000000000\r\n".len()
        + "EndFragment:0000000000\r\n".len();
    const PREFIX: &str = "<html><body><!--StartFragment-->";
    const SUFFIX: &str = "<!--EndFragment--></body></html>";

    let start_html = HEADER_TEMPLATE_LEN;
    let start_fragment = start_html + PREFIX.len();
    let end_fragment = start_fragment + html_fragment.len();
    let end_html = end_fragment + SUFFIX.len();

    format!(
        "Version:1.0\r\n\
         StartHTML:{start_html:010}\r\n\
         EndHTML:{end_html:010}\r\n\
         StartFragment:{start_fragment:010}\r\n\
         EndFragment:{end_fragment:010}\r\n\
         {PREFIX}{html_fragment}{SUFFIX}"
    )
}

fn escape_html(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            _ => out.push(ch),
        }
    }
    out
}

fn render_inline_markdown(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;

    while i < bytes.len() {
        // Inline code: `code`
        if bytes[i] == b'`' {
            if let Some(rel_end) = input[i + 1..].find('`') {
                let code = &input[i + 1..i + 1 + rel_end];
                out.push_str("<code>");
                out.push_str(&escape_html(code));
                out.push_str("</code>");
                i += rel_end + 2;
                continue;
            }
        }

        // Bold: **text** or __text__
        if input[i..].starts_with("**") {
            if let Some(rel_end) = input[i + 2..].find("**") {
                let inner = &input[i + 2..i + 2 + rel_end];
                out.push_str("<strong>");
                out.push_str(&render_inline_markdown(inner));
                out.push_str("</strong>");
                i += rel_end + 4;
                continue;
            }
        }
        if input[i..].starts_with("__") {
            if let Some(rel_end) = input[i + 2..].find("__") {
                let inner = &input[i + 2..i + 2 + rel_end];
                out.push_str("<strong>");
                out.push_str(&render_inline_markdown(inner));
                out.push_str("</strong>");
                i += rel_end + 4;
                continue;
            }
        }

        // Strikethrough: ~~text~~
        if input[i..].starts_with("~~") {
            if let Some(rel_end) = input[i + 2..].find("~~") {
                let inner = &input[i + 2..i + 2 + rel_end];
                out.push_str("<del>");
                out.push_str(&render_inline_markdown(inner));
                out.push_str("</del>");
                i += rel_end + 4;
                continue;
            }
        }

        // Italic: *text*
        if bytes[i] == b'*' {
            if let Some(rel_end) = input[i + 1..].find('*') {
                if rel_end > 0 {
                    let inner = &input[i + 1..i + 1 + rel_end];
                    out.push_str("<em>");
                    out.push_str(&render_inline_markdown(inner));
                    out.push_str("</em>");
                    i += rel_end + 2;
                    continue;
                }
            }
        }

        // Link: [label](url)
        if bytes[i] == b'[' {
            if let Some(close_bracket) = input[i + 1..].find(']') {
                let after_bracket = i + 1 + close_bracket + 1;
                if input[after_bracket..].starts_with('(') {
                    if let Some(close_paren) = input[after_bracket + 1..].find(')') {
                        let label = &input[i + 1..i + 1 + close_bracket];
                        let url = &input[after_bracket + 1..after_bracket + 1 + close_paren];
                        out.push_str("<a href=\"");
                        out.push_str(&escape_html(url));
                        out.push_str("\">");
                        out.push_str(&render_inline_markdown(label));
                        out.push_str("</a>");
                        i = after_bracket + 1 + close_paren + 1;
                        continue;
                    }
                }
            }
        }

        let ch = input[i..].chars().next().unwrap();
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            other => out.push(other),
        }
        i += ch.len_utf8();
    }

    out
}

/// Convert Markdown into an HTML fragment for `paste` with `format: "md"`.
pub fn markdown_to_html(md: &str) -> String {
    markdown_to_html_inner(md)
}

fn markdown_to_html_inner(md: &str) -> String {
    let normalized = md.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized.lines().collect();
    let mut out = String::new();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        // Fenced code block
        if trimmed.starts_with("```") {
            i += 1;
            let mut code_lines = Vec::new();
            while i < lines.len() && !lines[i].trim().starts_with("```") {
                code_lines.push(lines[i]);
                i += 1;
            }
            if i < lines.len() {
                i += 1; // skip closing fence
            }
            out.push_str("<pre><code>");
            out.push_str(&escape_html(&code_lines.join("\n")));
            out.push_str("</code></pre>");
            continue;
        }

        // Headings (# .. ######)
        let hashes = trimmed.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) && trimmed.as_bytes().get(hashes) == Some(&b' ') {
            let content = trimmed[hashes + 1..].trim();
            out.push_str(&format!(
                "<h{hashes}>{}</h{hashes}>",
                render_inline_markdown(content)
            ));
            i += 1;
            continue;
        }

        // Blockquote
        if trimmed.starts_with("> ") || trimmed == ">" {
            let mut quote_lines = Vec::new();
            while i < lines.len() {
                let t = lines[i].trim();
                if let Some(rest) = t.strip_prefix("> ") {
                    quote_lines.push(render_inline_markdown(rest));
                    i += 1;
                } else if t == ">" {
                    quote_lines.push(String::new());
                    i += 1;
                } else {
                    break;
                }
            }
            out.push_str("<blockquote>");
            out.push_str(&quote_lines.join("<br/>"));
            out.push_str("</blockquote>");
            continue;
        }

        // Unordered list
        if trimmed.starts_with("- ") || trimmed.starts_with("* ") {
            out.push_str("<ul>");
            while i < lines.len() {
                let t = lines[i].trim();
                if let Some(rest) = t.strip_prefix("- ").or_else(|| t.strip_prefix("* ")) {
                    out.push_str("<li>");
                    out.push_str(&render_inline_markdown(rest));
                    out.push_str("</li>");
                    i += 1;
                } else {
                    break;
                }
            }
            out.push_str("</ul>");
            continue;
        }

        // Ordered list
        if is_ordered_list_item(trimmed).is_some() {
            out.push_str("<ol>");
            while i < lines.len() {
                let t = lines[i].trim();
                if let Some(rest) = is_ordered_list_item(t) {
                    out.push_str("<li>");
                    out.push_str(&render_inline_markdown(rest));
                    out.push_str("</li>");
                    i += 1;
                } else {
                    break;
                }
            }
            out.push_str("</ol>");
            continue;
        }

        // Paragraph
        let mut para = Vec::new();
        while i < lines.len() {
            let t = lines[i].trim();
            if t.is_empty()
                || t.starts_with("```")
                || t.starts_with("> ")
                || t.starts_with("- ")
                || t.starts_with("* ")
                || is_ordered_list_item(t).is_some()
                || (t.starts_with('#') && t.bytes().take_while(|&b| b == b'#').count() <= 6 && t.contains(' '))
            {
                break;
            }
            para.push(render_inline_markdown(t));
            i += 1;
        }
        out.push_str("<p>");
        out.push_str(&para.join("<br/>"));
        out.push_str("</p>");
    }

    out
}

fn is_ordered_list_item(line: &str) -> Option<&str> {
    let digits = line.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits == 0 {
        return None;
    }
    line[digits..].strip_prefix(". ")
}

/// Validate mouse button and click count (rejects right double-click with canonical error).
pub fn validate_click(button: MouseButton, click_count: u32) -> Result<(), String> {
    if click_count == 0 || click_count > 3 {
        return Err(format!("click_count must be between 1 and 3, got {click_count}"));
    }
    if button == MouseButton::Right && click_count >= 2 {
        return Err(RIGHT_DOUBLE_CLICK_ERROR.to_string());
    }
    Ok(())
}

/// Validate `scroll_element` `pages` parameter in `(0, 10]`.
pub fn validate_scroll_element_pages(pages: f64) -> Result<f64, String> {
    if !pages.is_finite() || pages <= 0.0 || pages > 10.0 {
        return Err(format!(
            "scroll_element pages must be in (0, 10], got {pages}"
        ));
    }
    Ok(pages)
}

/// Validate a Windows UIA secondary action name against the canonical 8-action set.
pub fn validate_secondary_action(action: &str) -> Result<&'static str, String> {
    let trimmed = action.trim();
    for &valid in VALID_SECONDARY_ACTIONS {
        if valid.eq_ignore_ascii_case(trimmed) {
            return Ok(valid);
        }
    }
    Err(format!(
        "Unsupported secondary action '{action}'. Expected one of: {}",
        VALID_SECONDARY_ACTIONS.join(", ")
    ))
}
