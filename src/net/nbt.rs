//! Just enough network NBT to send text components in the Configuration state,
//! where (since 1.20.3) they are NBT rather than JSON.

use serde_json::Value;

const TAG_END: u8 = 0;
const TAG_BYTE: u8 = 1;
const TAG_INT: u8 = 3;
const TAG_DOUBLE: u8 = 6;
const TAG_STRING: u8 = 8;
const TAG_LIST: u8 = 9;
const TAG_COMPOUND: u8 = 10;

/// Writes a JSON text component as nameless network NBT (type byte + payload).
pub fn write_text(v: &Value, out: &mut Vec<u8>) {
    match v {
        // A bare string is a valid text component.
        Value::String(s) => {
            out.push(TAG_STRING);
            string(s, out);
        }
        other => {
            out.push(TAG_COMPOUND);
            compound_payload(&as_object(other), out);
        }
    }
}

fn as_object(v: &Value) -> serde_json::Map<String, Value> {
    match v {
        Value::Object(m) => m.clone(),
        Value::String(s) => [("text".to_owned(), Value::String(s.clone()))]
            .into_iter()
            .collect(),
        other => [("text".to_owned(), Value::String(other.to_string()))]
            .into_iter()
            .collect(),
    }
}

fn compound_payload(m: &serde_json::Map<String, Value>, out: &mut Vec<u8>) {
    for (k, v) in m {
        let Some(tag) = tag_of(v) else { continue };
        out.push(tag);
        string(k, out);
        payload(v, out);
    }
    out.push(TAG_END);
}

fn tag_of(v: &Value) -> Option<u8> {
    Some(match v {
        Value::Null => return None,
        Value::Bool(_) => TAG_BYTE,
        Value::Number(n) if n.as_i64().is_some_and(|i| i32::try_from(i).is_ok()) => TAG_INT,
        Value::Number(_) => TAG_DOUBLE,
        Value::String(_) => TAG_STRING,
        Value::Array(_) => TAG_LIST,
        Value::Object(_) => TAG_COMPOUND,
    })
}

fn payload(v: &Value, out: &mut Vec<u8>) {
    match v {
        Value::Null => {}
        Value::Bool(b) => out.push(*b as u8),
        Value::Number(n) => match n.as_i64().and_then(|i| i32::try_from(i).ok()) {
            Some(i) => out.extend_from_slice(&i.to_be_bytes()),
            None => out.extend_from_slice(&n.as_f64().unwrap_or(0.0).to_be_bytes()),
        },
        Value::String(s) => string(s, out),
        Value::Array(items) => {
            // NBT lists are homogeneous: strings stay strings only if all are.
            if items.iter().all(Value::is_string) {
                out.push(TAG_STRING);
                out.extend_from_slice(&(items.len() as i32).to_be_bytes());
                items.iter().for_each(|i| payload(i, out));
            } else {
                out.push(TAG_COMPOUND);
                out.extend_from_slice(&(items.len() as i32).to_be_bytes());
                items
                    .iter()
                    .for_each(|i| compound_payload(&as_object(i), out));
            }
        }
        Value::Object(m) => compound_payload(m, out),
    }
}

/// u16 length + Java "modified UTF-8": NUL as C0 80, astral characters as surrogate pairs.
fn string(s: &str, out: &mut Vec<u8>) {
    let len_at = out.len();
    out.extend_from_slice(&[0, 0]);
    let mut units = [0u16; 2];
    for c in s.chars() {
        if c == '\0' {
            out.extend_from_slice(&[0xC0, 0x80]);
        } else if (c as u32) < 0x10000 {
            let mut b = [0u8; 4];
            out.extend_from_slice(c.encode_utf8(&mut b).as_bytes());
        } else {
            for &u in c.encode_utf16(&mut units).iter() {
                out.extend_from_slice(&[
                    0xE0 | (u >> 12) as u8,
                    0x80 | ((u >> 6) & 0x3F) as u8,
                    0x80 | (u & 0x3F) as u8,
                ]);
            }
        }
        // Strings longer than 65535 bytes are cut at a character boundary.
        if out.len() - len_at - 2 > u16::MAX as usize - 6 {
            break;
        }
    }
    let len = (out.len() - len_at - 2) as u16;
    out[len_at..len_at + 2].copy_from_slice(&len.to_be_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn plain_string() {
        let mut out = Vec::new();
        write_text(&json!("Hi"), &mut out);
        assert_eq!(out, [TAG_STRING, 0, 2, b'H', b'i']);
    }

    #[test]
    fn compound_with_list() {
        let mut out = Vec::new();
        write_text(
            &json!({"text": "", "extra": [{"text": "a", "bold": true}, "b"]}),
            &mut out,
        );
        let mut expected = vec![TAG_COMPOUND];
        // serde_json keeps keys sorted: "extra" before "text".
        expected.extend([TAG_LIST, 0, 5]);
        expected.extend(b"extra");
        expected.extend([TAG_COMPOUND, 0, 0, 0, 2]);
        expected.extend([TAG_BYTE, 0, 4]);
        expected.extend(b"bold");
        expected.push(1);
        expected.extend([TAG_STRING, 0, 4]);
        expected.extend(b"text");
        expected.extend([0, 1, b'a', TAG_END]);
        expected.extend([TAG_STRING, 0, 4]);
        expected.extend(b"text");
        expected.extend([0, 1, b'b', TAG_END]);
        expected.extend([TAG_STRING, 0, 4]);
        expected.extend(b"text");
        expected.extend([0, 0, TAG_END]);
        assert_eq!(out, expected);
    }

    #[test]
    fn modified_utf8() {
        let mut out = Vec::new();
        string("\0é😀", &mut out);
        assert_eq!(
            out,
            [
                0, 10, 0xC0, 0x80, 0xC3, 0xA9, 0xED, 0xA0, 0xBD, 0xED, 0xB8, 0x80
            ]
        );
    }
}
