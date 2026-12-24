// The `native` methods of the framework's Java and the Rust functions behind
// them. A method with no function ends the application at its first call. A
// function with no method is dead weight in every application.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

// The types of the arguments and of the answer, as Java writes them.
type Signature = Vec<String>;
type Natives = BTreeMap<String, Signature>;

fn sources(dir: &Path, extension: &str, found: &mut Vec<PathBuf>) {
    for entry in fs::read_dir(dir).expect("a source directory") {
        let path = entry.expect("a directory entry").path();
        if path.is_dir() {
            sources(&path, extension, found);
        } else if path.extension().is_some_and(|name| name == extension) {
            found.push(path);
        }
    }
}

fn texts(dir: &str, extension: &str) -> Vec<(String, String)> {
    let mut found = Vec::new();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join(dir);
    sources(&root, extension, &mut found);
    found
        .into_iter()
        .map(|path| {
            let class = path.file_stem().expect("a file name").to_string_lossy();
            let text = fs::read_to_string(&path).expect("a source file");
            (class.into_owned(), text)
        })
        .collect()
}

// The text before the first `end` and the text after it.
fn until<'a>(text: &'a str, end: &str) -> (&'a str, &'a str) {
    text.split_once(end)
        .unwrap_or_else(|| panic!("no {end:?} in {text:.80}"))
}

fn arguments(list: &str) -> impl Iterator<Item = &str> {
    list.split(',')
        .map(str::trim)
        .filter(|argument| !argument.is_empty())
}

fn declared_in_java() -> Natives {
    let mut natives = Natives::new();
    for (class, text) in texts("android", "java") {
        for declaration in text.split(" static native ").skip(1) {
            let (head, rest) = until(declaration, "(");
            let (list, _) = until(rest, ")");
            let (answer, name) = until(head, " ");
            let types = arguments(list).map(|argument| until(argument, " ").0);
            let signature = types.chain([answer]).map(str::to_owned).collect();
            natives.insert(format!("{class}.{name}"), signature);
        }
        let of_an_object = text
            .lines()
            .filter(|line| !line.trim_start().starts_with(['*', '/']))
            .filter(|line| line.split('"').count() == 1)
            .filter(|line| line.split(" native ").count() > line.split(" static native ").count())
            .count();
        assert_eq!(of_an_object, 0, "{class}: every native method is static");
    }
    for (class, text) in texts("android", "kt") {
        let count = text.split("external fun ").count();
        assert_eq!(count, 1, "{class}.kt: declare a native method in Java");
    }
    natives
}

fn java_type(rust: &str) -> String {
    let name = rust.split('<').next().expect("a type");
    match name.rsplit("::").next().expect("a type").trim() {
        "()" => "void",
        "jboolean" | "bool" => "boolean",
        "jint" => "int",
        "jlong" => "long",
        "jfloat" => "float",
        "jbyte[]" | "JByteArray" => "byte[]",
        "JString" => "String",
        "JObject" => "Object",
        other => other.rsplit('.').next().expect("a class name"),
    }
    .to_owned()
}

fn camel_case(name: &str) -> String {
    let mut words = name.split('_');
    let first = words.next().expect("a name").to_owned();
    words.fold(first, |mut name, word| {
        let (head, tail) = word.split_at(1);
        name.push_str(&head.to_uppercase());
        name.push_str(tail);
        name
    })
}

// Reads `name(first: Type, second: Type) -> Answer`, which `end` follows.
fn function(text: &str, end: char) -> (&str, Signature) {
    let (name, rest) = until(text, "(");
    let (list, rest) = until(rest, ")");
    let answer = until(rest, &end.to_string()).0.trim();
    let answer = answer.strip_prefix("->").unwrap_or("()");
    let types = arguments(list).map(|argument| until(argument, ": ").1);
    (name.trim(), types.chain([answer]).map(java_type).collect())
}

fn defined_in_rust() -> Natives {
    let mut natives = Natives::new();
    let crates = ["src", "../cranpose-services/src", "../cranpose-xr/src"];
    for (_, text) in crates.into_iter().flat_map(|sources| texts(sources, "rs")) {
        for registered in text.split("CachedClass::with_natives(").skip(1) {
            let (class, rest) = until(registered, "natives! {");
            let class = class.trim().trim_matches([',', '"']);
            let class = class.rsplit('/').next().expect("a class name");
            for method in until(rest, "}").0.split("fn ").skip(1) {
                let (name, signature) = function(method, ';');
                natives.insert(format!("{class}.{}", camel_case(name)), signature);
            }
        }
        for exported in text.split("java_type = \"").skip(1) {
            let (class, rest) = until(exported, "\"");
            let class = class.rsplit('.').next().expect("a class name");
            let (name, signature) = function(until(rest, " fn ").1, ',');
            natives.insert(format!("{class}.{}", camel_case(name)), signature);
        }
        for exported in text.split("fn Java_dev_cranpose_android_").skip(1) {
            let (name, mut signature) = function(exported, '{');
            let name = until(&format!("{name}<"), "<").0.trim().replace('_', ".");
            // The environment and the class stand before the arguments.
            signature.drain(..2);
            natives.insert(name, signature);
        }
    }
    natives
}

// An exported function takes any object as a `JObject`.
fn agree(java: &Signature, rust: &Signature) -> bool {
    java.len() == rust.len()
        && java.iter().zip(rust).all(|(java, rust)| {
            java == rust || rust == "Object" && java.starts_with(char::is_uppercase)
        })
}

#[test]
fn every_native_method_has_its_rust_function() {
    let java = declared_in_java();
    let rust = defined_in_rust();
    assert!(java.len() > 80, "only {} native methods found", java.len());
    let missing: Vec<_> = java
        .keys()
        .filter(|name| !rust.contains_key(*name))
        .collect();
    assert!(missing.is_empty(), "no Rust function for {missing:?}");
    let dead: Vec<_> = rust
        .keys()
        .filter(|name| !java.contains_key(*name))
        .collect();
    assert!(dead.is_empty(), "no Java method for {dead:?}");
    for (name, declared) in &java {
        let defined = &rust[name];
        assert!(
            agree(declared, defined),
            "{name} is {declared:?} in Java and {defined:?} in Rust"
        );
    }
}
