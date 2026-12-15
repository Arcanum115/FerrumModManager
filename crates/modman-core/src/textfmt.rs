//! Small dependency-free helpers: XML text extraction (for OMM `modpack.xml`), base64, versions.

use std::cmp::Ordering;
use std::fmt;

// ---------------------------------------------------------------- XML

/// Unescape XML entities in element text.
pub fn xml_text(raw: &str) -> String {
    let t = raw.trim();
    if let Some(c) = t.strip_prefix("<![CDATA[").and_then(|x| x.strip_suffix("]]>")) {
        return c.to_string();
    }
    let mut out = String::with_capacity(t.len());
    let mut rest = t;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        let after = &rest[i..];
        if let Some(end) = after.find(';') {
            let ent = &after[1..end];
            let rep = match ent {
                "lt" => Some('<'),
                "gt" => Some('>'),
                "amp" => Some('&'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                e if e.starts_with("#x") => u32::from_str_radix(&e[2..], 16).ok().and_then(char::from_u32),
                e if e.starts_with('#') => e[1..].parse().ok().and_then(char::from_u32),
                _ => None,
            };
            if let Some(c) = rep {
                out.push(c);
                rest = &after[end + 1..];
                continue;
            }
        }
        out.push('&');
        rest = &after[1..];
    }
    out.push_str(rest);
    out
}

pub fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// Inner text of every `<tag ...>...</tag>` (case-insensitive tag name) in document order.
pub fn xml_all(doc: &str, tag: &str) -> Vec<String> {
    let lower = doc.to_ascii_lowercase();
    let open = format!("<{}", tag.to_ascii_lowercase());
    let close = format!("</{}>", tag.to_ascii_lowercase());
    let mut out = Vec::new();
    let mut pos = 0;
    while let Some(i) = lower[pos..].find(&open) {
        let start = pos + i;
        let after = start + open.len();
        // Make sure we matched the whole tag name.
        match lower.as_bytes().get(after) {
            Some(b'>') | Some(b' ') | Some(b'\t') | Some(b'\r') | Some(b'\n') | Some(b'/') => {}
            _ => {
                pos = after;
                continue;
            }
        }
        let Some(gt) = lower[after..].find('>') else { break };
        let content_start = after + gt + 1;
        if lower.as_bytes()[after + gt - 1] == b'/' {
            out.push(String::new()); // self-closing
            pos = content_start;
            continue;
        }
        let Some(ci) = lower[content_start..].find(&close) else { break };
        out.push(doc[content_start..content_start + ci].to_string());
        pos = content_start + ci + close.len();
    }
    out
}

pub fn xml_first(doc: &str, tag: &str) -> Option<String> {
    xml_all(doc, tag).into_iter().next()
}

// ---------------------------------------------------------------- base64

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn b64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [chunk[0], *chunk.get(1).unwrap_or(&0), *chunk.get(2).unwrap_or(&0)];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        out.push(B64[(n >> 18) as usize & 63] as char);
        out.push(B64[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { B64[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { B64[n as usize & 63] as char } else { '=' });
    }
    out
}

pub fn b64_decode(s: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut acc = 0u32;
    let mut bits = 0;
    for c in s.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            b' ' | b'\r' | b'\n' | b'\t' => continue,
            _ => return None,
        } as u32;
        acc = acc << 6 | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

/// Decode a `data:image/png;base64,....` URI (as used by OMM thumbnails).
pub fn decode_data_uri(uri: &str) -> Option<Vec<u8>> {
    let uri = uri.trim();
    let i = uri.find("base64,")?;
    b64_decode(&uri[i + 7..])
}

// ---------------------------------------------------------------- versions

/// A dotted numeric version such as `1.2.10`.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Version(pub Vec<u32>);

/// `1.0` equals `1`: trailing zeros do not matter.
impl PartialEq for Version {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == Ordering::Equal
    }
}

impl Eq for Version {}

impl Version {
    pub fn parse(s: &str) -> Option<Version> {
        let s = s.trim().trim_start_matches(['v', 'V']);
        if s.is_empty() || !s.as_bytes()[0].is_ascii_digit() {
            return None;
        }
        let parts: Option<Vec<u32>> = s.split('.').map(|p| p.parse().ok()).collect();
        parts.map(Version)
    }
}

impl Ord for Version {
    fn cmp(&self, other: &Self) -> Ordering {
        let n = self.0.len().max(other.0.len());
        for i in 0..n {
            let a = self.0.get(i).copied().unwrap_or(0);
            let b = other.0.get(i).copied().unwrap_or(0);
            match a.cmp(&b) {
                Ordering::Equal => {}
                o => return o,
            }
        }
        Ordering::Equal
    }
}

impl PartialOrd for Version {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let s: Vec<String> = self.0.iter().map(|n| n.to_string()).collect();
        write!(f, "{}", s.join("."))
    }
}

/// Split an identity like `My_Mod_v1.2` into core name `My_Mod` and version `1.2`.
/// Accepts `_v`, `-v` and ` v` separators (OMM uses `_v`).
pub fn parse_identity(id: &str) -> (String, Option<Version>) {
    let bytes = id.as_bytes();
    for (i, _) in id.match_indices(['v', 'V']).collect::<Vec<_>>().into_iter().rev() {
        if i == 0 || !matches!(bytes[i - 1], b'_' | b'-' | b' ') {
            continue;
        }
        if let Some(v) = Version::parse(&id[i + 1..]) {
            let core = id[..i - 1].to_string();
            if !core.is_empty() {
                return (core, Some(v));
            }
        }
    }
    (id.to_string(), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identity() {
        let (c, v) = parse_identity("My_Mod_v1.2");
        assert_eq!(c, "My_Mod");
        assert_eq!(v, Some(Version(vec![1, 2])));
        assert_eq!(parse_identity("vanilla").1, None);
        assert!(Version::parse("1.10").unwrap() > Version::parse("1.9").unwrap());
        assert_eq!(Version::parse("1.0").unwrap(), Version::parse("1").unwrap());
    }

    #[test]
    fn b64_roundtrip() {
        for s in [&b""[..], b"f", b"fo", b"foo", b"foob", b"hello world!"] {
            assert_eq!(b64_decode(&b64_encode(s)).unwrap(), s);
        }
    }

    #[test]
    fn xml() {
        let d = "<root><description>a &amp; b</description><dependencies><ident>X_v1</ident><ident>Y</ident></dependencies></root>";
        assert_eq!(xml_text(&xml_first(d, "description").unwrap()), "a & b");
        assert_eq!(xml_all(d, "ident"), vec!["X_v1", "Y"]);
    }
}
