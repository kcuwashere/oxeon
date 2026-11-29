#!/usr/bin/env python3
"""Generates syntaxes/oxeon.tmLanguage.json. Edit this file, not the JSON."""
import json, pathlib

PRIMITIVES = "bool|char|str|u8|u16|u32|u64|u128|usize|i8|i16|i32|i64|i128|isize|f32|f64"
INT_SUFFIX = r"(?:[iu](?:8|16|32|64|128|size))?"
ESCAPE = r"\\(?:x[0-9A-Fa-f]{2}|u\{[0-9A-Fa-f]{1,6}\}|.)"

def match(regex, name=None, **captures):
    rule = {"match": regex}
    if name:
        rule["name"] = name
    if captures:
        rule["captures"] = {k.lstrip("c"): {"name": v} for k, v in captures.items()}
    return rule

grammar = {
    "$schema": "https://raw.githubusercontent.com/martinring/tmlanguage/master/tmlanguage.json",
    "name": "Oxeon",
    "scopeName": "source.oxeon",
    "fileTypes": ["ox"],
    "patterns": [
        {"include": "#comments"},
        {"include": "#attributes"},
        {"include": "#raw-strings"},
        {"include": "#strings"},
        {"include": "#chars"},
        {"include": "#lifetimes"},
        {"include": "#wat"},
        {"include": "#macros"},
        {"include": "#declarations"},
        {"include": "#keywords"},
        {"include": "#literals"},
        {"include": "#types"},
        {"include": "#paths"},
        {"include": "#calls"},
        {"include": "#variables"},
        {"include": "#operators"},
        {"include": "#punctuation"},
    ],
    "repository": {
        "comments": {"patterns": [
            match(r"(///|//!).*$", "comment.line.documentation.oxeon"),
            match(r"//.*$", "comment.line.double-slash.oxeon"),
            {"include": "#block-comment"},
        ]},
        "block-comment": {
            "name": "comment.block.oxeon",
            "begin": r"/\*",
            "end": r"\*/",
            "patterns": [{"include": "#block-comment"}],
        },
        "attributes": {
            "name": "meta.attribute.oxeon",
            "begin": r"(#)(!?)(\[)",
            "beginCaptures": {
                "1": {"name": "punctuation.definition.attribute.oxeon"},
                "2": {"name": "punctuation.definition.attribute.inner.oxeon"},
                "3": {"name": "punctuation.brackets.attribute.oxeon"},
            },
            "end": r"\]",
            "endCaptures": {"0": {"name": "punctuation.brackets.attribute.oxeon"}},
            "patterns": [
                {"include": "#comments"},
                {"include": "#strings"},
                {"include": "#literals"},
                match(r"\b[A-Za-z_][A-Za-z0-9_]*\b", "entity.name.function.attribute.oxeon"),
                {"include": "#punctuation"},
                {"include": "#operators"},
            ],
        },
        # r"...", r#"..."#, br##"..."##: ends at a quote followed by the same
        # number of #. No escapes inside.
        "raw-strings": {
            "name": "string.quoted.double.raw.oxeon",
            "begin": r'\b(b?r)(#*)(")',
            "beginCaptures": {
                "1": {"name": "string.quoted.byte.raw.oxeon"},
                "3": {"name": "punctuation.definition.string.begin.oxeon"},
            },
            "end": r'(")(\2)',
            "endCaptures": {"1": {"name": "punctuation.definition.string.end.oxeon"}},
        },
        "strings": {
            "name": "string.quoted.double.oxeon",
            "begin": r'(b?)(")',
            "beginCaptures": {
                "1": {"name": "string.quoted.byte.raw.oxeon"},
                "2": {"name": "punctuation.definition.string.begin.oxeon"},
            },
            "end": r'"',
            "endCaptures": {"0": {"name": "punctuation.definition.string.end.oxeon"}},
            "patterns": [
                match(ESCAPE, "constant.character.escape.oxeon"),
                match(r"\{\{|\}\}", "constant.character.escape.oxeon"),
                match(r"\{[A-Za-z0-9_.]*(?::[^}]*)?\}", "meta.interpolation.oxeon"),
            ],
        },
        "chars": {"patterns": [
            match(rf"(b?)'(?:[^'\\\n]|{ESCAPE})'", "string.quoted.single.char.oxeon"),
        ]},
        "lifetimes": {"patterns": [
            match(r"(')([A-Za-z_][A-Za-z0-9_]*)\b(?!')", None,
                  c1="punctuation.definition.lifetime.oxeon", c2="storage.modifier.lifetime.oxeon"),
        ]},
        # Inline WebAssembly text: `unsafe { wat! { (local.get {x}) i32.add } }`.
        "wat": {
            "name": "meta.embedded.block.wat",
            "begin": r"\b(wat)(!)\s*(\{)",
            "beginCaptures": {
                "1": {"name": "entity.name.function.macro.oxeon"},
                "2": {"name": "entity.name.function.macro.oxeon"},
                "3": {"name": "punctuation.brackets.curly.oxeon"},
            },
            "end": r"\}",
            "endCaptures": {"0": {"name": "punctuation.brackets.curly.oxeon"}},
            "patterns": [
                match(r";;.*$", "comment.line.double-semicolon.wat"),
                {"name": "comment.block.wat", "begin": r"\(;", "end": r";\)"},
                match(r"(\{)([A-Za-z_][A-Za-z0-9_]*)(\})", None,
                      c1="punctuation.section.interpolation.begin.oxeon",
                      c2="variable.other.oxeon",
                      c3="punctuation.section.interpolation.end.oxeon"),
                match(r"\b(?:i32|i64|f32|f64|v128|local|global|memory|table|ref|data|elem)\.[a-z0-9_.]+\b",
                      "support.function.instruction.wat"),
                match(r"\b(?:block|loop|if|then|else|end|br|br_if|br_table|return|call|call_indirect|"
                      r"drop|select|unreachable|nop|param|result|local|func|type|offset|align)\b",
                      "keyword.control.wat"),
                match(r"\b(?:i32|i64|f32|f64|v128|funcref|externref)\b", "storage.type.wat"),
                match(r"\$[A-Za-z0-9_.!#$%&'*+\-/:<=>?@\\^`|~]+", "variable.other.wat"),
                match(r"-?\b(?:0x[0-9A-Fa-f_]+|[0-9][0-9_]*(?:\.[0-9_]+)?(?:[eE][+-]?[0-9_]+)?)\b",
                      "constant.numeric.wat"),
                {"include": "#strings"},
                match(r"[()]", "punctuation.brackets.round.wat"),
            ],
        },
        "macros": {"patterns": [
            match(r"\b(macro_rules)(!)\s*([A-Za-z_][A-Za-z0-9_]*)", None,
                  c1="entity.name.function.macro.oxeon", c2="entity.name.function.macro.oxeon",
                  c3="entity.name.function.macro.oxeon"),
            match(r"\b([A-Za-z_][A-Za-z0-9_]*)(!)(?=\s*[(\[{])", None,
                  c1="entity.name.function.macro.oxeon", c2="entity.name.function.macro.oxeon"),
            match(r"\$[A-Za-z_][A-Za-z0-9_]*", "variable.other.metavariable.oxeon"),
            match(r"#[A-Za-z_][A-Za-z0-9_]*", "variable.other.metavariable.oxeon"),
        ]},
        "declarations": {"patterns": [
            match(r"\b(fn)\s+([A-Za-z_][A-Za-z0-9_]*)", None,
                  c1="storage.type.function.oxeon", c2="entity.name.function.oxeon"),
            match(r"\b(struct|enum|trait|union|type)\s+([A-Za-z_][A-Za-z0-9_]*)", None,
                  c1="storage.type.oxeon", c2="entity.name.type.oxeon"),
            match(r"\b(mod)\s+([A-Za-z_][A-Za-z0-9_]*)", None,
                  c1="storage.type.module.oxeon", c2="entity.name.module.oxeon"),
        ]},
        "keywords": {"patterns": [
            match(r"\b(?:break|continue|else|for|if|in|loop|match|return|while|yield)\b", "keyword.control.oxeon"),
            match(r"\b(?:await)\b", "keyword.control.await.oxeon"),
            match(r"\b(?:as)\b", "keyword.operator.cast.oxeon"),
            match(r"\b(?:use|where|extern|crate|super)\b", "keyword.other.oxeon"),
            match(r"\b(?:fn|struct|enum|trait|union|type|mod|impl|let|const|static)\b", "storage.type.oxeon"),
            match(r"\b(?:pub|mut|ref|move|async|unsafe|dyn)\b", "storage.modifier.oxeon"),
            match(r"\b(?:self|Self)\b", "variable.language.self.oxeon"),
        ]},
        "literals": {"patterns": [
            match(r"\b(?:true|false)\b", "constant.language.boolean.oxeon"),
            match(r"\b[0-9][0-9_]*\.[0-9][0-9_]*(?:[eE][+-]?[0-9_]+)?(?:f32|f64)?\b", "constant.numeric.float.oxeon"),
            match(r"\b[0-9][0-9_]*(?:[eE][+-]?[0-9_]+(?:f32|f64)?|(?:f32|f64))\b", "constant.numeric.float.oxeon"),
            match(rf"\b0x[0-9A-Fa-f_]+{INT_SUFFIX}\b", "constant.numeric.integer.hexadecimal.oxeon"),
            match(rf"\b0o[0-7_]+{INT_SUFFIX}\b", "constant.numeric.integer.octal.oxeon"),
            match(rf"\b0b[01_]+{INT_SUFFIX}\b", "constant.numeric.integer.binary.oxeon"),
            match(rf"\b[0-9][0-9_]*{INT_SUFFIX}\b", "constant.numeric.integer.decimal.oxeon"),
        ]},
        "types": {"patterns": [
            match(rf"\b(?:{PRIMITIVES})\b", "entity.name.type.primitive.oxeon"),
            # SCREAMING_CASE (two or more chars) is a constant; single capitals are type parameters.
            match(r"\b[A-Z][A-Z0-9_]*[A-Z0-9]\b(?![a-z])", "constant.other.caps.oxeon"),
            match(r"\b[A-Z][A-Za-z0-9]*\b", "entity.name.type.oxeon"),
        ]},
        "paths": {"patterns": [
            match(r"\b([a-z_][A-Za-z0-9_]*)\s*(?=::(?!<))", "entity.name.namespace.oxeon"),
        ]},
        "calls": {"patterns": [
            match(r"\b([a-z_][A-Za-z0-9_]*)\s*(?=(?:::<.*?>)?\s*\()", None, c1="entity.name.function.oxeon"),
        ]},
        "variables": {"patterns": [
            match(r"\b[a-z_][A-Za-z0-9_]*\b", "variable.other.oxeon"),
        ]},
        "operators": {"patterns": [
            match(r"->|=>", "keyword.operator.arrow.oxeon"),
            match(r"::", "keyword.operator.namespace.oxeon"),
            match(r"\.\.=?|\.\.\.", "keyword.operator.range.oxeon"),
            match(r"[!=<>]=|&&|\|\||(?<![-=])>|<", "keyword.operator.comparison.oxeon"),
            match(r"(?:[-+*/%^&|]|<<|>>)=", "keyword.operator.assignment.compound.oxeon"),
            match(r"=", "keyword.operator.assignment.oxeon"),
            match(r"<<|>>|[-+*/%^&|!?@]", "keyword.operator.oxeon"),
        ]},
        "punctuation": {"patterns": [
            match(r",", "punctuation.comma.oxeon"),
            match(r";", "punctuation.semi.oxeon"),
            match(r":", "punctuation.colon.oxeon"),
            match(r"\.", "punctuation.accessor.oxeon"),
            match(r"[{}]", "punctuation.brackets.curly.oxeon"),
            match(r"[()]", "punctuation.brackets.round.oxeon"),
            match(r"[\[\]]", "punctuation.brackets.square.oxeon"),
        ]},
    },
}

# Highlights ```oxeon and ```ox fences inside Markdown, the same way VS Code's
# built-in languages do: injected into text.html.markdown, embedding
# source.oxeon between the fences.
markdown_injection = {
    "fileTypes": [],
    "injectionSelector": "L:text.html.markdown",
    "scopeName": "markdown.oxeon.codeblock",
    "patterns": [{"include": "#oxeon-code-block"}],
    "repository": {
        "oxeon-code-block": {
            "name": "markup.fenced_code.block.markdown",
            "begin": r"(^|\G)(\s*)(`{3,}|~{3,})\s*(?i:(oxeon|ox)((\s+|:|,|\{|\?)[^`]*)?$)",
            "beginCaptures": {
                "3": {"name": "punctuation.definition.markdown"},
                "4": {"name": "fenced_code.block.language.markdown"},
                "5": {"name": "fenced_code.block.language.attributes.markdown"},
            },
            "end": r"(^|\G)(\2|\s{0,3})(\3)\s*$",
            "endCaptures": {"3": {"name": "punctuation.definition.markdown"}},
            "patterns": [
                {
                    "begin": r"(^|\G)(\s*)(.*)",
                    "while": r"(^|\G)(?!\s*([`~]{3,})\s*$)",
                    "contentName": "meta.embedded.block.oxeon",
                    "patterns": [{"include": "source.oxeon"}],
                }
            ],
        }
    },
}

syntaxes = pathlib.Path(__file__).resolve().parent.parent / "syntaxes"
for name, data in [("oxeon.tmLanguage.json", grammar), ("oxeon.markdown.tmLanguage.json", markdown_injection)]:
    out = syntaxes / name
    out.write_text(json.dumps(data, indent=2) + "\n")
    print(f"wrote {out}")
