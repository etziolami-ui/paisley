//! Generates the Rust and TypeScript types from `spec/paisley.wit`.
//!
//! `cargo run -p paisley-gen` writes them. With `--check` it only compares, and fails when they are stale.
//!
//! INDEX (find a section with `grep tag:NAME`)
//!   tag:MAIN        read the file, write or check the outputs
//!   tag:NAMES       kebab-case to Rust and TypeScript names, doc comments
//!   tag:RUST_TYPES  records, enums and variants, and how each becomes bytes
//!   tag:RUST_CALLS  the `Call` enum and the table the plugin process uses to convert arguments
//!   tag:TYPESCRIPT  the declarations plugin authors see
//!   tag:RUST_SDK    the functions Rust plugins call

use std::{fmt::Write, path::Path, process::ExitCode};
use wit_parser::{Docs, Function, Interface, Resolve, Type, TypeDef, TypeDefKind, TypeId};

/// Interfaces that hold messages. Every other interface is a part that plugins can call.
const MESSAGE_INTERFACES: [&str; 2] = ["messages", "plugin-process"];

// ==========================================================================================
// --- MAIN --- tag:MAIN
// ==========================================================================================

fn main() -> ExitCode {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let wit = std::fs::read_to_string(root.join("spec/paisley.wit")).expect("spec/paisley.wit is readable");
    let mut resolve = Resolve::default();
    if let Err(error) = resolve.push_source("paisley.wit", &wit) {
        eprintln!("spec/paisley.wit: {error:?}");
        return ExitCode::FAILURE;
    }
    let check = std::env::args().any(|argument| argument == "--check");
    let mut stale = false;
    for (path, text) in [
        ("crates/paisley-wire/src/generated.rs", rust(&resolve)),
        ("sdk/javascript/paisley.d.ts", typescript(&resolve)),
        ("sdk/rust/src/generated.rs", rust_sdk(&resolve)),
    ] {
        let path = root.join(path);
        if check {
            if std::fs::read_to_string(&path).ok().as_deref() != Some(&text) {
                eprintln!("{} is out of date. Run: cargo run -p paisley-gen", path.display());
                stale = true;
            }
        } else {
            std::fs::write(&path, text).expect("output is writable");
        }
    }
    if stale {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

fn interfaces(resolve: &Resolve, messages: bool) -> impl Iterator<Item = &Interface> {
    resolve.interfaces.iter().map(|(_, interface)| interface).filter(move |interface| {
        MESSAGE_INTERFACES.contains(&interface.name.as_deref().unwrap_or_default()) == messages
    })
}

// ==========================================================================================
// --- NAMES --- tag:NAMES
// ==========================================================================================

fn pascal(name: &str) -> String {
    name.split('-').map(|word| word[..1].to_uppercase() + &word[1..]).collect()
}

fn snake(name: &str) -> String {
    name.replace('-', "_")
}

fn camel(name: &str) -> String {
    let pascal = pascal(name);
    pascal[..1].to_lowercase() + &pascal[1..]
}

/// The permission named by a function's `Needs:` line.
fn needs(function: &Function) -> &str {
    let docs = function.docs.contents.as_deref().unwrap_or_default();
    docs.lines()
        .find_map(|line| line.trim().strip_prefix("Needs:"))
        .unwrap_or_else(|| panic!("{} has no \"Needs:\" line", function.name))
        .trim()
}

fn rust_docs(out: &mut String, docs: &Docs, indent: &str) {
    for line in docs.contents.as_deref().unwrap_or_default().trim_end().lines() {
        writeln!(out, "{}", format!("{indent}/// {line}").trim_end()).unwrap();
    }
}

fn typescript_docs(out: &mut String, docs: &Docs, indent: &str) {
    let text = docs.contents.as_deref().unwrap_or_default().trim_end();
    if text.is_empty() {
        return;
    }
    writeln!(out, "{indent}/**").unwrap();
    for line in text.lines() {
        writeln!(out, "{}", format!("{indent} * {}", line.replace("*/", "*\\/")).trim_end()).unwrap();
    }
    writeln!(out, "{indent} */").unwrap();
}

/// Follow `use` aliases to the type they name.
fn definition(resolve: &Resolve, mut id: TypeId) -> &TypeDef {
    while let TypeDefKind::Type(Type::Id(next)) = resolve.types[id].kind {
        id = next;
    }
    &resolve.types[id]
}

// ==========================================================================================
// --- RUST_TYPES --- tag:RUST_TYPES
// ==========================================================================================

fn rust(resolve: &Resolve) -> String {
    let mut out = String::from(
        "// Generated from spec/paisley.wit by `cargo run -p paisley-gen`. Do not edit.\n\n\
         use crate::{DecodeError, Function, Param, Reader, Ty, Wire};\n",
    );
    for interface in interfaces(resolve, true) {
        for (name, id) in &interface.types {
            rust_type(&mut out, resolve, name, &resolve.types[*id]);
        }
    }
    rust_calls(&mut out, resolve);
    out
}

fn rust_ty(resolve: &Resolve, ty: &Type) -> String {
    match ty {
        Type::Bool => "bool".into(),
        Type::U8 => "u8".into(),
        Type::U32 => "u32".into(),
        Type::U64 => "u64".into(),
        Type::F64 => "f64".into(),
        Type::String => "String".into(),
        Type::Id(id) => {
            let def = definition(resolve, *id);
            match (&def.name, &def.kind) {
                (Some(name), _) => pascal(name),
                (_, TypeDefKind::List(item)) => format!("Vec<{}>", rust_ty(resolve, item)),
                (_, TypeDefKind::Option(item)) => format!("Option<{}>", rust_ty(resolve, item)),
                (_, TypeDefKind::Result(result)) => {
                    let side = |ty: &Option<Type>| ty.as_ref().map_or("()".into(), |ty| rust_ty(resolve, ty));
                    format!("Result<{}, {}>", side(&result.ok), side(&result.err))
                }
                (_, kind) => panic!("paisley-gen doesn't support {}", kind.as_str()),
            }
        }
        other => panic!("paisley-gen doesn't support {other:?}"),
    }
}

fn rust_type(out: &mut String, resolve: &Resolve, name: &str, def: &TypeDef) {
    let rust_name = pascal(name);
    let mut encode = String::new();
    let mut decode = String::new();
    match &def.kind {
        TypeDefKind::Type(_) => return, // a `use`, already generated where it is defined
        TypeDefKind::Record(record) => {
            out.push('\n');
            rust_docs(out, &def.docs, "");
            writeln!(out, "#[derive(Clone, Debug, PartialEq)]\npub struct {rust_name} {{").unwrap();
            for field in &record.fields {
                rust_docs(out, &field.docs, "    ");
                let field_name = snake(&field.name);
                writeln!(out, "    pub {field_name}: {},", rust_ty(resolve, &field.ty)).unwrap();
                writeln!(encode, "        self.{field_name}.encode(out);").unwrap();
                writeln!(decode, "            {field_name}: Wire::decode(input)?,").unwrap();
            }
            out.push_str("}\n");
            decode = format!("        Ok({rust_name} {{\n{decode}        }})\n");
        }
        TypeDefKind::Enum(cases) => {
            out.push('\n');
            rust_docs(out, &def.docs, "");
            writeln!(out, "#[derive(Clone, Copy, Debug, PartialEq, Eq)]\npub enum {rust_name} {{").unwrap();
            for (tag, case) in cases.cases.iter().enumerate() {
                rust_docs(out, &case.docs, "    ");
                writeln!(out, "    {} = {tag},", pascal(&case.name)).unwrap();
                writeln!(decode, "            {tag} => Ok({rust_name}::{}),", pascal(&case.name)).unwrap();
            }
            out.push_str("}\n");
            let names = cases.cases.iter().map(|case| format!("\"{}\"", case.name)).collect::<Vec<_>>().join(", ");
            write!(
                out,
                "\nimpl {rust_name} {{\n    /// The names in `paisley.wit`, in the same order.\n    \
                 pub const NAMES: &'static [&'static str] = &[{names}];\n}}\n"
            )
            .unwrap();
            encode = "        out.push(*self as u8);\n".into();
            decode = tagged(&decode, name);
        }
        TypeDefKind::Variant(variant) => {
            out.push('\n');
            rust_docs(out, &def.docs, "");
            writeln!(out, "#[derive(Clone, Debug, PartialEq)]\npub enum {rust_name} {{").unwrap();
            for (tag, case) in variant.cases.iter().enumerate() {
                rust_docs(out, &case.docs, "    ");
                let case_name = pascal(&case.name);
                match &case.ty {
                    Some(ty) => {
                        writeln!(out, "    {case_name}({}),", rust_ty(resolve, ty)).unwrap();
                        writeln!(
                            encode,
                            "            {rust_name}::{case_name}(value) => {{\n                out.push({tag});\n                value.encode(out);\n            }}"
                        )
                        .unwrap();
                        writeln!(decode, "            {tag} => Ok({rust_name}::{case_name}(Wire::decode(input)?)),")
                            .unwrap();
                    }
                    None => {
                        writeln!(out, "    {case_name},").unwrap();
                        writeln!(encode, "            {rust_name}::{case_name} => out.push({tag}),").unwrap();
                        writeln!(decode, "            {tag} => Ok({rust_name}::{case_name}),").unwrap();
                    }
                }
            }
            out.push_str("}\n");
            encode = format!("        match self {{\n{encode}        }}\n");
            decode = tagged(&decode, name);
        }
        kind => panic!("paisley-gen doesn't support {}", kind.as_str()),
    }
    write!(
        out,
        "\nimpl Wire for {rust_name} {{\n    fn encode(&self, out: &mut Vec<u8>) {{\n{encode}    }}\n\n    \
         fn decode(input: &mut Reader) -> Result<Self, DecodeError> {{\n{decode}    }}\n}}\n"
    )
    .unwrap();
}

fn tagged(cases: &str, name: &str) -> String {
    format!(
        "        match u8::decode(input)? {{\n{cases}            _ => Err(DecodeError(\"unknown {name}\")),\n        }}\n"
    )
}

// ==========================================================================================
// --- RUST_CALLS --- tag:RUST_CALLS
// ==========================================================================================

fn rust_calls(out: &mut String, resolve: &Resolve) {
    let mut table = String::new();
    let mut cases = String::new();
    let mut decode = String::new();
    let mut permissions: Vec<&str> = Vec::new();
    for part in interfaces(resolve, false) {
        let part_name = part.name.as_deref().unwrap();
        for function in part.functions.values() {
            let case = pascal(part_name) + &pascal(&function.name);
            let name = format!("{}.{}", camel(part_name), camel(&function.name));
            let needs = needs(function);
            if !permissions.contains(&needs) {
                permissions.push(needs);
            }
            rust_docs(&mut cases, &function.docs, "    ");
            writeln!(cases, "    {case} {{").unwrap();
            let mut params = String::new();
            let mut fields = String::new();
            for param in &function.params {
                writeln!(cases, "        {}: {},", snake(&param.name), rust_ty(resolve, &param.ty)).unwrap();
                write!(
                    params,
                    "Param {{ name: \"{}\", ty: {} }}, ",
                    camel(&param.name),
                    descriptor(resolve, &param.ty)
                )
                .unwrap();
                writeln!(fields, "                {}: Wire::decode(input)?,", snake(&param.name)).unwrap();
            }
            cases.push_str("    },\n");
            let result = match &function.result {
                Some(ty) => format!("Some({})", descriptor(resolve, ty)),
                None => "None".into(),
            };
            writeln!(
                table,
                "    Function {{\n        part: \"{}\",\n        name: \"{}\",\n        full_name: \"{name}\",\n        \
                 needs: \"{needs}\",\n        params: &[{}],\n        result: {result},\n    }},",
                camel(part_name),
                camel(&function.name),
                params.trim_end_matches(", "),
            )
            .unwrap();
            writeln!(decode, "            \"{name}\" => Call::{case} {{\n{fields}            }},").unwrap();
        }
    }
    let permissions = permissions.iter().map(|name| format!("\"{name}\"")).collect::<Vec<_>>().join(", ");
    write!(
        out,
        "\n/// Every permission a plugin can ask for.\npub static PERMISSIONS: &[&str] = &[{permissions}];\n\n\
         /// Every call, with what the plugin process needs to convert its arguments.\npub static CALLS: &[Function] = &[\n{table}];\n\n\
         /// A call with its arguments decoded.\n#[derive(Clone, Debug, PartialEq)]\npub enum Call {{\n{cases}}}\n\n\
         impl Call {{\n    /// `None` when this version doesn't have a call with that name.\n    \
         pub fn decode(name: &str, arguments: &[u8]) -> Result<Option<Call>, DecodeError> {{\n        \
         let input = &mut Reader::new(arguments);\n        let call = match name {{\n{decode}            _ => return Ok(None),\n        }};\n        \
         input.finish()?;\n        Ok(Some(call))\n    }}\n}}\n"
    )
    .unwrap();
}

/// The same type as a value, for converting to and from JavaScript.
fn descriptor(resolve: &Resolve, ty: &Type) -> String {
    match ty {
        Type::Bool => "Ty::Bool".into(),
        Type::U32 => "Ty::U32".into(),
        Type::F64 => "Ty::F64".into(),
        Type::String => "Ty::String".into(),
        Type::Id(id) => match &definition(resolve, *id).kind {
            TypeDefKind::List(item) => format!("Ty::List(&{})", descriptor(resolve, item)),
            TypeDefKind::Option(item) => format!("Ty::Option(&{})", descriptor(resolve, item)),
            TypeDefKind::Record(record) => {
                let fields = record.fields.iter().map(|field| {
                    format!("Param {{ name: \"{}\", ty: {} }}", camel(&field.name), descriptor(resolve, &field.ty))
                });
                format!("Ty::Record(&[{}])", fields.collect::<Vec<_>>().join(", "))
            }
            kind => panic!("plugins can't be given {} yet", kind.as_str()),
        },
        other => panic!("plugins can't be given {other:?} yet"),
    }
}

// ==========================================================================================
// --- TYPESCRIPT --- tag:TYPESCRIPT
// ==========================================================================================

fn typescript(resolve: &Resolve) -> String {
    let mut permissions: Vec<&str> = Vec::new();
    let mut parts = String::new();
    for part in interfaces(resolve, false) {
        typescript_docs(&mut parts, &part.docs, "  ");
        writeln!(parts, "  const {}: {{", camel(part.name.as_deref().unwrap())).unwrap();
        for function in part.functions.values() {
            let needs = needs(function);
            if !permissions.contains(&needs) {
                permissions.push(needs);
            }
            typescript_docs(&mut parts, &function.docs, "    ");
            let params = function
                .params
                .iter()
                .map(|param| format!("{}: {}", camel(&param.name), typescript_ty(resolve, &param.ty)))
                .collect::<Vec<_>>()
                .join(", ");
            let result = function.result.as_ref().map_or("void".into(), |ty| typescript_ty(resolve, ty));
            writeln!(parts, "    {}({params}): Promise<{result}>;", camel(&function.name)).unwrap();
        }
        parts.push_str("  };\n");
    }
    let permissions = permissions.iter().map(|name| format!("\"{name}\"")).collect::<Vec<_>>().join(" | ");
    format!(
        "// Generated from spec/paisley.wit by `cargo run -p paisley-gen`. Do not edit.\n\n\
         /** What a plugin can ask to be allowed to do. */\nexport type Permission = {permissions};\n\n\
         /**\n * The first statement of every plugin is `export const plugin = {{ ... }}`, written out as plain values,\n \
         * so a browser can read it without running the plugin.\n */\n\
         export interface Plugin {{\n  /** Shown on the approval screen. */\n  name: string;\n  \
         /** Each one has to be approved by a person. */\n  needs?: Permission[];\n}}\n\n\
         declare global {{\n{parts}  /** Prints to the browser's log for this plugin. */\n  \
         const console: Record<\"log\" | \"info\" | \"debug\" | \"warn\" | \"error\", (...values: unknown[]) => void>;\n}}\n"
    )
}

fn typescript_ty(resolve: &Resolve, ty: &Type) -> String {
    match ty {
        Type::Bool => "boolean".into(),
        Type::U32 | Type::F64 => "number".into(),
        Type::String => "string".into(),
        Type::Id(id) => match &definition(resolve, *id).kind {
            TypeDefKind::List(item) => format!("{}[]", typescript_ty(resolve, item)),
            TypeDefKind::Option(item) => format!("{} | undefined", typescript_ty(resolve, item)),
            TypeDefKind::Record(record) => {
                let fields = record
                    .fields
                    .iter()
                    .map(|field| format!("{}: {}", camel(&field.name), typescript_ty(resolve, &field.ty)));
                format!("{{ {} }}", fields.collect::<Vec<_>>().join("; "))
            }
            kind => panic!("plugins can't be given {} yet", kind.as_str()),
        },
        other => panic!("plugins can't be given {other:?} yet"),
    }
}

// ==========================================================================================
// --- RUST_SDK --- tag:RUST_SDK
// ==========================================================================================

fn rust_sdk(resolve: &Resolve) -> String {
    let mut out = String::from("// Generated from spec/paisley.wit by `cargo run -p paisley-gen`. Do not edit.\n");
    for part in interfaces(resolve, false) {
        let part_name = part.name.as_deref().unwrap();
        out.push('\n');
        rust_docs(&mut out, &part.docs, "");
        writeln!(out, "pub mod {} {{\n    use crate::{{call, Answer}};\n    use paisley_wire::Wire;", snake(part_name))
            .unwrap();
        for function in part.functions.values() {
            out.push('\n');
            rust_docs(&mut out, &function.docs, "    ");
            let mut params = Vec::new();
            let mut encode = String::new();
            for param in &function.params {
                let name = snake(&param.name);
                let is_text_list = rust_ty(resolve, &param.ty) == "Vec<String>";
                let (ty, value) = match rust_ty(resolve, &param.ty).as_str() {
                    "String" => ("impl Into<String>".into(), format!("{name}.into()")),
                    _ if is_text_list => (
                        "&[impl AsRef<str>]".into(),
                        format!("{name}.iter().map(|item| item.as_ref().to_owned()).collect()"),
                    ),
                    ty => (ty.to_owned(), name.clone()),
                };
                params.push(format!("{name}: {ty}"));
                writeln!(encode, "        let {name}: {} = {value};", rust_ty(resolve, &param.ty)).unwrap();
                writeln!(encode, "        {name}.encode(&mut arguments);").unwrap();
            }
            let result = function.result.as_ref().map_or("()".into(), |ty| rust_ty(resolve, ty));
            writeln!(
                out,
                "    pub fn {}({}) -> Answer<{result}> {{\n        let mut arguments = Vec::new();\n{encode}        \
                 call(\"{}.{}\", &arguments)\n    }}",
                snake(&function.name),
                params.join(", "),
                camel(part_name),
                camel(&function.name),
            )
            .unwrap();
        }
        out.push_str("}\n");
    }
    out
}
