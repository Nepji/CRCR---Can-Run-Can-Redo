use std::os::unix::ffi::OsStrExt;
use std::path::Path;
pub const PATH_PLACES: [&str; 10] = [
    "file", "files", "folder", "folders", "parent", "parents", "path", "program", "programs",
    "root",
];
/// `%XX` form of ADR 3.1.
pub fn encode(bytes: &[u8]) -> String {
    let mut text = String::new();
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            if c == '%' || c.is_ascii_control() {
                text += &format!("%{:02X}", u32::from(c));
            } else {
                text.push(c);
            }
        }
        for byte in chunk.invalid() {
            text += &format!("%{byte:02X}");
        }
    }
    text
}
pub fn encode_path(path: &Path) -> String {
    encode(path.as_os_str().as_bytes())
}
/// None if the text is not in the one canonical form.
pub fn decode(text: &str) -> Option<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut rest = text.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        if byte == b'%' {
            let hex = std::str::from_utf8(tail.get(..2)?).ok()?;
            bytes.push(u8::from_str_radix(hex, 16).ok()?);
            rest = &tail[2..];
        } else {
            bytes.push(byte);
            rest = tail;
        }
    }
    // The round trip refuses every other spelling.
    (!bytes.contains(&0) && encode(&bytes) == text).then_some(bytes)
}
/// The control and text-direction list of ADR 3.1.
pub fn is_unsafe(c: char) -> bool {
    // `is_control` is U+0000-001F and U+007F-009F.
    c.is_control()
        || matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}
/// Safe form for a screen, ADR 3.4.
pub fn show(bytes: &[u8]) -> String {
    let mut text = String::new();
    for chunk in bytes.utf8_chunks() {
        for c in chunk.valid().chars() {
            if c.is_ascii_control() {
                text += &format!("\\x{:02x}", u32::from(c));
            } else if is_unsafe(c) {
                text += &format!("\\u{{{:x}}}", u32::from(c));
            } else {
                text.push(c);
            }
        }
        for byte in chunk.invalid() {
            text += &format!("\\x{byte:02x}");
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsStr;

    const ENCODED: [(&[u8], &str); 7] = [
        (b"100% games", "100%25 games"),
        (b"a\nb", "a%0Ab"),
        (b"\x7F", "%7F"),
        (b"\xFF\x61", "%FFa"),
        (b"\xE2\x82", "%E2%82"),
        ("Ігри".as_bytes(), "Ігри"),
        ("\u{202e}".as_bytes(), "\u{202e}"),
    ];

    #[test]
    fn encodes() {
        for (bytes, text) in ENCODED {
            assert_eq!(encode(bytes), text);
        }
        assert_eq!(encode_path(Path::new("/a%b")), "/a%25b");
    }

    #[test]
    fn decodes_back() {
        for byte in 1..=255u8 {
            assert_eq!(decode(&encode(&[byte])), Some(vec![byte]), "{byte}");
        }
        for (bytes, text) in ENCODED {
            assert_eq!(decode(text).as_deref(), Some(bytes));
        }
    }

    #[test]
    fn refuses_other_forms() {
        for text in [
            "%41", "%0a", "%", "%2", "%G1", "%00", "%D0%86", "a\nb", "a\0b",
        ] {
            assert_eq!(decode(text), None, "{text:?}");
        }
    }

    #[test]
    fn matches_the_gui_cases() {
        let all: serde_json::Value =
            serde_json::from_str(include_str!("../gui/tests/names.json")).unwrap();
        let cases = all["shown"].as_array().unwrap();
        assert!(cases.len() > 20);
        for case in cases {
            let input = case["in"].as_str().unwrap();
            // As `texts::text` shows a value: only a path place is decoded.
            let decoded = case["path"]
                .as_bool()
                .unwrap()
                .then(|| decode(input))
                .flatten();
            if let Some(bytes) = &decoded {
                assert_eq!(encode(bytes), input);
                assert_eq!(encode_path(Path::new(OsStr::from_bytes(bytes))), input);
            }
            let shown = show(decoded.as_deref().unwrap_or(input.as_bytes()));
            assert_eq!(shown, case["out"].as_str().unwrap(), "{input:?}");
        }
    }

    #[test]
    fn shows_safely() {
        for (bytes, shown) in [
            (&b"\x1B\x5B\x32\x4A"[..], r"\x1b[2J"),
            (b"\n", r"\x0a"),
            (b"\x7F", r"\x7f"),
            (b"\xFF", r"\xff"),
            ("\u{202e}".as_bytes(), r"\u{202e}"),
            ("\u{85}".as_bytes(), r"\u{85}"),
            ("Ігри".as_bytes(), "Ігри"),
        ] {
            assert_eq!(show(bytes), shown);
        }
    }

    #[test]
    fn unsafe_list_edges() {
        for c in
            "\0\u{1f}\u{7f}\u{9f}\u{61c}\u{200e}\u{200f}\u{2028}\u{202e}\u{2066}\u{2069}".chars()
        {
            assert!(is_unsafe(c), "{c:?}");
        }
        for c in " ~\u{a0}\u{200d}\u{2027}\u{202f}\u{2065}\u{206a}".chars() {
            assert!(!is_unsafe(c), "{c:?}");
        }
    }
}
