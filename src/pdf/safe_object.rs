//! Makes objects safe for the `underskrift` incremental writer.
//!
//! That writer (0.1.4) copies the bytes of strings and names without escapes. A
//! string such as `a) b` would damage the file. Hexadecimal strings and `#xx` names
//! have the same meaning in PDF and need no escapes.

use lopdf::{Dictionary, Object, StringFormat};

pub fn make_safe(object: &Object) -> Object {
    match object {
        Object::String(bytes, _) => Object::String(bytes.clone(), StringFormat::Hexadecimal),
        Object::Name(name) => Object::Name(escape_name(name)),
        Object::Array(items) => Object::Array(items.iter().map(make_safe).collect()),
        Object::Dictionary(dict) => Object::Dictionary(safe_dictionary(dict)),
        Object::Stream(stream) => {
            let mut stream = stream.clone();
            stream.dict = safe_dictionary(&stream.dict);
            Object::Stream(stream)
        }
        other => other.clone(),
    }
}

fn safe_dictionary(dict: &Dictionary) -> Dictionary {
    let mut safe = Dictionary::new();
    for (key, value) in dict.iter() {
        safe.set(escape_name(key), make_safe(value));
    }
    safe
}

fn escape_name(name: &[u8]) -> Vec<u8> {
    let mut escaped = Vec::with_capacity(name.len());
    for &byte in name {
        if byte.is_ascii_graphic() && !b"#()<>[]{}/%".contains(&byte) {
            escaped.push(byte);
        } else {
            escaped.extend(format!("#{byte:02X}").bytes());
        }
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_become_hexadecimal_at_every_level() {
        let mut dict = Dictionary::new();
        dict.set("T", Object::Array(vec![Object::string_literal("a) \\ (b")]));
        let Object::Dictionary(safe) = make_safe(&Object::Dictionary(dict)) else {
            panic!("not a dictionary");
        };
        let item = &safe.get(b"T").unwrap().as_array().unwrap()[0];
        assert_eq!(
            *item,
            Object::String(b"a) \\ (b".to_vec(), StringFormat::Hexadecimal)
        );
    }

    #[test]
    fn names_escape_only_special_characters() {
        assert_eq!(escape_name(b"Helv-Bold.1"), b"Helv-Bold.1");
        assert_eq!(escape_name(b"A B#(/"), b"A#20B#23#28#2F");
    }
}
