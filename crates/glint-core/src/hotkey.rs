//! Parse hotkey strings like `"alt+space"` or `"cmd+shift+k"` into a macOS
//! virtual key code plus Carbon modifier mask (what `RegisterEventHotKey`
//! wants). Pure data, so it is testable off the main thread.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Hotkey {
    /// `kVK_*` virtual key code.
    pub key_code: u32,
    /// Carbon modifier mask (`cmdKey | optionKey | ...`).
    pub modifiers: u32,
}

pub const CMD: u32 = 1 << 8;
pub const SHIFT: u32 = 1 << 9;
pub const OPTION: u32 = 1 << 11;
pub const CONTROL: u32 = 1 << 12;

pub fn parse(spec: &str) -> Result<Hotkey, String> {
    let mut modifiers = 0;
    let mut key = None;
    for part in spec.split(['+', '-']).map(|p| p.trim().to_ascii_lowercase()) {
        match part.as_str() {
            "cmd" | "command" | "super" | "meta" | "⌘" => modifiers |= CMD,
            "shift" | "⇧" => modifiers |= SHIFT,
            "alt" | "opt" | "option" | "⌥" => modifiers |= OPTION,
            "ctrl" | "control" | "⌃" => modifiers |= CONTROL,
            "" => {}
            k => {
                if key.is_some() {
                    return Err(format!("hotkey {spec:?} has more than one non-modifier key"));
                }
                key = Some(key_code(k).ok_or_else(|| format!("unknown key {k:?} in hotkey {spec:?}"))?);
            }
        }
    }
    let key_code = key.ok_or_else(|| format!("hotkey {spec:?} has no key"))?;
    if modifiers == 0 && !(96..=122).contains(&key_code) {
        // Bare keys (other than F-keys) would swallow normal typing.
        return Err(format!("hotkey {spec:?} needs at least one modifier"));
    }
    Ok(Hotkey { key_code, modifiers })
}

fn key_code(k: &str) -> Option<u32> {
    Some(match k {
        "space" => 49,
        "return" | "enter" => 36,
        "tab" => 48,
        "esc" | "escape" => 53,
        "`" | "grave" | "backtick" => 50,
        ";" | "semicolon" => 41,
        "," | "comma" => 43,
        "/" | "slash" => 44,
        "." | "period" => 47,
        "'" | "quote" => 39,
        "\\" | "backslash" => 42,
        "[" => 33,
        "]" => 30,
        "=" | "equal" => 24,
        "minus" => 27,
        "a" => 0, "s" => 1, "d" => 2, "f" => 3, "h" => 4, "g" => 5, "z" => 6, "x" => 7,
        "c" => 8, "v" => 9, "b" => 11, "q" => 12, "w" => 13, "e" => 14, "r" => 15,
        "y" => 16, "t" => 17, "o" => 31, "u" => 32, "i" => 34, "p" => 35, "l" => 37,
        "j" => 38, "k" => 40, "n" => 45, "m" => 46,
        "1" => 18, "2" => 19, "3" => 20, "4" => 21, "5" => 23, "6" => 22, "7" => 26,
        "8" => 28, "9" => 25, "0" => 29,
        "f1" => 122, "f2" => 120, "f3" => 99, "f4" => 118, "f5" => 96, "f6" => 97,
        "f7" => 98, "f8" => 100, "f9" => 101, "f10" => 109, "f11" => 103, "f12" => 111,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses() {
        assert_eq!(parse("alt+space").unwrap(), Hotkey { key_code: 49, modifiers: OPTION });
        assert_eq!(parse("Cmd + Shift + K").unwrap(), Hotkey { key_code: 40, modifiers: CMD | SHIFT });
        assert_eq!(parse("f5").unwrap().key_code, 96);
        assert!(parse("space").is_err());
        assert!(parse("cmd+a+b").is_err());
        assert!(parse("cmd+wat").is_err());
    }
}
