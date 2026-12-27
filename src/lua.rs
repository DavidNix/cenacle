//! Isolated, resource-limited Lua chunks. The small C boundary catches Lua's
//! non-local errors. Neither user prompts nor event data are parsed as code.
use std::ffi::{CStr, c_char, c_int, c_void};
use std::ptr::NonNull;
use std::rc::Rc;
use std::slice;

use anyhow::{Context, Result, bail, ensure};
use serde_json::{Map, Value, json};

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Token {
    data: *const u8,
    len: usize,
    integer: i64,
    number: f64,
    kind: c_int,
}

impl Token {
    fn string(text: &str) -> Self {
        Self {
            data: text.as_ptr(),
            len: text.len(),
            kind: 4,
            ..Self::default()
        }
    }
}

unsafe extern "C" {
    fn cenacle_lua_new(
        source: *const u8,
        len: usize,
        error: *mut c_char,
        cap: usize,
    ) -> *mut c_void;
    fn cenacle_lua_free(vm: *mut c_void);
    fn cenacle_lua_call(
        vm: *mut c_void,
        name: *const c_char,
        input: *const Token,
        output: *mut Token,
        capacity: usize,
        error: *mut c_char,
        cap: usize,
    ) -> usize;
}

// Arrays have one token per element subtree. Objects alternate string keys
// with value subtrees. Pointers into the original JSON are read synchronously.
fn flatten(value: &Value, tokens: &mut Vec<Token>) -> Result<()> {
    ensure!(
        tokens.len() < 512 * 1024,
        "JSON event contains too many values"
    );
    let mut t = Token::default();
    match value {
        Value::Null => {}
        Value::Bool(b) => {
            t.kind = 1;
            t.integer = i64::from(*b);
        }
        Value::Number(n) => match n.as_i64() {
            Some(i) => {
                t.kind = 2;
                t.integer = i;
            }
            None => {
                t.kind = 3;
                t.number = n.as_f64().context("invalid JSON number")?;
            }
        },
        Value::String(s) => t = Token::string(s),
        Value::Array(a) => {
            tokens.push(Token {
                kind: 5,
                len: a.len(),
                ..t
            });
            for item in a {
                flatten(item, tokens)?;
            }
            return Ok(());
        }
        Value::Object(m) => {
            tokens.push(Token {
                kind: 6,
                len: m.len(),
                ..t
            });
            for (key, item) in m {
                tokens.push(Token::string(key));
                flatten(item, tokens)?;
            }
            return Ok(());
        }
    }
    tokens.push(t);
    Ok(())
}

// SAFETY: tokens and all referenced Lua strings must remain rooted in the VM
// until this function returns. Only called between Lua calls in Vm::run.
unsafe fn decode(tokens: &mut slice::Iter<'_, Token>) -> Result<Value> {
    let t = tokens.next().context("incomplete Lua result")?;
    Ok(match t.kind {
        0 => Value::Null,
        1 => Value::Bool(t.integer != 0),
        2 => Value::from(t.integer),
        3 => {
            ensure!(t.number.is_finite(), "non-finite Lua number");
            Value::from(t.number)
        }
        4 => {
            // SAFETY: the C collector retains the result, including its strings.
            let data = unsafe { slice::from_raw_parts(t.data, t.len) };
            Value::String(std::str::from_utf8(data)?.to_owned())
        }
        5 => {
            let mut items = Vec::with_capacity(t.len);
            for _ in 0..t.len {
                // SAFETY: subtrees share the parent result's lifetime.
                items.push(unsafe { decode(tokens)? });
            }
            Value::Array(items)
        }
        6 => {
            let mut fields = Map::new();
            for _ in 0..t.len {
                // SAFETY: keys and values share the parent result's lifetime.
                let (key, value) = unsafe { (decode(tokens)?, decode(tokens)?) };
                let Value::String(key) = key else {
                    bail!("invalid Lua key");
                };
                fields.insert(key, value);
            }
            Value::Object(fields)
        }
        _ => bail!("invalid Lua value"),
    })
}

fn diagnostic(buffer: &[c_char; 512]) -> String {
    // SAFETY: buffer is zero-initialized and the shim writes via snprintf.
    let msg = unsafe { CStr::from_ptr(buffer.as_ptr()) }.to_string_lossy();
    if msg.is_empty() {
        "could not allocate Lua VM".to_owned()
    } else {
        msg.into_owned()
    }
}

/// One immutable snapshot of a config file and its available modules.
/// Re-evaluate the same snapshot in a private VM per participating agent
/// so a shared factory or closure cannot leak state between responses.
pub struct Program {
    source: Value,
    metadata: Value,
}

pub struct Hooks {
    program: Rc<Program>,
    target: Value,
}

impl Program {
    pub fn load(source: Value) -> Result<Rc<Self>> {
        let metadata = Vm::new()?.run(c"config", &source)?;
        Ok(Rc::new(Self { source, metadata }))
    }

    pub fn metadata(&self) -> &Value {
        &self.metadata
    }

    pub fn hooks(self: &Rc<Self>, kind: &str, key: Value) -> Hooks {
        Hooks {
            program: Rc::clone(self),
            target: json!({"kind":kind, "key":key}),
        }
    }
}

impl Hooks {
    pub fn open(self) -> Result<Vm> {
        let mut vm = Vm::new()?;
        let metadata = vm.run(c"config", &self.program.source)?;
        ensure!(
            metadata == self.program.metadata,
            "Lua config produced inconsistent entries"
        );
        vm.run(c"select", &self.target)?;
        Ok(vm)
    }
}

pub struct Vm {
    state: NonNull<c_void>,
    output: Vec<Token>,
}

impl Vm {
    fn new() -> Result<Self> {
        let source = include_str!("runtime.lua");
        let mut error = [0; 512];
        // SAFETY: source and error buffer are live for the call. The compiler
        // retains no borrowed pointers. The state is uniquely owned on success.
        let raw = unsafe {
            cenacle_lua_new(
                source.as_ptr(),
                source.len(),
                error.as_mut_ptr(),
                error.len(),
            )
        };
        let state = NonNull::new(raw).with_context(|| diagnostic(&error))?;
        Ok(Self {
            state,
            output: Vec::with_capacity(16 * 1024),
        })
    }

    pub fn run(&mut self, name: &CStr, value: &Value) -> Result<Value> {
        let mut input = Vec::new();
        flatten(value, &mut input)?;
        let mut error = [0; 512];
        self.output.clear();
        // SAFETY: flatten emitted a complete tree backed by value. The VM writes
        // at most capacity tokens, then roots all output strings until reuse.
        unsafe {
            let len = cenacle_lua_call(
                self.state.as_ptr(),
                name.as_ptr(),
                input.as_ptr(),
                self.output.as_mut_ptr(),
                self.output.capacity(),
                error.as_mut_ptr(),
                error.len(),
            );
            ensure!(len != 0, "{}", diagnostic(&error));
            self.output.set_len(len);
            decode(&mut self.output.iter())
        }
    }
}

impl Drop for Vm {
    fn drop(&mut self) {
        // SAFETY: unique owner of a valid Lua state.
        unsafe { cenacle_lua_free(self.state.as_ptr()) }
    }
}

#[cfg(test)]
mod tests {
    use super::{Program, Vm};
    use serde_json::{Value, json};

    fn with_output(code: &str) -> Vm {
        let source =
            format!("return {{ test = {{ one = {{ output = function(event) {code} end }} }} }}");
        let program = Program::load(json!({"path":"test", "source":source, "modules":{}})).unwrap();
        program.hooks("test", json!("one")).open().unwrap()
    }

    #[test]
    fn events_are_data_and_vms_are_isolated() {
        let code = "n = (n or 0) + 1; return { n=n, item=event.items[1], raw=event.raw }";
        let data = json!({"items":[[true,false,3.25,-8]],"raw":"x\0' \" return os.exit() 🌙"});
        let mut vm = with_output(code);
        let result = vm.run(c"output", &data).unwrap();
        assert_eq!(result["item"], data["items"][0]);
        assert_eq!(result["raw"], data["raw"]);
        assert_eq!(vm.run(c"output", &data).unwrap()["n"], 2);
        assert_eq!(with_output(code).run(c"output", &data).unwrap()["n"], 1);
    }

    #[test]
    fn rejects_unbounded_and_unsupported_operations() {
        for (code, message) in [
            ("while true do end", "instruction limit"),
            ("local x='x'; for i=1,28 do x=x..x end; return x", "memory"),
            ("local x={}; x.self=x; return x", "recursive"),
            ("return { [2] = 1 }", "keys"),
            ("return {x=1/0}", "non-finite"),
        ] {
            let error = with_output(code).run(c"output", &Value::Null).unwrap_err();
            assert!(error.to_string().contains(message), "{error}");
        }
        let code = "return os or io or package or load or dofile or debug or pcall or print or _G or string.dump or ('').dump";
        assert!(
            with_output(code)
                .run(c"output", &Value::Null)
                .unwrap()
                .is_null()
        );
        assert!(Program::load(json!({"source":"\x1bLua","path":"test","modules":{}})).is_err());
    }

    use proptest::prelude::*;
    use serde_json::Map;

    fn lua_string() -> impl Strategy<Value = String> {
        prop_oneof![
            4 => any::<String>(),
            1 => prop::sample::select(vec![
                String::new(),
                "\0".to_owned(),
                "a\0b".to_owned(),
                "1".to_owned(),
                "0".to_owned(),
                "-1".to_owned(),
                "end".to_owned(),
                "return os.exit()".to_owned(),
                "'\"\\\n\t\r".to_owned(),
            ]),
        ]
    }

    fn lua_float() -> impl Strategy<Value = f64> {
        (prop::num::f64::NORMAL | prop::num::f64::SUBNORMAL | prop::num::f64::ZERO)
            .prop_map(|f| if f == 0.0 { 0.0 } else { f })
    }

    fn non_null_json_value() -> impl Strategy<Value = Value> {
        let leaf = prop_oneof![
            any::<bool>().prop_map(Value::Bool),
            any::<i64>().prop_map(Value::from),
            lua_float().prop_map(Value::from),
            lua_string().prop_map(Value::String),
        ];
        leaf.prop_recursive(5, 32, 6, |inner| {
            prop_oneof![
                prop::collection::vec(inner.clone(), 1..=6).prop_map(Value::Array),
                prop::collection::btree_map(lua_string(), inner, 0..=6)
                    .prop_map(|m| Value::Object(m.into_iter().collect())),
            ]
        })
    }

    fn any_json_value() -> impl Strategy<Value = Value> {
        let leaf = prop_oneof![
            Just(Value::Null),
            any::<bool>().prop_map(Value::Bool),
            any::<i64>().prop_map(Value::from),
            lua_float().prop_map(Value::from),
            lua_string().prop_map(Value::String),
        ];
        leaf.prop_recursive(5, 32, 6, |inner| {
            prop_oneof![
                prop::collection::vec(inner.clone(), 0..=6).prop_map(Value::Array),
                prop::collection::btree_map(lua_string(), inner, 0..=6)
                    .prop_map(|m| Value::Object(m.into_iter().collect())),
            ]
        })
    }

    fn safe_identifier() -> impl Strategy<Value = String> {
        "[a-zA-Z_][a-zA-Z0-9_]{0,12}".prop_filter("not a Lua keyword", |s| {
            !matches!(
                s.as_str(),
                "and"
                    | "break"
                    | "do"
                    | "else"
                    | "elseif"
                    | "end"
                    | "false"
                    | "for"
                    | "function"
                    | "goto"
                    | "if"
                    | "in"
                    | "local"
                    | "nil"
                    | "not"
                    | "or"
                    | "repeat"
                    | "return"
                    | "then"
                    | "true"
                    | "until"
                    | "while"
            )
        })
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn json_round_trip_through_lua_identity(value in prop_oneof![
            1 => Just(Value::Null),
            9 => non_null_json_value(),
        ]) {
            let mut vm = with_output("return event");
            let result = vm.run(c"output", &value).unwrap();
            prop_assert_eq!(result, value);
        }

        #[test]
        fn empty_arrays_and_null_object_fields_follow_lua_semantics(
            fields in prop::collection::btree_map(
                lua_string(),
                prop_oneof![Just(Value::Null), non_null_json_value()],
                0..=8,
            )
        ) {
            let mut vm = with_output("return event");
            let empty = vm.run(c"output", &Value::Array(Vec::new())).unwrap();
            prop_assert_eq!(empty, Value::Object(Map::new()));

            let input = Value::Object(fields.clone().into_iter().collect());
            let expected: Map<String, Value> = fields
                .into_iter()
                .filter(|(_, v)| !v.is_null())
                .collect();
            let mut vm = with_output("return event");
            let result = vm.run(c"output", &input).unwrap();
            prop_assert_eq!(result, Value::Object(expected));
        }

        #[test]
        fn arbitrary_json_never_panics_and_depth_limit_is_enforced(
            value in any_json_value(),
            depth in 49usize..=64,
            use_array in any::<bool>(),
        ) {
            let mut vm = with_output("return event");
            let _ = vm.run(c"output", &value);

            let mut deep = Value::from(1);
            for _ in 0..depth {
                deep = if use_array {
                    Value::Array(vec![deep])
                } else {
                    json!({ "a": deep })
                };
            }
            let mut vm = with_output("return event");
            let err = vm.run(c"output", &deep).unwrap_err();
            prop_assert!(
                err.to_string().contains("too large or recursive"),
                "unexpected error for depth {depth}: {err}"
            );
        }

        #[test]
        fn invalid_lua_tables_bytes_and_floats_are_rejected(
            sparse_index in 3i64..=500,
            non_pos_key in -100i64..=0,
            key in safe_identifier(),
            byte in 0x80u8..=0xff,
            non_finite_expr in prop::sample::select(vec!["0/0", "1/0", "-1/0"]),
        ) {
            let sparse_code = format!("return {{ [1] = 1, [{sparse_index}] = 1 }}");
            let err = with_output(&sparse_code).run(c"output", &Value::Null).unwrap_err();
            prop_assert!(err.to_string().contains("dense"), "{err}");

            let non_pos_code = format!("return {{ [{non_pos_key}] = 1 }}");
            let err = with_output(&non_pos_code).run(c"output", &Value::Null).unwrap_err();
            prop_assert!(err.to_string().contains("string keys"), "{err}");

            let mixed_code = format!("return {{ 1, {key} = 2 }}");
            let err = with_output(&mixed_code).run(c"output", &Value::Null).unwrap_err();
            prop_assert!(err.to_string().contains("dense"), "{err}");

            let bad_utf8_code = format!("return string.char({byte})");
            prop_assert!(with_output(&bad_utf8_code).run(c"output", &Value::Null).is_err());

            let float_code = format!("return {non_finite_expr}");
            let err = with_output(&float_code).run(c"output", &Value::Null).unwrap_err();
            prop_assert!(err.to_string().contains("non-finite"), "{err}");
        }
    }
}
