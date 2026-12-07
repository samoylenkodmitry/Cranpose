#!/usr/bin/env python3
"""native_bindings.py GENERATED --rust DIR... --platform DIR...

Fails when a type that the Rust sources under the --rust directories export
through UniFFI, and that the Swift or Kotlin sources under the --platform
directories name, is not declared by the bindings of that language under
GENERATED. A UniFFI release that stops generating a type then fails here,
right after the bindings are written, instead of in the Swift or Kotlin
compiler.
"""
import argparse
import re
import sys
from pathlib import Path

# A derive or export attribute, the attributes and doc comments after it, and
# the item it marks.
ATTRIBUTES = r"(?:\s*#\[[^\]]*\]|\s*///[^\n]*)*"
EXPORTED_TYPE = re.compile(
    r"#\[derive\((?P<derives>[^\]]*?)\)\]" + ATTRIBUTES + r"\s*pub\s+(?:struct|enum)\s+(?P<name>\w+)",
    re.S,
)
EXPORTED_TRAIT = re.compile(
    r"#\[uniffi::export\([^\]]*\)\]" + ATTRIBUTES + r"\s*pub\s+trait\s+(?P<name>\w+)", re.S
)
UNIFFI_DERIVE = re.compile(r"\buniffi::(?:Object|Record|Enum|Error)\b")
DECLARATIONS = {
    "swift": re.compile(
        r"^\s*(?:(?:public|open|final)\s+)*(?:class|protocol|enum|struct)\s+(\w+)", re.M
    ),
    "kotlin": re.compile(
        r"^\s*(?:(?:public|open|data|enum|sealed|abstract)\s+)*(?:class|interface|object)\s+(\w+)",
        re.M,
    ),
}
EXTENSIONS = {"swift": ".swift", "kotlin": ".kt"}


def exported_types(rust_dirs):
    names = set()
    for directory in rust_dirs:
        for path in sorted(Path(directory).rglob("*.rs")):
            text = path.read_text()
            for match in EXPORTED_TYPE.finditer(text):
                if UNIFFI_DERIVE.search(match.group("derives")):
                    names.add(match.group("name"))
            names.update(match.group("name") for match in EXPORTED_TRAIT.finditer(text))
    return names


def spellings(name, language):
    # UniFFI's Kotlin names an error type `...Exception`.
    if language == "kotlin" and name.endswith("Error"):
        return {name, name[: -len("Error")] + "Exception"}
    return {name}


def files(directories, extension):
    return [
        path for directory in directories for path in sorted(Path(directory).rglob("*" + extension))
    ]


def missing_types(generated, rust_dirs, platform_dirs):
    """The problems found, one line each; empty when the bindings are complete."""
    exported = exported_types(rust_dirs)
    if not exported:
        return [f"no UniFFI type found in the Rust sources under {', '.join(rust_dirs)}"]
    problems = []
    for language, extension in EXTENSIONS.items():
        sources = files(platform_dirs, extension)
        if not sources:
            continue
        used = set()
        for path in sources:
            used.update(re.findall(r"\b[A-Z]\w*\b", path.read_text()))
        required = {
            name: spelling
            for name in exported
            for spelling in spellings(name, language)
            if spelling in used
        }
        if not required:
            problems.append(f"the {language} sources name none of the exported types {sorted(exported)}")
            continue
        declared = set()
        for path in files([Path(generated) / language], extension):
            declared.update(DECLARATIONS[language].findall(path.read_text()))
        lacking = sorted(spelling for spelling in required.values() if spelling not in declared)
        if lacking:
            problems.append(
                f"the generated {language} bindings lack {', '.join(lacking)}, "
                f"which the {language} sources use"
            )
    return problems


def main():
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("generated")
    parser.add_argument("--rust", nargs="+", required=True)
    parser.add_argument("--platform", nargs="+", required=True)
    args = parser.parse_args()
    problems = missing_types(args.generated, args.rust, args.platform)
    for problem in problems:
        print(f"native bindings: {problem}", file=sys.stderr)
    return 1 if problems else 0


if __name__ == "__main__":
    sys.exit(main())
