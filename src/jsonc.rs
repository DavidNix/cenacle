//! Blank comments and trailing commas without moving serde_json's error locations.
use anyhow::{Result, bail};
use serde::de::DeserializeOwned;

pub fn parse<T: DeserializeOwned>(input: &str) -> Result<T> {
    let mut bytes = input.trim_start_matches('\u{feff}').as_bytes().to_vec();
    let mut i = 0;
    let mut previous = None;
    while i < bytes.len() {
        let start = i;
        match bytes[i] {
            b'"' => {
                i += 1;
                while i < bytes.len() {
                    match bytes[i] {
                        b'\\' => i += 2,
                        b'"' => {
                            i += 1;
                            break;
                        }
                        _ => i += 1,
                    }
                }
            }
            b'/' if bytes.get(i + 1) == Some(&b'/') => {
                while i < bytes.len() && !matches!(bytes[i], b'\n' | b'\r') {
                    bytes[i] = b' ';
                    i += 1;
                }
                continue;
            }
            b'/' if bytes.get(i + 1) == Some(&b'*') => {
                let Some(len) = bytes[i + 2..].windows(2).position(|w| w == b"*/") else {
                    bail!("unterminated block comment at byte {i}");
                };
                i += len + 4;
                for byte in &mut bytes[start..i] {
                    if !matches!(*byte, b'\n' | b'\r') {
                        *byte = b' ';
                    }
                }
                continue;
            }
            b' ' | b'\t' | b'\n' | b'\r' => {
                i += 1;
                continue;
            }
            b',' if matches!(previous, Some((_, b'{' | b'[' | b','))) => {
                bail!("unexpected comma at byte {i}");
            }
            b'}' | b']' => {
                if let Some((pos, b',')) = previous {
                    bytes[pos] = b' ';
                }
                i += 1;
            }
            _ => i += 1,
        }
        previous = Some((start, bytes[start]));
    }
    Ok(serde_json::from_slice(&bytes)?)
}

#[cfg(test)]
mod tests {
    use super::parse;
    use serde_json::{Value, json};

    #[test]
    fn preserves_escaped_quotes_and_comment_markers_in_strings() {
        let input = r#"// header
        { "a": ["\"//", "https://a/💬", "/*b*/", "\\", /* end */ ], }"#;
        assert_eq!(
            parse::<Value>(input).unwrap(),
            json!({"a": ["\"//", "https://a/💬", "/*b*/", "\\"]})
        );
    }

    #[test]
    fn rejects_broken_comments_and_split_tokens() {
        for input in [
            "{} /*",
            "1/**/2",
            r#""\"#,
            "[1,,]",
            "{,}",
            "[,]",
            "true false",
        ] {
            assert!(parse::<Value>(input).is_err(), "{input}");
        }
    }
}
