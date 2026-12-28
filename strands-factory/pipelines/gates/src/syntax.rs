//! Syntax trees of changed source files, with tree-sitter: which definitions a change touches,
//! which property-based tests it adds, and where the test functions are.

use std::collections::BTreeSet;

use tree_sitter::{Node, Parser, Tree};

/// A language the static gates read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    /// Python.
    Python,
    /// TypeScript (and TSX).
    TypeScript,
    /// Rust.
    Rust,
}

/// The language of `path` by extension: `.py`, `.ts`/`.tsx`/`.mts`/`.cts` or `.rs`.
#[must_use]
pub fn lang_of(path: &str) -> Option<Lang> {
    let ext = path.rsplit_once('.')?.1;
    match ext {
        "py" => Some(Lang::Python),
        "ts" | "tsx" | "mts" | "cts" => Some(Lang::TypeScript),
        "rs" => Some(Lang::Rust),
        _ => None,
    }
}

/// Parses `source`. TypeScript is parsed as TS and, when that has syntax errors, as TSX, keeping
/// whichever tree parsed cleanly (TSX can't parse `<T>x` casts; TS can't parse JSX).
pub(crate) fn parse(lang: Lang, source: &str) -> Option<Tree> {
    let parse_with = |language: tree_sitter::Language| {
        let mut parser = Parser::new();
        parser.set_language(&language).ok()?;
        parser.parse(source, None)
    };
    match lang {
        Lang::Python => parse_with(tree_sitter_python::LANGUAGE.into()),
        Lang::Rust => parse_with(tree_sitter_rust::LANGUAGE.into()),
        Lang::TypeScript => {
            let ts = parse_with(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into())?;
            if !ts.root_node().has_error() {
                return Some(ts);
            }
            match parse_with(tree_sitter_typescript::LANGUAGE_TSX.into()) {
                Some(tsx) if !tsx.root_node().has_error() => Some(tsx),
                _ => Some(ts),
            }
        }
    }
}

/// The source text of `node`.
pub(crate) fn text<'s>(node: Node<'_>, source: &'s str) -> &'s str {
    node.utf8_text(source.as_bytes()).unwrap_or("")
}

/// The 1-based line `node` starts on.
pub(crate) fn line(node: Node<'_>) -> u32 {
    row_line(node.start_position().row)
}

fn row_line(row: usize) -> u32 {
    u32::try_from(row).map_or(u32::MAX, |r| r.saturating_add(1))
}

/// Whether `node` spans a line in `lines`.
pub(crate) fn touches(node: Node<'_>, lines: &BTreeSet<u32>) -> bool {
    let end = row_line(node.end_position().row);
    lines.range(line(node)..=end).next().is_some()
}

/// `node` and every node under it, anonymous tokens included, in source order.
pub(crate) fn descendants(node: Node<'_>) -> Vec<Node<'_>> {
    let mut out = Vec::new();
    let mut cursor = node.walk();
    loop {
        out.push(cursor.node());
        if cursor.goto_first_child() {
            continue;
        }
        loop {
            if cursor.node() == node {
                return out;
            }
            if cursor.goto_next_sibling() {
                break;
            }
            if !cursor.goto_parent() {
                return out;
            }
        }
    }
}

/// The text of a string literal without its quotes, or `None` when `node` isn't a plain string.
pub(crate) fn string_value<'s>(node: Node<'_>, source: &'s str) -> Option<&'s str> {
    if !matches!(node.kind(), "string" | "string_literal" | "template_string") {
        return None;
    }
    let raw = text(node, source);
    let trimmed = raw.trim_start_matches(|c: char| c.is_ascii_alphabetic());
    let quote = trimmed.chars().next()?;
    if !matches!(quote, '"' | '\'' | '`') {
        return None;
    }
    let inner = trimmed.trim_start_matches(quote).trim_end_matches(quote);
    Some(inner)
}

/// One test function.
pub(crate) struct TestFn<'t> {
    /// Its whole definition: decorators included (Python), the whole `it(...)` call (TS).
    pub node: Node<'t>,
    /// The code that runs: the function body or the test callback.
    pub body: Node<'t>,
}

/// The test functions in `root`: Python `test*` functions, the callbacks of TS `it`/`test` calls,
/// and Rust functions with an attribute whose path ends in `test`.
pub(crate) fn test_functions<'t>(lang: Lang, root: Node<'t>, source: &str) -> Vec<TestFn<'t>> {
    descendants(root)
        .into_iter()
        .filter_map(|node| match lang {
            Lang::Python => python_test(node, source),
            Lang::TypeScript => ts_test(node, source).map(|(body, _)| TestFn { node, body }),
            Lang::Rust => (node.kind() == "function_item"
                && rust_attributes(node, source)
                    .iter()
                    .any(|path| path.rsplit("::").next() == Some("test")))
            .then(|| {
                node.child_by_field_name("body")
                    .map(|body| TestFn { node, body })
            })
            .flatten(),
        })
        .collect()
}

fn python_test<'t>(node: Node<'t>, source: &str) -> Option<TestFn<'t>> {
    if node.kind() != "function_definition" {
        return None;
    }
    let name = text(node.child_by_field_name("name")?, source);
    if !name.starts_with("test") {
        return None;
    }
    let body = node.child_by_field_name("body")?;
    let whole = node
        .parent()
        .filter(|p| p.kind() == "decorated_definition")
        .unwrap_or(node);
    Some(TestFn { node: whole, body })
}

/// For a TS `it(...)`/`test(...)` call (any `.each`/`.only`/`.prop` chain): its callback and the
/// member names of its callee chain.
pub(crate) fn ts_test<'t>(node: Node<'t>, source: &str) -> Option<(Node<'t>, Vec<String>)> {
    if node.kind() != "call_expression" {
        return None;
    }
    let (root, members) = callee_root(node.child_by_field_name("function")?, source);
    if !matches!(text(root, source), "it" | "test") || root.kind() != "identifier" {
        return None;
    }
    let args = node.child_by_field_name("arguments")?;
    let mut cursor = args.walk();
    let callback = args
        .named_children(&mut cursor)
        .filter(|a| matches!(a.kind(), "arrow_function" | "function_expression"))
        .last()?;
    Some((callback.child_by_field_name("body")?, members))
}

/// Walks a callee through member accesses and calls to its root identifier, collecting the
/// member names on the way (`it.each([..])` → `it`, `["each"]`).
pub(crate) fn callee_root<'t>(mut node: Node<'t>, source: &str) -> (Node<'t>, Vec<String>) {
    let mut members = Vec::new();
    loop {
        match node.kind() {
            "member_expression" => {
                if let Some(p) = node.child_by_field_name("property") {
                    members.push(text(p, source).to_owned());
                }
                match node.child_by_field_name("object") {
                    Some(o) => node = o,
                    None => break,
                }
            }
            "call_expression" => match node.child_by_field_name("function") {
                Some(f) => node = f,
                None => break,
            },
            _ => break,
        }
    }
    members.reverse();
    (node, members)
}

/// The attribute paths on a Rust item (`test`, `tokio::test`), from the attribute items before it.
pub(crate) fn rust_attributes(item: Node<'_>, source: &str) -> Vec<String> {
    let mut paths = Vec::new();
    let mut sibling = item.prev_sibling();
    while let Some(node) = sibling {
        match node.kind() {
            "attribute_item" => {
                if let Some(attr) = node.named_child(0)
                    && let Some(path) = attr.named_child(0)
                {
                    paths.push(text(path, source).to_owned());
                }
            }
            "line_comment" | "block_comment" => {}
            _ => break,
        }
        sibling = node.prev_sibling();
    }
    paths
}

/// Names of the functions, methods and classes whose definitions span a line in `lines`.
#[must_use]
pub fn changed_symbols(lang: Lang, source: &str, lines: &BTreeSet<u32>) -> BTreeSet<String> {
    let Some(tree) = parse(lang, source) else {
        return BTreeSet::new();
    };
    descendants(tree.root_node())
        .into_iter()
        .filter_map(|node| {
            let (span, name) = definition(lang, node)?;
            touches(span, lines).then(|| text(name, source).to_owned())
        })
        .collect()
}

/// `(span, name)` when `node` defines a function, method or class.
fn definition(lang: Lang, node: Node<'_>) -> Option<(Node<'_>, Node<'_>)> {
    let name = node.child_by_field_name("name");
    match (lang, node.kind()) {
        (Lang::Python, "function_definition" | "class_definition") => {
            let span = node
                .parent()
                .filter(|p| p.kind() == "decorated_definition")
                .unwrap_or(node);
            Some((span, name?))
        }
        (
            Lang::TypeScript,
            "function_declaration"
            | "generator_function_declaration"
            | "class_declaration"
            | "method_definition",
        )
        | (Lang::Rust, "function_item") => Some((node, name?)),
        (Lang::TypeScript, "variable_declarator" | "public_field_definition") => {
            let value = node.child_by_field_name("value")?;
            matches!(
                value.kind(),
                "arrow_function" | "function_expression" | "function"
            )
            .then_some((node, name?))
        }
        _ => None,
    }
}

/// A property-based test.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PropertyTest {
    /// The test's name: the function name, or the TS test title.
    pub name: String,
    /// The 1-based line it starts on.
    pub line: u32,
    /// Every identifier and property name the test uses.
    pub identifiers: BTreeSet<String>,
}

/// The property-based tests whose definitions span a line in `lines`: Hypothesis `@given`
/// functions and `RuleBasedStateMachine` classes, fast-check tests (`fc.assert`/`fc.property`/
/// `fc.asyncProperty` in an `it`/`test`, or `test.prop`/`it.prop`), and proptest functions
/// (`proptest! { fn .. }` or `#[proptest]`).
#[must_use]
pub fn property_tests(lang: Lang, source: &str, lines: &BTreeSet<u32>) -> Vec<PropertyTest> {
    let Some(tree) = parse(lang, source) else {
        return Vec::new();
    };
    let mut tests = Vec::new();
    for node in descendants(tree.root_node()) {
        match lang {
            Lang::Python => tests.extend(python_property(node, source)),
            Lang::TypeScript => tests.extend(ts_property(node, source)),
            Lang::Rust => rust_properties(node, source, &mut tests),
        }
    }
    tests.retain(|(span_start, span_end, _)| lines.range(*span_start..=*span_end).next().is_some());
    tests.into_iter().map(|(_, _, test)| test).collect()
}

type Spanned = (u32, u32, PropertyTest);

fn spanned(
    start: Node<'_>,
    end: Node<'_>,
    name: String,
    source: &str,
    scope: &[Node<'_>],
) -> Spanned {
    let identifiers = scope
        .iter()
        .flat_map(|n| descendants(*n))
        .filter(|n| {
            matches!(
                n.kind(),
                "identifier"
                    | "property_identifier"
                    | "shorthand_property_identifier"
                    | "field_identifier"
                    | "type_identifier"
            )
        })
        .map(|n| text(n, source).to_owned())
        .collect();
    (
        line(start),
        row_line(end.end_position().row),
        PropertyTest {
            name,
            line: line(start),
            identifiers,
        },
    )
}

fn python_property(node: Node<'_>, source: &str) -> Option<Spanned> {
    let name = text(node.child_by_field_name("name")?, source).to_owned();
    match node.kind() {
        "function_definition" => {
            let decorated = node
                .parent()
                .filter(|p| p.kind() == "decorated_definition")?;
            let mut cursor = decorated.walk();
            let given = decorated.named_children(&mut cursor).any(|d| {
                d.kind() == "decorator"
                    && d.named_child(0).is_some_and(|e| {
                        let callee = if e.kind() == "call" {
                            e.child_by_field_name("function")
                        } else {
                            Some(e)
                        };
                        callee.is_some_and(|c| text(c, source).rsplit('.').next() == Some("given"))
                    })
            });
            given.then(|| spanned(decorated, decorated, name, source, &[decorated]))
        }
        "class_definition" => {
            let bases = node.child_by_field_name("superclasses")?;
            let machine = descendants(bases).into_iter().any(|b| {
                matches!(b.kind(), "identifier" | "attribute")
                    && text(b, source).rsplit('.').next() == Some("RuleBasedStateMachine")
            });
            machine.then(|| spanned(node, node, name, source, &[node]))
        }
        _ => None,
    }
}

fn ts_property(node: Node<'_>, source: &str) -> Option<Spanned> {
    let (body, members) = ts_test(node, source)?;
    let uses_fc = descendants(body).into_iter().any(|n| {
        n.kind() == "member_expression"
            && n.child_by_field_name("object")
                .is_some_and(|o| text(o, source) == "fc")
            && n.child_by_field_name("property")
                .is_some_and(|p| matches!(text(p, source), "assert" | "property" | "asyncProperty"))
    });
    if !uses_fc && !members.iter().any(|m| m == "prop") {
        return None;
    }
    let args = node.child_by_field_name("arguments")?;
    let title = args.named_child(0).and_then(|a| string_value(a, source))?;
    Some(spanned(node, node, title.to_owned(), source, &[node]))
}

fn rust_properties(node: Node<'_>, source: &str, out: &mut Vec<Spanned>) {
    match node.kind() {
        "function_item" => {
            let is_prop = rust_attributes(node, source)
                .iter()
                .any(|p| p.rsplit("::").next() == Some("proptest"));
            if is_prop && let Some(name) = node.child_by_field_name("name") {
                out.push(spanned(
                    node,
                    node,
                    text(name, source).to_owned(),
                    source,
                    &[node],
                ));
            }
        }
        "macro_invocation" => {
            let is_proptest = node
                .child_by_field_name("macro")
                .is_some_and(|m| text(m, source).rsplit("::").next() == Some("proptest"));
            let tokens = node
                .named_children(&mut node.walk())
                .find(|c| c.kind() == "token_tree");
            if let (true, Some(tokens)) = (is_proptest, tokens) {
                out.extend(proptest_fns(tokens, source));
            }
        }
        _ => {}
    }
}

/// The `fn name(..) { .. }` sequences of a `proptest!` token tree.
fn proptest_fns(tokens: Node<'_>, source: &str) -> Vec<Spanned> {
    let mut cursor = tokens.walk();
    let children: Vec<Node<'_>> = tokens.children(&mut cursor).collect();
    let mut found = Vec::new();
    for (i, child) in children.iter().enumerate() {
        if child.kind() != "fn" {
            continue;
        }
        let Some(name) = children.get(i + 1).filter(|n| n.kind() == "identifier") else {
            continue;
        };
        let rest = &children[i + 2..];
        let params = rest.iter().find(|n| text(**n, source).starts_with('('));
        let body = rest.iter().find(|n| text(**n, source).starts_with('{'));
        if let (Some(params), Some(body)) = (params, body) {
            found.push(spanned(
                *child,
                *body,
                text(*name, source).to_owned(),
                source,
                &[*params, *body],
            ));
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(n: u32) -> BTreeSet<u32> {
        (1..=n).collect()
    }

    fn set(lines: &[u32]) -> BTreeSet<u32> {
        lines.iter().copied().collect()
    }

    fn names<const N: usize>(items: [&str; N]) -> BTreeSet<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn languages_by_extension() {
        assert_eq!(lang_of("a/b.py"), Some(Lang::Python));
        assert_eq!(lang_of("a.ts"), Some(Lang::TypeScript));
        assert_eq!(lang_of("a.tsx"), Some(Lang::TypeScript));
        assert_eq!(lang_of("a.mts"), Some(Lang::TypeScript));
        assert_eq!(lang_of("a.cts"), Some(Lang::TypeScript));
        assert_eq!(lang_of("src/lib.rs"), Some(Lang::Rust));
        assert_eq!(lang_of("README.md"), None);
        assert_eq!(lang_of("Makefile"), None);
    }

    #[test]
    fn tsx_sources_parse_with_the_tsx_grammar() {
        let src = "export function View() {\n  return <div>hi</div>;\n}\n";
        assert_eq!(
            changed_symbols(Lang::TypeScript, src, &set(&[2])),
            names(["View"])
        );
        let cast = "function f(x: unknown) {\n  return <string>x;\n}\n";
        assert_eq!(
            changed_symbols(Lang::TypeScript, cast, &set(&[2])),
            names(["f"])
        );
    }

    #[test]
    fn python_changed_symbols_include_enclosing_definitions() {
        let src = "\
class Agent:
    def run(self):
        return 1

    @property
    def name(self):
        return 'a'

def helper():
    pass
";
        assert_eq!(
            changed_symbols(Lang::Python, src, &set(&[3])),
            names(["Agent", "run"])
        );
        assert_eq!(
            changed_symbols(Lang::Python, src, &set(&[5])),
            names(["Agent", "name"])
        );
        assert_eq!(
            changed_symbols(Lang::Python, src, &set(&[10])),
            names(["helper"])
        );
        assert!(changed_symbols(Lang::Python, src, &set(&[8])).is_empty());
    }

    #[test]
    fn typescript_changed_symbols_cover_every_definition_form() {
        let src = "\
export function parse(x: string) {
  return x
}
const toText = (x: number) => String(x)
const run = function () {}
class Agent {
  stream() {
    return 1
  }
  handler = () => 2
}
const limit = 5
";
        assert_eq!(
            changed_symbols(Lang::TypeScript, src, &all(12)),
            names(["Agent", "handler", "parse", "run", "stream", "toText"])
        );
        assert_eq!(
            changed_symbols(Lang::TypeScript, src, &set(&[8])),
            names(["Agent", "stream"])
        );
        assert!(changed_symbols(Lang::TypeScript, src, &set(&[12])).is_empty());
    }

    #[test]
    fn rust_changed_symbols_include_impl_and_trait_methods() {
        let src = "\
fn free() {}
impl Agent {
    fn run(&self) -> u8 {
        1
    }
}
trait Model {
    fn call(&self) {}
    fn required(&self);
}
struct Agent;
";
        assert_eq!(changed_symbols(Lang::Rust, src, &set(&[4])), names(["run"]));
        assert_eq!(
            changed_symbols(Lang::Rust, src, &set(&[1, 8])),
            names(["call", "free"])
        );
        assert!(changed_symbols(Lang::Rust, src, &set(&[9, 11])).is_empty());
    }

    #[test]
    fn python_property_tests_are_given_functions_and_state_machines() {
        let src = "\
from hypothesis import given, strategies as st

@given(st.text())
def test_roundtrip(s):
    assert decode(encode(s)) == s

@hypothesis.given(st.integers())
def test_other(n):
    assert clamp(n) <= 10

class Machine(stateful.RuleBasedStateMachine):
    pass

def test_plain():
    assert encode('') == ''
";
        let tests = property_tests(Lang::Python, src, &all(15));
        let got: Vec<(&str, u32)> = tests.iter().map(|t| (t.name.as_str(), t.line)).collect();
        assert_eq!(
            got,
            vec![("test_roundtrip", 3), ("test_other", 7), ("Machine", 11)]
        );
        assert!(tests[0].identifiers.contains("encode"));
        assert!(tests[0].identifiers.contains("decode"));
        assert!(property_tests(Lang::Python, src, &set(&[1, 14, 15])).is_empty());
    }

    #[test]
    fn typescript_property_tests_use_fast_check() {
        let src = "\
it('round-trips', () => {
  fc.assert(fc.property(fc.string(), (s) => decode(encode(s)) === s))
})
test.prop([fc.integer()])('clamps', (n) => {
  expect(clamp(n)).toBeLessThan(11)
})
it('plain', () => {
  expect(encode('')).toBe('')
})
";
        let tests = property_tests(Lang::TypeScript, src, &all(9));
        let got: Vec<(&str, u32)> = tests.iter().map(|t| (t.name.as_str(), t.line)).collect();
        assert_eq!(got, vec![("round-trips", 1), ("clamps", 4)]);
        assert!(tests[0].identifiers.contains("decode"));
        assert!(tests[1].identifiers.contains("clamp"));
        assert!(property_tests(Lang::TypeScript, src, &set(&[8])).is_empty());
    }

    #[test]
    fn rust_property_tests_are_proptest_functions() {
        let src = "\
proptest! {
    #[test]
    fn roundtrips(s in \".*\") {
        prop_assert_eq!(decode(&encode(&s)), s);
    }
}

#[proptest]
fn clamps(n: i64) {
    assert!(clamp(n) <= 10);
}

#[test]
fn plain() {
    assert_eq!(encode(\"\"), \"\");
}
";
        let tests = property_tests(Lang::Rust, src, &all(17));
        let got: Vec<(&str, u32)> = tests.iter().map(|t| (t.name.as_str(), t.line)).collect();
        assert_eq!(got, vec![("roundtrips", 3), ("clamps", 9)]);
        assert!(tests[0].identifiers.contains("decode"));
        assert!(tests[1].identifiers.contains("clamp"));
        assert!(property_tests(Lang::Rust, src, &set(&[15])).is_empty());
        assert!(property_tests(Lang::Rust, src, &set(&[1])).is_empty());
    }

    #[test]
    fn test_functions_per_language() -> Result<(), String> {
        let py = "def test_a():\n    pass\n\nclass TestB:\n    def test_c(self):\n        pass\n\ndef helper():\n    pass\n";
        let tree = parse(Lang::Python, py).ok_or("parse")?;
        assert_eq!(test_functions(Lang::Python, tree.root_node(), py).len(), 2);

        let ts = "describe('x', () => {\n  it('a', () => {})\n  it.each([1])('b %s', (n) => {})\n  test.only('c', async () => {})\n  helper(() => {})\n})\n";
        let tree = parse(Lang::TypeScript, ts).ok_or("parse")?;
        let lines: Vec<u32> = test_functions(Lang::TypeScript, tree.root_node(), ts)
            .iter()
            .map(|t| line(t.node))
            .collect();
        assert_eq!(lines, vec![2, 3, 4]);

        let rs = "#[test]\nfn a() {}\n#[tokio::test(flavor = \"multi_thread\")]\nasync fn b() {}\n#[inline]\nfn c() {}\n";
        let tree = parse(Lang::Rust, rs).ok_or("parse")?;
        let lines: Vec<u32> = test_functions(Lang::Rust, tree.root_node(), rs)
            .iter()
            .map(|t| line(t.node))
            .collect();
        assert_eq!(lines, vec![2, 4]);
        Ok(())
    }
}
