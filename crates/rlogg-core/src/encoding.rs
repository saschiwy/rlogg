//! Text encodings supported by rlogg and the encoding-aware newline scanner.

use serde::{Deserialize, Serialize};

/// Encoding of a log file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Encoding {
    /// UTF-8; invalid sequences are shown as U+FFFD.
    #[default]
    Utf8,
    /// UTF-16 little endian (typical for Windows tools).
    Utf16Le,
    /// UTF-16 big endian.
    Utf16Be,
    /// Windows-1252, a superset of Latin-1 in the printable range.
    Windows1252,
}

impl Encoding {
    /// All encodings, for UI selection.
    pub const ALL: [Encoding; 4] = [
        Encoding::Utf8,
        Encoding::Utf16Le,
        Encoding::Utf16Be,
        Encoding::Windows1252,
    ];

    /// Human-readable name.
    pub fn label(self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
            Encoding::Windows1252 => "Windows-1252 / Latin-1",
        }
    }

    /// Size of one code unit in bytes.
    pub fn unit(self) -> usize {
        match self {
            Encoding::Utf16Le | Encoding::Utf16Be => 2,
            Encoding::Utf8 | Encoding::Windows1252 => 1,
        }
    }

    /// Length of the byte order mark of this encoding if `prefix` starts with it.
    pub fn bom_len(self, prefix: &[u8]) -> usize {
        match self {
            Encoding::Utf8 if prefix.starts_with(&[0xEF, 0xBB, 0xBF]) => 3,
            Encoding::Utf16Le if prefix.starts_with(&[0xFF, 0xFE]) => 2,
            Encoding::Utf16Be if prefix.starts_with(&[0xFE, 0xFF]) => 2,
            _ => 0,
        }
    }

    /// Guess the encoding from the first bytes of a file.
    ///
    /// BOMs win; otherwise a high share of zero bytes at odd/even positions indicates UTF-16
    /// without BOM; otherwise invalid UTF-8 falls back to Windows-1252.
    pub fn detect(prefix: &[u8]) -> Encoding {
        if prefix.starts_with(&[0xEF, 0xBB, 0xBF]) {
            return Encoding::Utf8;
        }
        if prefix.starts_with(&[0xFF, 0xFE]) {
            return Encoding::Utf16Le;
        }
        if prefix.starts_with(&[0xFE, 0xFF]) {
            return Encoding::Utf16Be;
        }
        let sample = &prefix[..prefix.len().min(4096)];
        if sample.len() >= 4 {
            let pairs = sample.len() / 2;
            let zero_odd = sample
                .iter()
                .skip(1)
                .step_by(2)
                .filter(|b| **b == 0)
                .count();
            let zero_even = sample.iter().step_by(2).filter(|b| **b == 0).count();
            if zero_odd * 10 > pairs * 4 && zero_even * 10 < pairs {
                return Encoding::Utf16Le;
            }
            if zero_even * 10 > pairs * 4 && zero_odd * 10 < pairs {
                return Encoding::Utf16Be;
            }
        }
        match std::str::from_utf8(prefix) {
            Ok(_) => Encoding::Utf8,
            // A multi-byte character cut off at the end of the sample is fine.
            Err(e) if e.error_len().is_none() => Encoding::Utf8,
            Err(_) => Encoding::Windows1252,
        }
    }

    /// Decode bytes of one or more lines into a string. Never fails.
    pub fn decode(self, bytes: &[u8]) -> String {
        match self {
            Encoding::Utf8 => String::from_utf8_lossy(bytes).into_owned(),
            Encoding::Utf16Le => encoding_rs::UTF_16LE
                .decode_without_bom_handling(bytes)
                .0
                .into_owned(),
            Encoding::Utf16Be => encoding_rs::UTF_16BE
                .decode_without_bom_handling(bytes)
                .0
                .into_owned(),
            Encoding::Windows1252 => encoding_rs::WINDOWS_1252
                .decode_without_bom_handling(bytes)
                .0
                .into_owned(),
        }
    }

    /// Call `f` with the offset (relative to `buf`) just *after* every newline in `buf`.
    ///
    /// `buf` must start at a code unit boundary.
    pub fn for_each_line_end(self, buf: &[u8], mut f: impl FnMut(usize)) {
        match self {
            Encoding::Utf8 | Encoding::Windows1252 => {
                for pos in memchr::memchr_iter(b'\n', buf) {
                    f(pos + 1);
                }
            }
            Encoding::Utf16Le => {
                for pos in memchr::memchr_iter(b'\n', buf) {
                    if pos % 2 == 0 && buf.get(pos + 1) == Some(&0) {
                        f(pos + 2);
                    }
                }
            }
            Encoding::Utf16Be => {
                for pos in memchr::memchr_iter(b'\n', buf) {
                    if pos % 2 == 1 && buf[pos - 1] == 0 {
                        f(pos + 1);
                    }
                }
            }
        }
    }
}

/// Strip a trailing `\n` / `\r\n` (and stray `\r`) from a decoded line.
pub fn trim_line_end(s: &mut String) {
    while s.ends_with('\n') || s.ends_with('\r') {
        s.pop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utf16le(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(u16::to_le_bytes).collect()
    }

    fn utf16be(s: &str) -> Vec<u8> {
        s.encode_utf16().flat_map(u16::to_be_bytes).collect()
    }

    #[test]
    fn detects_boms() {
        assert_eq!(Encoding::detect(&[0xEF, 0xBB, 0xBF, b'a']), Encoding::Utf8);
        assert_eq!(Encoding::detect(&[0xFF, 0xFE, b'a', 0]), Encoding::Utf16Le);
        assert_eq!(Encoding::detect(&[0xFE, 0xFF, 0, b'a']), Encoding::Utf16Be);
    }

    #[test]
    fn detects_utf16_without_bom() {
        assert_eq!(
            Encoding::detect(&utf16le("hello world\n")),
            Encoding::Utf16Le
        );
        assert_eq!(
            Encoding::detect(&utf16be("hello world\n")),
            Encoding::Utf16Be
        );
    }

    #[test]
    fn detects_latin1_and_utf8() {
        assert_eq!(Encoding::detect("grüße".as_bytes()), Encoding::Utf8);
        assert_eq!(Encoding::detect(b"gr\xfc\xdfe"), Encoding::Windows1252);
        // truncated multi-byte char at the end of the sample
        let s = "abcä".as_bytes();
        assert_eq!(Encoding::detect(&s[..s.len() - 1]), Encoding::Utf8);
    }

    #[test]
    fn scans_newlines() {
        let mut ends = vec![];
        Encoding::Utf8.for_each_line_end(b"a\nbb\r\nc", |e| ends.push(e));
        assert_eq!(ends, vec![2, 6]);

        let buf = utf16le("a\nb\n");
        let mut ends = vec![];
        Encoding::Utf16Le.for_each_line_end(&buf, |e| ends.push(e));
        assert_eq!(ends, vec![4, 8]);

        // U+0A00 (bytes 00 0A in LE) must not be taken as newline
        let buf = utf16le("\u{0A00}x\n");
        let mut ends = vec![];
        Encoding::Utf16Le.for_each_line_end(&buf, |e| ends.push(e));
        assert_eq!(ends, vec![6]);

        let buf = utf16be("a\nb");
        let mut ends = vec![];
        Encoding::Utf16Be.for_each_line_end(&buf, |e| ends.push(e));
        assert_eq!(ends, vec![4]);
    }

    #[test]
    fn decodes() {
        assert_eq!(Encoding::Windows1252.decode(b"gr\xfc\xdfe"), "grüße");
        assert_eq!(Encoding::Utf16Le.decode(&utf16le("äb")), "äb");
        assert_eq!(Encoding::Utf8.decode(b"a\xffb"), "a\u{FFFD}b");
        let mut s = String::from("abc\r\n");
        trim_line_end(&mut s);
        assert_eq!(s, "abc");
    }
}
