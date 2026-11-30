//! Tiny hand-rolled JSON support.
//!
//! Only supports flat objects whose values are strings, e.g.
//! `{"command": "echo hi", "id": "..."}`. Anything more complex
//! (nested objects, arrays, numbers, bools, null) is rejected on parse.

use std::collections::HashMap;

/// Parse a flat JSON object of string->string into a map.
///
/// Returns `Err` with a short message if the input is not a flat
/// string-valued object.
pub fn parse_object(input: &str) -> Result<HashMap<String, String>, String> {
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut map = HashMap::new();

    skip_ws(bytes, &mut i);
    expect(bytes, &mut i, b'{')?;
    skip_ws(bytes, &mut i);

    // Empty object.
    if peek(bytes, i) == Some(b'}') {
        i += 1;
        skip_ws(bytes, &mut i);
        return done(bytes, i, map);
    }

    loop {
        skip_ws(bytes, &mut i);
        let key = parse_string(bytes, &mut i)?;
        skip_ws(bytes, &mut i);
        expect(bytes, &mut i, b':')?;
        skip_ws(bytes, &mut i);
        let value = parse_string(bytes, &mut i)?;
        map.insert(key, value);
        skip_ws(bytes, &mut i);

        match peek(bytes, i) {
            Some(b',') => {
                i += 1;
                continue;
            }
            Some(b'}') => {
                i += 1;
                break;
            }
            _ => return Err("expected ',' or '}'".to_string()),
        }
    }

    skip_ws(bytes, &mut i);
    done(bytes, i, map)
}

fn done(
    bytes: &[u8],
    i: usize,
    map: HashMap<String, String>,
) -> Result<HashMap<String, String>, String> {
    if i != bytes.len() {
        return Err("trailing characters after JSON object".to_string());
    }
    Ok(map)
}

fn parse_string(bytes: &[u8], i: &mut usize) -> Result<String, String> {
    expect(bytes, i, b'"')?;
    let mut out = String::new();
    loop {
        let c = *bytes.get(*i).ok_or("unterminated string")?;
        *i += 1;
        match c {
            b'"' => return Ok(out),
            b'\\' => {
                let e = *bytes.get(*i).ok_or("unterminated escape")?;
                *i += 1;
                match e {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'n' => out.push('\n'),
                    b't' => out.push('\t'),
                    b'r' => out.push('\r'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000C}'),
                    b'u' => {
                        let hex = bytes
                            .get(*i..*i + 4)
                            .ok_or("truncated \\u escape")?;
                        let code = u32::from_str_radix(
                            std::str::from_utf8(hex).map_err(|_| "bad \\u escape")?,
                            16,
                        )
                        .map_err(|_| "bad \\u escape")?;
                        *i += 4;
                        out.push(char::from_u32(code).ok_or("invalid unicode scalar")?);
                    }
                    _ => return Err("invalid escape".to_string()),
                }
            }
            // Multi-byte UTF-8 continuation bytes are copied through verbatim.
            _ => out.push(c as char),
        }
    }
}

fn skip_ws(bytes: &[u8], i: &mut usize) {
    while matches!(peek(bytes, *i), Some(b' ' | b'\t' | b'\n' | b'\r')) {
        *i += 1;
    }
}

fn expect(bytes: &[u8], i: &mut usize, want: u8) -> Result<(), String> {
    if peek(bytes, *i) == Some(want) {
        *i += 1;
        Ok(())
    } else {
        Err(format!("expected '{}'", want as char))
    }
}

fn peek(bytes: &[u8], i: usize) -> Option<u8> {
    bytes.get(i).copied()
}

/// Escape a string for embedding in JSON output.
fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\t' => out.push_str("\\t"),
            '\r' => out.push_str("\\r"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000C}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

/// Serialize a flat object (as ordered key/value pairs) into a JSON object string.
pub fn object_to_string(pairs: &[(&str, &str)]) -> String {
    let mut out = String::from("{");
    for (idx, (k, v)) in pairs.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push('"');
        out.push_str(&escape(k));
        out.push_str("\":\"");
        out.push_str(&escape(v));
        out.push('"');
    }
    out.push('}');
    out
}

/// Serialize a list of already-rendered JSON object strings into a JSON array.
pub fn array_to_string(objects: &[String]) -> String {
    let mut out = String::from("[");
    for (idx, obj) in objects.iter().enumerate() {
        if idx > 0 {
            out.push(',');
        }
        out.push_str(obj);
    }
    out.push(']');
    out
}
