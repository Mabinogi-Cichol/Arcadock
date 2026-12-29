pub(in crate::plugin) fn percent_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut encoded = String::with_capacity(bytes.len());
    for &byte in bytes {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            encoded.push(char::from(HEX[usize::from(byte >> 4)]));
            encoded.push(char::from(HEX[usize::from(byte & 0x0f)]));
        }
    }
    encoded
}

pub(super) fn redact_urls(message: &str) -> String {
    message
        .split_whitespace()
        .map(|word| {
            if word.contains("://") || word.contains('?') && word.contains('=') {
                "[redacted URL]"
            } else {
                word
            }
        })
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn redact_value(value: &mut serde_json::Value, secrets: &[String]) {
    use serde_json::Value;
    match value {
        Value::String(text) => *text = redact(text, secrets),
        Value::Array(items) => items
            .iter_mut()
            .for_each(|value| redact_value(value, secrets)),
        Value::Object(fields) => fields
            .values_mut()
            .for_each(|value| redact_value(value, secrets)),
        _ => {}
    }
}

pub(super) fn redact(message: &str, secrets: &[String]) -> String {
    let mut message = message.to_owned();
    for secret in secrets {
        message = message.replace(secret, "[redacted]");
    }
    message
}

pub(super) fn strip_tags(input: &str) -> String {
    let mut output = String::new();
    let mut rest = input;
    let mut hidden = None;
    while let Some(offset) = rest.find('<') {
        if hidden.is_none() {
            output.push_str(&rest[..offset]);
        }
        rest = &rest[offset + 1..];
        if let Some(comment) = rest.strip_prefix("!--") {
            let Some((_, tail)) = comment.split_once("-->") else {
                return decode_entities(&output);
            };
            rest = tail;
            continue;
        }
        let name_input = rest.strip_prefix('/').unwrap_or(rest);
        if !name_input
            .as_bytes()
            .first()
            .is_some_and(u8::is_ascii_alphabetic)
            && !rest.starts_with('!')
        {
            if hidden.is_none() {
                output.push('<');
            }
            continue;
        }
        let name_end = name_input
            .find(|ch: char| ch.is_ascii_whitespace() || matches!(ch, '/' | '>'))
            .unwrap_or(name_input.len());
        let name = &name_input[..name_end];
        let closing = rest.starts_with('/');
        if let Some(tag) = hidden {
            if !closing || !name.eq_ignore_ascii_case(tag) {
                continue;
            }
        }

        let mut quote = None;
        let end = rest.char_indices().find_map(|(index, ch)| {
            match quote {
                Some(delimiter) if delimiter == ch => quote = None,
                None if matches!(ch, '\'' | '"') => quote = Some(ch),
                None if ch == '>' => return Some(index),
                _ => {}
            }
            None
        });
        let Some(end) = end else {
            if hidden.is_none() {
                output.push('<');
                output.push_str(rest);
            }
            return decode_entities(&output);
        };
        rest = &rest[end + 1..];
        if hidden.is_some() {
            hidden = None;
        } else if !closing && name.eq_ignore_ascii_case("script") {
            hidden = Some("script");
        } else if !closing && name.eq_ignore_ascii_case("style") {
            hidden = Some("style");
        } else if name.eq_ignore_ascii_case("br")
            || (closing
                && ["p", "div", "li"]
                    .iter()
                    .any(|tag| name.eq_ignore_ascii_case(tag)))
        {
            output.push('\n');
        }
    }
    if hidden.is_none() {
        output.push_str(rest);
    }
    decode_entities(&output)
}

fn decode_entities(mut input: &str) -> String {
    let mut output = String::with_capacity(input.len());
    while let Some((prefix, rest)) = input.split_once('&') {
        output.push_str(prefix);
        let semicolon = rest
            .as_bytes()
            .iter()
            .take(12)
            .position(|byte| *byte == b';');
        if let Some(end) = semicolon {
            let entity = &rest[..end];
            let decoded = match entity {
                "amp" => Some('&'),
                "lt" => Some('<'),
                "gt" => Some('>'),
                "quot" => Some('"'),
                "apos" => Some('\''),
                "nbsp" => Some(' '),
                _ => entity.strip_prefix('#').and_then(|number| {
                    let (digits, radix) = number
                        .strip_prefix(['x', 'X'])
                        .map_or((number, 10), |hex| (hex, 16));
                    u32::from_str_radix(digits, radix)
                        .ok()
                        .and_then(char::from_u32)
                }),
            };
            if let Some(ch) = decoded {
                output.push(ch);
                input = &rest[end + 1..];
                continue;
            }
        }
        output.push('&');
        input = rest;
    }
    output.push_str(input);
    output
}
