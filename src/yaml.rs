//! Load one LibYAML document. Aliases share node IDs until we expand them
//! here, so we can bound recursive or exponential expansion before allocating.
use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr::NonNull;
use std::slice;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value};

#[repr(C)]
struct View {
    data: *const c_void,
    len: usize,
    kind: c_int,
}

#[repr(C)]
struct Pair {
    key: c_int,
    value: c_int,
}

unsafe extern "C" {
    fn cenacle_yaml_load(
        input: *const u8,
        size: usize,
        error: *mut c_char,
        capacity: usize,
    ) -> *mut c_void;
    fn cenacle_yaml_free(doc: *mut c_void);
    fn cenacle_yaml_node(doc: *mut c_void, index: c_int) -> View;
}

struct Document(NonNull<c_void>);

impl Drop for Document {
    fn drop(&mut self) {
        // SAFETY: load transferred ownership to this document exactly once.
        unsafe { cenacle_yaml_free(self.0.as_ptr()) }
    }
}

enum Node<'a> {
    Scalar(&'a str, bool),
    Sequence(&'a [c_int]),
    Mapping(&'a [Pair]),
}

impl Document {
    fn node(&self, index: c_int) -> Result<Node<'_>> {
        // SAFETY: the C shim exposes read-only slices into the live document.
        // Each kind specifies the element type and count. Pair matches
        // yaml_node_pair_t, and yaml_node_item_t is a C int.
        unsafe {
            let view = cenacle_yaml_node(self.0.as_ptr(), index);
            ensure!(!view.data.is_null(), "empty YAML document or missing node");
            Ok(match view.kind {
                1 | 2 => {
                    let bytes = slice::from_raw_parts(view.data.cast(), view.len);
                    Node::Scalar(std::str::from_utf8(bytes)?, view.kind == 1)
                }
                3 => Node::Sequence(slice::from_raw_parts(view.data.cast(), view.len)),
                4 => Node::Mapping(slice::from_raw_parts(view.data.cast(), view.len)),
                _ => bail!("unknown YAML node type"),
            })
        }
    }

    fn expand(&self, id: c_int, depth: usize, budget: &mut usize) -> Result<Value> {
        ensure!(depth < 64, "recursive alias or YAML nesting too deep");
        let node = self.node(id)?;
        let bytes = match node {
            Node::Scalar(text, _) => text.len(),
            _ => 0,
        };
        *budget = budget
            .checked_sub(64 + bytes)
            .context("expanded YAML is too large")?;
        let mut child = |id| self.expand(id, depth + 1, budget);
        Ok(match node {
            Node::Scalar(text, false) => Value::String(text.to_owned()),
            Node::Scalar(text, true) => match text {
                "" | "~" | "null" | "Null" | "NULL" => Value::Null,
                "true" | "True" | "TRUE" => Value::Bool(true),
                "false" | "False" | "FALSE" => Value::Bool(false),
                _ => Value::String(text.to_owned()),
            },
            Node::Sequence(items) => {
                Value::Array(items.iter().copied().map(child).collect::<Result<_>>()?)
            }
            Node::Mapping(pairs) => {
                let mut map = Map::new();
                let mut merge = None;
                for pair in pairs {
                    let Value::String(key) = child(pair.key)? else {
                        bail!("expected a string key in YAML mapping");
                    };
                    let value = child(pair.value)?;
                    if key == "<<" {
                        ensure!(merge.replace(value).is_none(), "duplicate YAML merge key");
                    } else {
                        ensure!(!map.contains_key(&key), "duplicate YAML key {key:?}");
                        map.insert(key, value);
                    }
                }
                if let Some(value) = merge {
                    let defaults = match value {
                        Value::Array(items) => items,
                        other => vec![other],
                    };
                    // Explicit fields win, then earlier maps in a merge sequence.
                    for item in defaults {
                        let Value::Object(defaults) = item else {
                            bail!("YAML merge expects a mapping or list of mappings");
                        };
                        for (key, value) in defaults {
                            map.entry(key).or_insert(value);
                        }
                    }
                }
                Value::Object(map)
            }
        })
    }
}

pub fn parse(text: &str) -> Result<Value> {
    let mut error = [0; 512];
    // SAFETY: the input and diagnostic buffer are valid for the duration
    // of the call. The parser copies all data used by the returned document.
    let raw =
        unsafe { cenacle_yaml_load(text.as_ptr(), text.len(), error.as_mut_ptr(), error.len()) };
    let Some(doc) = NonNull::new(raw) else {
        // SAFETY: error starts zeroed and the shim writes via snprintf.
        let message = unsafe { CStr::from_ptr(error.as_ptr()) }.to_string_lossy();
        bail!("could not load YAML: {message}");
    };
    let mut budget = 8 * 1024 * 1024;
    Document(doc).expand(1, 0, &mut budget)
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    #[test]
    fn expands_aliases_and_merge_lists_with_explicit_fields_first() {
        let value = super::parse(
            r#"
first: &first {command: tool run, writes: false}
second: &second {command: custom, instructions: 'true'}
copy: *first
merged:
  writes: true
  <<: [*first, *second]
"#,
        )
        .unwrap();
        assert_eq!(value["copy"], value["first"]);
        assert_eq!(
            value["merged"],
            json!({"command":"tool run","writes":true,"instructions":"true"})
        );
    }

    #[test]
    fn rejects_ambiguous_or_unbounded_documents() {
        for document in [
            "a: *unknown",
            "a: &a [*a]",
            "a: 1\na: 2",
            "a: [",
            "a: 1\n---\na: 2",
            "a: 1\n---\na: [",
            "a: {<<: scalar}",
        ] {
            assert!(super::parse(document).is_err(), "{document}");
        }
        let mut many = String::from("a: &a [x]\n");
        for (i, name) in ["b", "c", "d", "e", "f", "g"].iter().enumerate() {
            let last = b"abcdef"[i] as char;
            let refs = format!("*{last}, ").repeat(10);
            many.push_str(&format!("{name}: &{name} [{refs}]\n"));
        }
        assert!(
            super::parse(&many)
                .unwrap_err()
                .to_string()
                .contains("too large")
        );
    }
}
