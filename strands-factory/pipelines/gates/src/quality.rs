//! The `TestQuality` gate's lint rules for changed tests, in Python, TypeScript and Rust.
//!
//! The rules favor precision over recall: each fires only on shapes that are almost always a weak
//! test, and stays quiet when the same test also checks the value properly.

use std::collections::{BTreeMap, BTreeSet};

use tree_sitter::Node;

use crate::syntax::{
    Lang, TestFn, callee_root, descendants, line, parse, string_value, test_functions, text,
};

/// A test-quality rule.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Rule {
    /// An assertion that only checks that a value is not None, or truthy.
    WeakAssertion,
    /// Three or more field assertions where one whole-object equality would do.
    FieldByField,
    /// The test mocks the function it calls.
    MockedUnitUnderTest,
}

impl Rule {
    /// The rule's stable name, used in failure ids.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::WeakAssertion => "weak-assertion",
            Self::FieldByField => "field-by-field",
            Self::MockedUnitUnderTest => "mocked-unit-under-test",
        }
    }
}

/// One rule violation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    /// The rule.
    pub rule: Rule,
    /// The 1-based line.
    pub line: u32,
    /// What is wrong and what to do instead.
    pub message: String,
}

/// What an assertion checks.
enum Check {
    /// Only that `subject` is not None, or truthy.
    Weak { subject: String },
    /// That `actual` equals something.
    Equal {
        actual: String,
        field: Option<(String, String)>,
    },
    /// Anything else.
    Other,
}

struct Assertion {
    line: u32,
    text: String,
    check: Check,
}

/// Lints the test functions in `source` for weak assertions, field-by-field assertions and mocks
/// of the unit under test. Only findings that involve a line in `lines` are reported.
#[must_use]
pub fn lint(lang: Lang, path: &str, source: &str, lines: &BTreeSet<u32>) -> Vec<Finding> {
    let Some(tree) = parse(lang, source) else {
        return Vec::new();
    };
    let root = tree.root_node();
    let tests = test_functions(lang, root, source);
    let mut findings = Vec::new();
    for test in &tests {
        let assertions = assertions(lang, test.body, source);
        weak_assertions(&assertions, lines, &mut findings);
        field_by_field(&assertions, lines, &mut findings);
        findings.extend(mocked_calls(lang, test, source, lines));
    }
    if lang == Lang::TypeScript {
        findings.extend(mocked_module(path, root, &tests, source, lines));
    }
    findings.sort_by_key(|f| (f.line, f.rule));
    findings.dedup();
    findings
}

fn weak_assertions(assertions: &[Assertion], lines: &BTreeSet<u32>, out: &mut Vec<Finding>) {
    for (i, a) in assertions.iter().enumerate() {
        let Check::Weak { subject } = &a.check else {
            continue;
        };
        if !lines.contains(&a.line) {
            continue;
        }
        let checked_elsewhere = assertions.iter().enumerate().any(|(j, other)| {
            j != i && !matches!(other.check, Check::Weak { .. }) && mentions(&other.text, subject)
        });
        if !checked_elsewhere {
            out.push(Finding {
                rule: Rule::WeakAssertion,
                line: a.line,
                message: format!(
                    "`{}` only checks that `{subject}` exists or is truthy; assert its expected value",
                    a.text.trim()
                ),
            });
        }
    }
}

fn field_by_field(assertions: &[Assertion], lines: &BTreeSet<u32>, out: &mut Vec<Finding>) {
    let mut by_base: BTreeMap<&str, Vec<(&str, u32)>> = BTreeMap::new();
    for a in assertions {
        if let Check::Equal {
            field: Some((base, field)),
            ..
        } = &a.check
        {
            by_base.entry(base).or_default().push((field, a.line));
        }
    }
    for (base, fields) in by_base {
        let distinct: BTreeSet<&str> = fields.iter().map(|(f, _)| *f).collect();
        let whole = assertions
            .iter()
            .any(|a| matches!(&a.check, Check::Equal { actual, .. } if actual == base));
        let changed = fields.iter().any(|(_, l)| lines.contains(l));
        if distinct.len() >= 3 && !whole && changed {
            let first = fields.iter().map(|(_, l)| *l).min().unwrap_or_default();
            out.push(Finding {
                rule: Rule::FieldByField,
                line: first,
                message: format!(
                    "{} assertions check fields of `{base}` one by one; compare `{base}` to one \
                     expected value instead",
                    distinct.len()
                ),
            });
        }
    }
}

/// Whether `haystack` uses `expr` as a whole expression (not as part of a longer identifier).
fn mentions(haystack: &str, expr: &str) -> bool {
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    haystack.match_indices(expr).any(|(i, _)| {
        let before = haystack[..i].chars().next_back();
        let after = haystack[i + expr.len()..].chars().next();
        before.is_none_or(|c| !ident(c)) && after.is_none_or(|c| !ident(c))
    })
}

fn assertions(lang: Lang, body: Node<'_>, source: &str) -> Vec<Assertion> {
    descendants(body)
        .into_iter()
        .filter_map(|node| {
            let check = match lang {
                Lang::Python => python_check(node, source),
                Lang::TypeScript => ts_check(node, source),
                Lang::Rust => rust_check(node, source),
            }?;
            Some(Assertion {
                line: line(node),
                text: text(node, source).to_owned(),
                check,
            })
        })
        .collect()
}

// ------------------------------------------------------------------------------------------------
// Python

fn python_check(node: Node<'_>, source: &str) -> Option<Check> {
    match node.kind() {
        "assert_statement" => Some(python_condition(node.named_child(0)?, source)),
        "call" => {
            let function = node.child_by_field_name("function")?;
            if function.kind() != "attribute" {
                return None;
            }
            let object = text(function.child_by_field_name("object")?, source);
            let method = text(function.child_by_field_name("attribute")?, source);
            if object != "self" || !method.starts_with("assert") {
                return None;
            }
            let args = node.child_by_field_name("arguments")?;
            let first = args.named_child(0);
            Some(match (method, first) {
                ("assertIsNotNone", Some(a)) => Check::Weak {
                    subject: text(a, source).to_owned(),
                },
                ("assertTrue", Some(a)) => {
                    python_wrapped(a, source).map_or(Check::Other, |s| Check::Weak {
                        subject: s.to_owned(),
                    })
                }
                ("assertEqual" | "assertEquals", Some(a)) => python_equal(a, source),
                _ => Check::Other,
            })
        }
        _ => None,
    }
}

/// `x` of `bool(x)` or `len(x)`.
fn python_wrapped<'s>(node: Node<'_>, source: &'s str) -> Option<&'s str> {
    if node.kind() != "call" {
        return None;
    }
    let function = text(node.child_by_field_name("function")?, source);
    let args = node.child_by_field_name("arguments")?;
    if matches!(function, "bool" | "len") && args.named_child_count() == 1 {
        return Some(text(args.named_child(0)?, source));
    }
    None
}

fn python_condition(condition: Node<'_>, source: &str) -> Check {
    match condition.kind() {
        "comparison_operator" => {
            let mut cursor = condition.walk();
            let operators: Vec<&str> = condition
                .children(&mut cursor)
                .filter(|c| !c.is_named())
                .map(|c| text(c, source))
                .collect();
            let (Some(left), Some(right)) = (condition.named_child(0), condition.named_child(1))
            else {
                return Check::Other;
            };
            if condition.named_child_count() != 2 {
                return Check::Other;
            }
            let operator = operators.join(" ");
            let none = right.kind() == "none";
            match operator.as_str() {
                "is not" | "!=" if none => Check::Weak {
                    subject: text(left, source).to_owned(),
                },
                ">" | "!=" if is_zero(right, source) => python_wrapped(left, source)
                    .filter(|_| text(left, source).starts_with("len("))
                    .map_or(Check::Other, |s| Check::Weak {
                        subject: s.to_owned(),
                    }),
                "==" => {
                    let actual = if is_literal(left) { right } else { left };
                    python_equal(actual, source)
                }
                _ => Check::Other,
            }
        }
        "call" => python_wrapped(condition, source).map_or(Check::Other, |s| Check::Weak {
            subject: s.to_owned(),
        }),
        "identifier" | "attribute" => {
            let t = text(condition, source);
            let last = t.rsplit('.').next().unwrap_or(t);
            let boolean = ["is_", "has_", "should_", "can_", "was_", "did_"]
                .iter()
                .any(|p| last.starts_with(p))
                || last.ends_with("_enabled")
                || matches!(last, "True" | "False");
            if boolean {
                Check::Other
            } else {
                Check::Weak {
                    subject: t.to_owned(),
                }
            }
        }
        _ => Check::Other,
    }
}

fn is_zero(node: Node<'_>, source: &str) -> bool {
    matches!(node.kind(), "integer" | "number" | "integer_literal") && text(node, source) == "0"
}

fn is_literal(node: Node<'_>) -> bool {
    matches!(
        node.kind(),
        "integer"
            | "float"
            | "string"
            | "true"
            | "false"
            | "none"
            | "list"
            | "dictionary"
            | "tuple"
            | "number"
            | "array"
            | "object"
    )
}

fn python_equal(actual: Node<'_>, source: &str) -> Check {
    let field = match actual.kind() {
        "attribute" => actual
            .child_by_field_name("object")
            .zip(actual.child_by_field_name("attribute"))
            .map(|(o, a)| (text(o, source).to_owned(), text(a, source).to_owned())),
        "subscript" => literal_key(actual, "value", "subscript", source),
        _ => None,
    };
    Check::Equal {
        actual: text(actual, source).to_owned(),
        field,
    }
}

/// `(base, key)` of `base[<literal key>]`.
fn literal_key(node: Node<'_>, base: &str, key: &str, source: &str) -> Option<(String, String)> {
    let base = node.child_by_field_name(base)?;
    let key = node.child_by_field_name(key)?;
    let literal = string_value(key, source).map(str::to_owned).or_else(|| {
        matches!(key.kind(), "integer" | "number").then(|| text(key, source).to_owned())
    })?;
    Some((text(base, source).to_owned(), literal))
}

// ------------------------------------------------------------------------------------------------
// TypeScript

fn ts_check(node: Node<'_>, source: &str) -> Option<Check> {
    if node.kind() != "call_expression" {
        return None;
    }
    let function = node.child_by_field_name("function")?;
    if function.kind() != "member_expression" {
        return None;
    }
    let matcher = text(function.child_by_field_name("property")?, source);
    let mut modifiers = Vec::new();
    let mut object = function.child_by_field_name("object")?;
    while object.kind() == "member_expression" {
        modifiers.push(text(object.child_by_field_name("property")?, source));
        object = object.child_by_field_name("object")?;
    }
    if object.kind() != "call_expression"
        || text(object.child_by_field_name("function")?, source) != "expect"
    {
        return None;
    }
    let subject = object.child_by_field_name("arguments")?.named_child(0)?;
    let negated = modifiers.contains(&"not");
    Some(match (negated, matcher) {
        (false, "toBeDefined" | "toBeTruthy" | "toBeFalsy")
        | (true, "toBeNull" | "toBeUndefined") => Check::Weak {
            subject: text(subject, source).to_owned(),
        },
        (false, "toBe" | "toEqual" | "toStrictEqual") => {
            let field = match subject.kind() {
                "member_expression" => subject
                    .child_by_field_name("object")
                    .zip(subject.child_by_field_name("property"))
                    .map(|(o, p)| (text(o, source).to_owned(), text(p, source).to_owned())),
                "subscript_expression" => literal_key(subject, "object", "index", source),
                _ => None,
            };
            Check::Equal {
                actual: text(subject, source).to_owned(),
                field,
            }
        }
        _ => Check::Other,
    })
}

// ------------------------------------------------------------------------------------------------
// Rust

fn rust_check(node: Node<'_>, source: &str) -> Option<Check> {
    if node.kind() != "macro_invocation" {
        return None;
    }
    let name = text(node.child_by_field_name("macro")?, source);
    let name = name.rsplit("::").next().unwrap_or(name);
    if !name.contains("assert") {
        return None;
    }
    let tokens = node
        .named_children(&mut node.walk())
        .find(|c| c.kind() == "token_tree")?;
    let inner = text(tokens, source);
    let inner = inner.get(1..inner.len().saturating_sub(1)).unwrap_or("");
    let args = split_args(inner);
    Some(
        match name
            .trim_start_matches("debug_")
            .trim_start_matches("prop_")
        {
            "assert" => args.first().map_or(Check::Other, |a| rust_weak(a)),
            "assert_eq" => match (args.first(), args.get(1)) {
                (Some(left), Some(right)) => {
                    let actual = if rust_literal(left) { right } else { left };
                    Check::Equal {
                        actual: actual.clone(),
                        field: rust_field(actual),
                    }
                }
                _ => Check::Other,
            },
            _ => Check::Other,
        },
    )
}

/// Splits macro arguments at top-level commas.
fn split_args(inner: &str) -> Vec<String> {
    let mut args = Vec::new();
    let mut depth = 0i32;
    let mut quote: Option<char> = None;
    let mut escaped = false;
    let mut current = String::new();
    for c in inner.chars() {
        if let Some(q) = quote {
            current.push(c);
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' => quote = Some(c),
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => depth -= 1,
            ',' if depth == 0 => {
                args.push(current.trim().to_owned());
                current.clear();
                continue;
            }
            _ => {}
        }
        current.push(c);
    }
    if !current.trim().is_empty() {
        args.push(current.trim().to_owned());
    }
    args
}

fn rust_weak(condition: &str) -> Check {
    let (negated, expr) = match condition.strip_prefix('!') {
        Some(rest) => (true, rest.trim()),
        None => (false, condition),
    };
    let checks: &[&str] = if negated {
        &[".is_none()", ".is_empty()"]
    } else {
        &[".is_some()", ".is_ok()", ".is_err()"]
    };
    checks
        .iter()
        .find_map(|suffix| expr.strip_suffix(suffix))
        .filter(|subject| !subject.is_empty())
        .map_or(Check::Other, |subject| Check::Weak {
            subject: subject.to_owned(),
        })
}

fn rust_literal(arg: &str) -> bool {
    let first = arg.chars().next().unwrap_or(' ');
    first.is_ascii_digit()
        || matches!(first, '"' | '\'' | '-' | '[' | '&')
        || matches!(arg, "true" | "false" | "None")
}

/// `(base, field)` of `base.field` where the field is a name or tuple index, not a call.
fn rust_field(arg: &str) -> Option<(String, String)> {
    let (base, field) = arg.rsplit_once('.')?;
    let simple = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_alphanumeric() || matches!(c, '_' | '.' | ':'))
    };
    (simple(base) && field.chars().all(|c| c.is_alphanumeric() || c == '_') && !field.is_empty())
        .then(|| (base.to_owned(), field.to_owned()))
}

// ------------------------------------------------------------------------------------------------
// Mocking the unit under test

fn mocked_calls(
    lang: Lang,
    test: &TestFn<'_>,
    source: &str,
    lines: &BTreeSet<u32>,
) -> Vec<Finding> {
    let mocks = match lang {
        Lang::Python => python_patches(test.node, source),
        Lang::TypeScript => ts_spies(test.body, source),
        Lang::Rust => mockall_expectations(test.body, source),
    };
    let mut out = Vec::new();
    for mock in mocks {
        let calls: Vec<u32> = match lang {
            Lang::Rust => method_calls_in_text(test.body, source, &mock.receiver, &mock.name),
            _ => descendants(test.body)
                .into_iter()
                .filter(|n| {
                    n.id() != mock.node_id
                        && is_call_to(*n, source, &mock)
                        && !in_nested_function(*n, test.body)
                })
                .map(line)
                .collect(),
        };
        if !calls.is_empty()
            && (lines.contains(&mock.line) || calls.iter().any(|l| lines.contains(l)))
        {
            out.push(Finding {
                rule: Rule::MockedUnitUnderTest,
                line: mock.line,
                message: format!(
                    "the test replaces `{}` and then calls it, so it tests the mock; mock its \
                     collaborators instead",
                    mock.name
                ),
            });
        }
    }
    out
}

/// Whether `node` sits in a function or lambda nested in the test `body`: a fake handed to the
/// mock (`side_effect=`, `mockImplementation`) may call the real function it replaces, and that
/// isn't the test calling the mock.
fn in_nested_function(node: Node<'_>, body: Node<'_>) -> bool {
    let mut current = node.parent();
    while let Some(n) = current {
        if n.id() == body.id() {
            return false;
        }
        if matches!(
            n.kind(),
            "function_definition"
                | "lambda"
                | "arrow_function"
                | "function_expression"
                | "function_declaration"
        ) {
            return true;
        }
        current = n.parent();
    }
    false
}

struct Mock {
    /// The mocked function or method.
    name: String,
    /// For a method: the receiver the call must be made on; empty for any receiver.
    receiver: String,
    line: u32,
    /// The mocking call itself, never counted as a call of the mock.
    node_id: usize,
}

fn is_call_to(node: Node<'_>, source: &str, mock: &Mock) -> bool {
    let callee = match node.kind() {
        "call" | "call_expression" => node.child_by_field_name("function"),
        _ => None,
    };
    let Some(callee) = callee else { return false };
    match callee.kind() {
        "identifier" => mock.receiver.is_empty() && text(callee, source) == mock.name,
        "attribute" | "member_expression" => {
            let (object, member) = if callee.kind() == "attribute" {
                ("object", "attribute")
            } else {
                ("object", "property")
            };
            callee
                .child_by_field_name(member)
                .is_some_and(|m| text(m, source) == mock.name)
                && (mock.receiver.is_empty()
                    || callee
                        .child_by_field_name(object)
                        .is_some_and(|o| text(o, source) == mock.receiver))
        }
        _ => false,
    }
}

fn python_patches(test: Node<'_>, source: &str) -> Vec<Mock> {
    descendants(test)
        .into_iter()
        .filter(|n| n.kind() == "call")
        .filter_map(|call| {
            let function = text(call.child_by_field_name("function")?, source);
            let args = call.child_by_field_name("arguments")?;
            let mut segments = function.rsplit('.');
            let target = match (segments.next(), segments.next()) {
                (Some("object"), Some("patch")) => {
                    string_value(args.named_child(1)?, source)?.to_owned()
                }
                (Some("patch"), _) => {
                    let path = string_value(args.named_child(0)?, source)?;
                    path.rsplit('.').next()?.to_owned()
                }
                _ => return None,
            };
            Some(Mock {
                name: target,
                receiver: String::new(),
                line: line(call),
                node_id: call.id(),
            })
        })
        .collect()
}

fn ts_spies(body: Node<'_>, source: &str) -> Vec<Mock> {
    descendants(body)
        .into_iter()
        .filter(|n| n.kind() == "call_expression")
        .filter_map(|call| {
            let function = call.child_by_field_name("function")?;
            let property = text(function.child_by_field_name("property")?, source);
            let replaces = [
                "mockReturnValue",
                "mockResolvedValue",
                "mockRejectedValue",
                "mockImplementation",
            ]
            .iter()
            .any(|p| property.starts_with(p));
            if function.kind() != "member_expression" || !replaces {
                return None;
            }
            let mut object = function.child_by_field_name("object")?;
            loop {
                if object.kind() == "call_expression"
                    && object
                        .child_by_field_name("function")
                        .is_some_and(|f| text(f, source) == "vi.spyOn")
                {
                    break;
                }
                object = match object.kind() {
                    "call_expression" | "member_expression" => object
                        .child_by_field_name("function")
                        .or_else(|| object.child_by_field_name("object"))?,
                    _ => return None,
                };
            }
            let args = object.child_by_field_name("arguments")?;
            Some(Mock {
                name: string_value(args.named_child(1)?, source)?.to_owned(),
                receiver: text(args.named_child(0)?, source).to_owned(),
                line: line(object),
                node_id: object.id(),
            })
        })
        .collect()
}

fn mockall_expectations(body: Node<'_>, source: &str) -> Vec<Mock> {
    let mocks: Vec<String> = descendants(body)
        .into_iter()
        .filter(|n| n.kind() == "let_declaration")
        .filter_map(|decl| {
            let pattern = decl.child_by_field_name("pattern")?;
            let value = decl.child_by_field_name("value")?;
            let callee = text(value.child_by_field_name("function")?, source);
            let (ty, ctor) = callee.rsplit_once("::")?;
            let ty = ty.rsplit("::").next().unwrap_or(ty);
            (value.kind() == "call_expression"
                && ty.starts_with("Mock")
                && matches!(ctor, "new" | "default"))
            .then(|| text(pattern, source).to_owned())
        })
        .collect();
    let mut out = Vec::new();
    for node in descendants(body) {
        if node.kind() != "call_expression" {
            continue;
        }
        let Some(function) = node.child_by_field_name("function") else {
            continue;
        };
        if function.kind() != "field_expression" {
            continue;
        }
        let receiver = function
            .child_by_field_name("value")
            .map(|v| text(v, source));
        let field = function
            .child_by_field_name("field")
            .map(|f| text(f, source));
        if let (Some(receiver), Some(Some(method))) =
            (receiver, field.map(|f| f.strip_prefix("expect_")))
            && mocks.iter().any(|m| m == receiver)
        {
            out.push(Mock {
                name: method.to_owned(),
                receiver: receiver.to_owned(),
                line: line(node),
                node_id: node.id(),
            });
        }
    }
    out
}

/// Lines of `receiver.method(` in `node`'s text, macro arguments included.
fn method_calls_in_text(node: Node<'_>, source: &str, receiver: &str, method: &str) -> Vec<u32> {
    let body = text(node, source);
    let ident = |c: char| c.is_alphanumeric() || c == '_';
    let mut found = Vec::new();
    for (i, _) in body.match_indices(receiver) {
        if body[..i].chars().next_back().is_some_and(ident) {
            continue;
        }
        let rest = body[i + receiver.len()..].trim_start();
        let Some(rest) = rest.strip_prefix('.') else {
            continue;
        };
        let Some(rest) = rest.trim_start().strip_prefix(method) else {
            continue;
        };
        if rest.chars().next().is_some_and(ident) || !rest.trim_start().starts_with('(') {
            continue;
        }
        let newlines = body[..i].matches('\n').count();
        found.push(line(node).saturating_add(u32::try_from(newlines).unwrap_or(u32::MAX)));
    }
    found
}

/// A top-level `vi.mock('<spec>')` of the module the test file is named after, when the tests call
/// what they import from it.
fn mocked_module(
    path: &str,
    root: Node<'_>,
    tests: &[TestFn<'_>],
    source: &str,
    lines: &BTreeSet<u32>,
) -> Vec<Finding> {
    let file = path.rsplit('/').next().unwrap_or(path);
    let stem = file.split('.').next().unwrap_or(file);
    let module_stem = |spec: &str| {
        let last = spec.rsplit('/').next().unwrap_or(spec);
        last.split('.').next().unwrap_or(last).to_owned()
    };
    let mut cursor = root.walk();
    let statements: Vec<Node<'_>> = root.named_children(&mut cursor).collect();
    let mut out = Vec::new();
    for statement in &statements {
        let Some(call) = statement
            .named_child(0)
            .filter(|_| statement.kind() == "expression_statement")
        else {
            continue;
        };
        let is_mock = call.kind() == "call_expression"
            && call
                .child_by_field_name("function")
                .is_some_and(|f| text(f, source) == "vi.mock");
        let spec = call
            .child_by_field_name("arguments")
            .and_then(|a| a.named_child(0))
            .and_then(|a| string_value(a, source));
        let Some(spec) = spec.filter(|s| is_mock && s.starts_with('.') && module_stem(s) == stem)
        else {
            continue;
        };
        let imported = imports_from(&statements, source, |s| {
            s.starts_with('.') && module_stem(s) == stem && strip_ext(s) == strip_ext(spec)
        });
        let calls: Vec<u32> = tests
            .iter()
            .flat_map(|t| descendants(t.body))
            .filter(|n| matches!(n.kind(), "call_expression" | "new_expression"))
            .filter(|n| {
                let callee = n
                    .child_by_field_name("function")
                    .or_else(|| n.child_by_field_name("constructor"));
                callee.is_some_and(|c| imported.contains(text(callee_root(c, source).0, source)))
            })
            .map(line)
            .collect();
        if !calls.is_empty()
            && (lines.contains(&line(call)) || calls.iter().any(|l| lines.contains(l)))
        {
            out.push(Finding {
                rule: Rule::MockedUnitUnderTest,
                line: line(call),
                message: format!(
                    "`{file}` mocks `{spec}`, the module it tests, and then calls it; mock its \
                     dependencies instead"
                ),
            });
        }
    }
    out
}

fn strip_ext(spec: &str) -> &str {
    for ext in [".js", ".ts", ".mjs", ".mts", ".cjs", ".cts", ".tsx", ".jsx"] {
        if let Some(stripped) = spec.strip_suffix(ext) {
            return stripped;
        }
    }
    spec
}

/// Local names bound by imports whose source matches `wanted`.
fn imports_from(
    statements: &[Node<'_>],
    source: &str,
    wanted: impl Fn(&str) -> bool,
) -> BTreeSet<String> {
    let mut names = BTreeSet::new();
    for statement in statements.iter().filter(|s| s.kind() == "import_statement") {
        let from = statement
            .child_by_field_name("source")
            .and_then(|s| string_value(s, source));
        if !from.is_some_and(&wanted) {
            continue;
        }
        for node in descendants(*statement) {
            match node.kind() {
                "import_specifier" => {
                    if let Some(local) = node
                        .child_by_field_name("alias")
                        .or_else(|| node.child_by_field_name("name"))
                    {
                        names.insert(text(local, source).to_owned());
                    }
                }
                "import_clause" | "namespace_import" => {
                    let mut cursor = node.walk();
                    for child in node.named_children(&mut cursor) {
                        if child.kind() == "identifier" {
                            names.insert(text(child, source).to_owned());
                        }
                    }
                }
                _ => {}
            }
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all(source: &str) -> BTreeSet<u32> {
        (1..=u32::try_from(source.lines().count()).unwrap_or(0)).collect()
    }

    fn set(lines: &[u32]) -> BTreeSet<u32> {
        lines.iter().copied().collect()
    }

    fn rules(findings: &[Finding]) -> Vec<(Rule, u32)> {
        findings.iter().map(|f| (f.rule, f.line)).collect()
    }

    fn check(lang: Lang, path: &str, source: &str) -> Vec<(Rule, u32)> {
        rules(&lint(lang, path, source, &all(source)))
    }

    const W: Rule = Rule::WeakAssertion;
    const F: Rule = Rule::FieldByField;
    const M: Rule = Rule::MockedUnitUnderTest;

    #[test]
    fn rule_names_are_stable() {
        assert_eq!(W.as_str(), "weak-assertion");
        assert_eq!(F.as_str(), "field-by-field");
        assert_eq!(M.as_str(), "mocked-unit-under-test");
    }

    #[test]
    fn python_weak_assertions() {
        let src = "\
def test_weak(agent):
    result = agent('hi')
    assert result is not None
    assert result != None
    assert bool(result)
    assert len(result.items) > 0
    assert len(result.messages)
    assert result
    self.assertIsNotNone(result)
    self.assertTrue(len(result))

def test_strong(agent):
    result = agent('hi')
    assert result.text == 'hello'
    assert result.stop_reason == 'end_turn'
    assert isinstance(result, str)
    assert 'a' in result
    assert result.is_done
    assert not result.error
    assert len(result.items) >= 0
    self.assertTrue(result.ok == 1)

def helper(result):
    assert result is not None
";
        assert_eq!(
            check(Lang::Python, "tests/test_a.py", src),
            vec![
                (W, 3),
                (W, 4),
                (W, 5),
                (W, 6),
                (W, 7),
                (W, 8),
                (W, 9),
                (W, 10)
            ]
        );
    }

    #[test]
    fn python_weak_assertion_is_exempt_when_the_value_is_checked_too() {
        let src = "\
def test_guarded(agent):
    result = agent('hi')
    assert result is not None
    assert result.text == 'hello'
";
        assert!(check(Lang::Python, "t.py", src).is_empty());
    }

    #[test]
    fn findings_only_on_changed_lines() {
        let src = "\
def test_weak(agent):
    result = agent('hi')
    assert result is not None
";
        assert!(lint(Lang::Python, "t.py", src, &set(&[1, 2])).is_empty());
        assert_eq!(
            rules(&lint(Lang::Python, "t.py", src, &set(&[3]))),
            vec![(W, 3)]
        );
    }

    #[test]
    fn python_field_by_field() {
        let src = "\
def test_fields(model):
    r = model.parse()
    assert r.role == 'assistant'
    assert r['content'] == []
    self.assertEqual(r.stop, 'end')
    assert r.role == 'assistant'

def test_whole_object(model):
    r = model.parse()
    assert r.a == 1
    assert r.b == 2
    assert r.c == 3
    assert r == expected

def test_two_fields(model):
    r = model.parse()
    assert r.a == 1
    assert r.b == 2
";
        assert_eq!(check(Lang::Python, "t.py", src), vec![(F, 3)]);
        // Unchanged assertions don't count, even when the test is otherwise changed.
        assert!(lint(Lang::Python, "t.py", src, &set(&[1, 2])).is_empty());
        assert_eq!(
            rules(&lint(Lang::Python, "t.py", src, &set(&[5]))),
            vec![(F, 3)]
        );
    }

    #[test]
    fn python_mocking_the_unit_under_test() {
        let src = "\
@patch('strands.agent.agent.run_loop')
def test_mocked(mock_loop):
    run_loop(1)

def test_patch_object():
    with patch.object(Agent, 'invoke') as m:
        agent.invoke('x')

def test_mocker(mocker):
    mocker.patch('a.b.format_message')
    assert format_message('x') == 'y'

def test_collaborator(mocker):
    mocker.patch('a.b.send')
    agent.run()

def test_fake_calls_the_original():
    loads = json.loads

    def overflowing(text):
        if text == 'deep':
            raise RecursionError
        return loads(text)

    with unittest.mock.patch.object(json, 'loads', side_effect=overflowing):
        model.parse('deep')
";
        assert_eq!(
            check(Lang::Python, "t.py", src),
            vec![(M, 1), (M, 6), (M, 10)]
        );
        assert!(lint(Lang::Python, "t.py", src, &set(&[14, 15])).is_empty());
        assert_eq!(
            rules(&lint(Lang::Python, "t.py", src, &set(&[3]))),
            vec![(M, 1)]
        );
    }

    #[test]
    fn typescript_weak_assertions() {
        let src = "\
it('weak', () => {
  const r = run()
  expect(r).toBeDefined()
  expect(r.items).toBeTruthy()
  expect(r.error).toBeFalsy()
  expect(r.next).not.toBeNull()
  expect(r.prev).not.toBeUndefined()
})
test('strong', () => {
  const r = run()
  expect(r).not.toBeDefined()
  expect(r).toBeNull()
  expect(r.items).toHaveLength(2)
})
test('guarded', () => {
  const r = run()
  expect(r).toBeDefined()
  expect(r.text).toBe('hi')
})
";
        assert_eq!(
            check(Lang::TypeScript, "a.test.ts", src),
            vec![(W, 3), (W, 4), (W, 5), (W, 6), (W, 7)]
        );
        assert!(lint(Lang::TypeScript, "a.test.ts", src, &set(&[1, 2])).is_empty());
    }

    #[test]
    fn typescript_field_by_field() {
        let src = "\
it('fields', () => {
  expect(r.role).toBe('assistant')
  expect(r['content']).toEqual([])
  expect(r.stop).toStrictEqual('end')
})
it('whole', () => {
  expect(r.a).toBe(1)
  expect(r.b).toBe(2)
  expect(r.c).toBe(3)
  expect(r).toEqual({ a: 1, b: 2, c: 3 })
})
";
        assert_eq!(check(Lang::TypeScript, "a.test.ts", src), vec![(F, 2)]);
        assert!(lint(Lang::TypeScript, "a.test.ts", src, &set(&[1, 5])).is_empty());
    }

    #[test]
    fn typescript_mocking_the_unit_under_test() {
        let src = "\
it('spied', () => {
  vi.spyOn(agent, 'invoke').mockResolvedValue('x')
  agent.invoke('hi')
})
it('pure spy', () => {
  const spy = vi.spyOn(agent, 'invoke')
  agent.invoke('hi')
})
it('collaborator', () => {
  vi.spyOn(model, 'stream').mockImplementation(() => fake)
  agent.invoke('hi')
})
";
        assert_eq!(check(Lang::TypeScript, "agent.test.ts", src), vec![(M, 2)]);
        assert!(lint(Lang::TypeScript, "agent.test.ts", src, &set(&[1, 4, 5])).is_empty());
    }

    #[test]
    fn typescript_mocking_the_module_under_test() {
        let src = "\
import { Agent } from '../agent.js'
import { helper } from '../helper.js'
vi.mock('../agent.js')
vi.mock('../helper.js')
it('runs', () => {
  new Agent().run()
  helper()
})
";
        assert_eq!(
            check(Lang::TypeScript, "src/__tests__/agent.test.ts", src),
            vec![(M, 3)]
        );
        // Another module's tests may mock it.
        assert!(check(Lang::TypeScript, "src/__tests__/runner.test.ts", src).is_empty());
        assert!(lint(Lang::TypeScript, "agent.test.ts", src, &set(&[1, 7])).is_empty());
        let unused = "\
import { Agent } from '../agent'
vi.mock('../agent')
it('other', () => {
  other()
})
";
        assert!(check(Lang::TypeScript, "agent.test.ts", unused).is_empty());
    }

    #[test]
    fn rust_weak_assertions() {
        let src = "\
#[test]
fn weak() {
    let r = run();
    assert!(r.is_some());
    assert!(r.next.is_ok());
    assert!(parse(\"x\").is_err());
    assert!(!r.items.is_empty());
    assert!(!r.prev.is_none());
}

#[tokio::test]
async fn strong() {
    let r = run();
    assert!(r.enabled);
    assert!(r.items.is_empty());
    assert_eq!(r.text, \"hi\");
}

#[test]
fn guarded() {
    let r = run();
    assert!(r.is_some());
    assert_eq!(r.unwrap().text, \"hi\");
}
";
        assert_eq!(
            check(Lang::Rust, "src/x/tests.rs", src),
            vec![(W, 4), (W, 5), (W, 6), (W, 7), (W, 8)]
        );
        assert!(lint(Lang::Rust, "tests.rs", src, &set(&[1, 2, 3])).is_empty());
    }

    #[test]
    fn rust_field_by_field() {
        let src = "\
#[test]
fn fields() {
    assert_eq!(r.role, \"assistant\");
    assert_eq!(r.content, vec![]);
    assert_eq!(\"end\", r.stop);
}

#[test]
fn whole() {
    assert_eq!(r.a, 1);
    assert_eq!(r.b, 2);
    assert_eq!(r.c, 3);
    assert_eq!(r, expected);
}

#[test]
fn calls_are_not_fields() {
    assert_eq!(r.a(), 1);
    assert_eq!(r.b(), 2);
    assert_eq!(r.c(), 3);
}
";
        assert_eq!(check(Lang::Rust, "tests.rs", src), vec![(F, 3)]);
        assert!(lint(Lang::Rust, "tests.rs", src, &set(&[1, 2])).is_empty());
    }

    #[test]
    fn rust_mocking_the_unit_under_test() {
        let src = "\
#[test]
fn mocked() {
    let mut model = MockModel::new();
    model.expect_stream().returning(|| Ok(()));
    assert_eq!(model.stream(), Ok(()));
}

#[test]
fn collaborator() {
    let mut model = MockModel::new();
    model.expect_stream().returning(|| Ok(()));
    let agent = Agent::new(model);
    agent.run();
}
";
        assert_eq!(check(Lang::Rust, "tests.rs", src), vec![(M, 4)]);
        assert!(lint(Lang::Rust, "tests.rs", src, &set(&[1, 2, 3])).is_empty());
        assert_eq!(
            rules(&lint(Lang::Rust, "tests.rs", src, &set(&[5]))),
            vec![(M, 4)]
        );
    }

    #[test]
    fn non_test_functions_are_not_linted() {
        let py = "def make(r):\n    assert r is not None\n";
        assert!(check(Lang::Python, "t.py", py).is_empty());
        let ts = "function helper(r) {\n  expect(r).toBeDefined()\n}\n";
        assert!(check(Lang::TypeScript, "t.test.ts", ts).is_empty());
        let rs = "fn helper(r: Option<u8>) {\n    assert!(r.is_some());\n}\n";
        assert!(check(Lang::Rust, "t.rs", rs).is_empty());
    }

    #[test]
    fn split_args_respects_nesting_and_strings() {
        assert_eq!(
            split_args("f(a, b), \"x, y\", [1, 2]"),
            vec!["f(a, b)", "\"x, y\"", "[1, 2]"]
        );
        assert!(split_args("").is_empty());
    }
}
