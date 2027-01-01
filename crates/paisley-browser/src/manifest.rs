//! Reads what a plugin says about itself, without running it.
//!
//! In JavaScript and TypeScript that is `export const plugin = { ... }`. It has to be the first statement and hold only
//! plain values: strings, numbers, booleans, `null`, arrays and objects. A Wasm file has the same object as text, in a
//! custom section called `paisley`. Any browser, in any language, can then show what a plugin wants before running it.

use paisley_wire::PERMISSIONS;

#[derive(Clone, Debug, PartialEq)]
pub struct Manifest {
    pub name: String,
    pub needs: Vec<String>,
}

const NAME_LIMIT: usize = 80;
const FIELD_LIMIT: usize = 64;

impl Manifest {
    /// `file_name` ends in `.ts`, `.js` or `.wasm`.
    pub fn read(file_name: &str, source: &[u8]) -> Result<Manifest, String> {
        let ending = file_name.rsplit_once('.').map_or("", |(_, ending)| ending);
        let section = match ending {
            "ts" | "js" => None,
            "wasm" => Some(wasm_section(source)?),
            _ => return Err("the file name has to end in .ts, .js or .wasm".into()),
        };
        let text = std::str::from_utf8(section.unwrap_or(source)).map_err(|_| "it isn't UTF-8 text")?;
        let mut parser = Parser { rest: text.strip_prefix('\u{feff}').unwrap_or(text), whole: text };
        if section.is_some() {
            let value = parser.value(0)?;
            parser.space()?;
            return match value {
                Value::Object(fields) if parser.rest.is_empty() => Manifest::from_fields(fields),
                _ => Err("its `paisley` section has to be one object".into()),
            };
        }
        for word in ["export", "const", "plugin", "="] {
            parser.space()?;
            if !parser.word(word) {
                return Err("a plugin has to start with `export const plugin = { name: \"...\" }`".into());
            }
        }
        let Value::Object(fields) = parser.value(0)? else {
            return Err(parser.error("`plugin` has to be an object"));
        };
        Manifest::from_fields(fields)
    }

    fn from_fields(fields: Vec<(String, Value)>) -> Result<Manifest, String> {
        let mut manifest = Manifest { name: String::new(), needs: Vec::new() };
        for (key, value) in fields {
            match (key.as_str(), value) {
                ("name", Value::String(name)) => manifest.name = name,
                ("name", _) => return Err("`name` has to be a string".into()),
                ("needs", Value::Array(needs)) => {
                    for need in needs {
                        let Value::String(need) = need else {
                            return Err("`needs` has to be a list of strings".into());
                        };
                        if !PERMISSIONS.contains(&need.as_str()) {
                            return Err(format!("there is no permission called {need:?}"));
                        }
                        if !manifest.needs.contains(&need) {
                            manifest.needs.push(need);
                        }
                    }
                }
                ("needs", _) => return Err("`needs` has to be a list of strings".into()),
                // Refused rather than ignored, so a person never approves less than the plugin says it wants.
                (key, _) => return Err(format!("this version doesn't know the field {key:?}")),
            }
        }
        // The name goes on the approval screen, so it can't hide or rearrange the text around it.
        let name = manifest.name.trim();
        if name.is_empty() {
            return Err("`name` is missing".into());
        }
        if name.chars().count() > NAME_LIMIT {
            return Err(format!("`name` is longer than {NAME_LIMIT} characters"));
        }
        if name.chars().any(invisible) {
            return Err("`name` contains invisible characters".into());
        }
        manifest.name = name.into();
        Ok(manifest)
    }
}

/// Control characters, and the marks that reverse text or take up no space.
fn invisible(ch: char) -> bool {
    ch.is_control()
        || matches!(ch, '\u{ad}' | '\u{61c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
            | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}' | '\u{e0000}'..='\u{e007f}')
}

/// The custom section called `paisley`. A second one is refused, because browsers could disagree on which one counts.
fn wasm_section(module: &[u8]) -> Result<&[u8], String> {
    const CUT_SHORT: &str = "the Wasm file is cut short";
    let mut rest = module.strip_prefix(b"\0asm\x01\0\0\0").ok_or("it isn't a Wasm module")?;
    let mut found = None;
    while let Some((kind, after)) = rest.split_first() {
        rest = after;
        let mut section = counted(&mut rest).ok_or(CUT_SHORT)?;
        if *kind == 0 && counted(&mut section).ok_or(CUT_SHORT)? == b"paisley" && found.replace(section).is_some() {
            return Err("it has two `paisley` sections".into());
        }
    }
    found.ok_or_else(|| "it has no `paisley` section, which says what the plugin is".into())
}

/// Takes a LEB128 count and that many bytes.
fn counted<'a>(rest: &mut &'a [u8]) -> Option<&'a [u8]> {
    let mut count = 0_u64;
    for shift in (0..35).step_by(7) {
        let (byte, after) = rest.split_first()?;
        *rest = after;
        count |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            let (taken, after) = rest.split_at_checked(count.try_into().ok()?)?;
            *rest = after;
            return Some(taken);
        }
    }
    None
}

enum Value {
    Plain,
    String(String),
    Array(Vec<Value>),
    Object(Vec<(String, Value)>),
}

struct Parser<'a> {
    rest: &'a str,
    whole: &'a str,
}

impl Parser<'_> {
    fn error(&self, message: &str) -> String {
        let read = &self.whole[..self.whole.len() - self.rest.len()];
        format!("line {}: {message}", read.matches('\n').count() + 1)
    }

    fn eat(&mut self, token: &str) -> bool {
        let found = self.rest.strip_prefix(token);
        self.rest = found.unwrap_or(self.rest);
        found.is_some()
    }

    /// `token`, and not just the start of a longer name.
    fn word(&mut self, token: &str) -> bool {
        let next = self.rest.strip_prefix(token).map(|rest| rest.chars().next().unwrap_or(' '));
        let ends = !next.is_some_and(|ch| token != "=" && name_character(ch) || token == "=" && "=>".contains(ch));
        ends && self.eat(token)
    }

    fn space(&mut self) -> Result<(), String> {
        loop {
            self.rest = self.rest.trim_start();
            if self.eat("//") {
                self.rest = self.rest.find('\n').map_or("", |end| &self.rest[end..]);
            } else if self.rest.starts_with("/*") {
                let Some(end) = self.rest[2..].find("*/") else {
                    return Err(self.error("this comment never ends"));
                };
                self.rest = &self.rest[end + 4..];
            } else {
                return Ok(());
            }
        }
    }

    fn value(&mut self, depth: usize) -> Result<Value, String> {
        if depth > 8 {
            return Err(self.error("this is nested too deeply"));
        }
        self.space()?;
        if self.rest.starts_with(['"', '\'']) {
            return self.string().map(Value::String);
        }
        if self.eat("[") {
            let mut items = Vec::new();
            while !self.closes("]")? {
                items.push(self.value(depth + 1)?);
                self.comma("]")?;
            }
            return Ok(Value::Array(items));
        }
        if self.eat("{") {
            let mut fields: Vec<(String, Value)> = Vec::new();
            while !self.closes("}")? {
                if fields.len() == FIELD_LIMIT {
                    return Err(self.error("this object has too many fields"));
                }
                let key = if self.rest.starts_with(['"', '\'']) { self.string()? } else { self.name()? };
                self.space()?;
                if !self.eat(":") {
                    return Err(self.error("expected `:`"));
                }
                if fields.iter().any(|(other, _)| *other == key) {
                    return Err(self.error("this field is listed twice"));
                }
                fields.push((key, self.value(depth + 1)?));
                self.comma("}")?;
            }
            return Ok(Value::Object(fields));
        }
        let end = self.rest.find(|ch: char| !name_character(ch) && !"+-.".contains(ch)).unwrap_or(self.rest.len());
        let (word, rest) = self.rest.split_at(end);
        let number = word.starts_with(|ch: char| ch.is_ascii_digit() || ch == '-') && word.parse::<f64>().is_ok();
        if !number && !["true", "false", "null"].contains(&word) {
            return Err(self.error("only plain values are allowed in `plugin`"));
        }
        self.rest = rest;
        Ok(Value::Plain)
    }

    fn closes(&mut self, token: &str) -> Result<bool, String> {
        self.space()?;
        Ok(self.eat(token))
    }

    fn comma(&mut self, close: &str) -> Result<(), String> {
        self.space()?;
        if self.eat(",") || self.rest.starts_with(close) {
            Ok(())
        } else {
            Err(self.error(&format!("expected `,` or `{close}`")))
        }
    }

    fn name(&mut self) -> Result<String, String> {
        let end = self.rest.find(|ch: char| !name_character(ch)).unwrap_or(self.rest.len());
        let (name, rest) = self.rest.split_at(end);
        if name.is_empty() {
            return Err(self.error("expected a field name"));
        }
        self.rest = rest;
        Ok(name.into())
    }

    fn string(&mut self) -> Result<String, String> {
        let mut chars = self.rest.char_indices();
        let quote = chars.next().expect("the caller saw a quote").1;
        let mut text = String::new();
        while let Some((index, ch)) = chars.next() {
            match ch {
                _ if ch == quote => {
                    self.rest = &self.rest[index + 1..];
                    return Ok(text);
                }
                '\\' => match chars.next() {
                    Some((_, ch @ ('"' | '\'' | '\\' | '/'))) => text.push(ch),
                    _ => return Err(self.error("only \\\", \\' and \\\\ can be escaped here")),
                },
                '\n' | '\r' => break,
                _ => text.push(ch),
            }
        }
        Err(self.error("this string never ends"))
    }
}

fn name_character(ch: char) -> bool {
    ch.is_alphanumeric() || ch == '_' || ch == '$'
}

#[cfg(test)]
mod tests {
    fn read(source: &str) -> Result<super::Manifest, String> {
        super::Manifest::read("a.ts", source.as_bytes())
    }

    fn refused(source: &str, reason: &str) {
        let error = read(source).expect_err(source);
        assert!(error.contains(reason), "{source}\n  gave: {error}");
    }

    #[test]
    fn reads_plain_values() {
        let source = "\u{feff}// Hi\n/* there */ export const plugin = {\n  name: 'No \\'ads\\'', // the name\n  \"needs\": [\"requests:block\", 'requests:block',],\n};\nwhile (true) {}";
        let manifest = read(source).unwrap();
        assert_eq!(manifest.name, "No 'ads'");
        assert_eq!(manifest.needs, ["requests:block"]);
        assert!(read("export const plugin={name:\"é\"}").unwrap().needs.is_empty());
    }

    #[test]
    fn has_to_come_first() {
        for source in [
            "",
            "let x = 1; export const plugin = { name: 'a' }",
            "export const plugins = {}",
            "export const plugin == {}",
        ] {
            refused(source, "has to start with");
        }
    }

    #[test]
    fn computed_values_are_refused() {
        for value in [
            "`a`",
            "x",
            "f()",
            "'a' + 'b'",
            "...rest",
            "[...x]",
            "{ name() {} }",
            "{ ['name']: 'a' }",
            "{ get name() {} }",
        ] {
            assert!(read(&format!("export const plugin = {{ name: {value} }}")).is_err(), "{value}");
        }
        refused("export const plugin = 'a'", "has to be an object");
    }

    #[test]
    fn what_a_person_would_approve_is_all_there_is() {
        refused("export const plugin = { name: 'a', needs: ['cookies'] }", "no permission called \"cookies\"");
        refused("export const plugin = { name: 'a', sites: [] }", "doesn't know the field \"sites\"");
        refused("export const plugin = { name: 'a', name: 'b' }", "listed twice");
        refused("export const plugin = { name: ' ' }", "`name` is missing");
        refused("export const plugin = { name: 'safe\u{202e}kcab' }", "invisible");
        refused(&format!("export const plugin = {{ name: '{}' }}", "a".repeat(81)), "longer than 80");
    }

    #[test]
    fn broken_text_is_an_error_not_a_panic() {
        let source = "export const plugin = { name: 'é\\'', needs: ['requests:block'] /* x */ }";
        for (end, _) in source.char_indices() {
            let _ = read(&source[..end]);
        }
        refused(&format!("export const plugin = {}", "[".repeat(100_000)), "too deeply");
        refused("export const plugin = { name: 'a\n' }", "line 1: this string never ends");
    }

    /// Each field is compared with the ones before it, and this runs before anyone is asked.
    #[test]
    fn an_object_cant_hold_the_browser_up_with_fields() {
        let fields: String = (0..100).map(|n| format!("k{n}: 1, ")).collect();
        refused(&format!("export const plugin = {{ {fields}}}"), "too many fields");
    }

    #[test]
    fn wasm_files_carry_the_same_object() {
        let section = |name: &str, text: &str| {
            let mut bytes = vec![0, (1 + name.len() + text.len()) as u8, name.len() as u8];
            bytes.extend_from_slice(name.as_bytes());
            bytes.extend_from_slice(text.as_bytes());
            bytes
        };
        let read = |parts: &[Vec<u8>]| {
            let module = [b"\0asm\x01\0\0\0".to_vec(), parts.concat()].concat();
            for end in 0..module.len() {
                let _ = super::Manifest::read("a.wasm", &module[..end]);
            }
            super::Manifest::read("a.wasm", &module)
        };
        let good = section("paisley", "{ name : \"No doomscrolling\", needs : [\"requests:block\"] }");
        assert_eq!(read(&[section("name", "x"), good.clone()]).unwrap().needs, ["requests:block"]);
        assert!(read(&[good.clone(), good.clone()]).unwrap_err().contains("two `paisley` sections"));
        assert!(read(&[section("name", "x")]).unwrap_err().contains("no `paisley` section"));
        assert!(read(&[section("paisley", "{ name: 'a' } { name: 'b' }")]).unwrap_err().contains("one object"));
        assert!(super::Manifest::read("a.wasm", b"export").unwrap_err().contains("isn't a Wasm module"));
        assert!(super::Manifest::read("a.txt", b"").unwrap_err().contains("has to end in"));
    }
}
