//! A deliberately small template language.
//!
//! - `{{ name }}` — the variable, HTML-escaped when rendering HTML.
//! - `{{{ name }}}` — the variable, raw. For trusted markup only.
//! - `{{ name | fallback text }}` — used when the variable is missing or empty.
//! - `{{ user.first_name }}` — dotted paths into nested objects.
//!
//! Missing variables render as empty rather than failing the send: one contact
//! without a first name should not stop a broadcast to ten thousand others.

use serde_json::{Map, Value};

fn lookup<'a>(vars: &'a Map<String, Value>, path: &str) -> Option<&'a Value> {
    let mut parts = path.split('.');
    let mut cur = vars.get(parts.next()?)?;
    for p in parts {
        cur = cur.as_object()?.get(p)?;
    }
    Some(cur)
}

fn as_text(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

pub fn escape_html(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

/// Render `src`. With `html`, `{{ }}` output is escaped.
pub fn render(src: &str, vars: &Map<String, Value>, html: bool) -> String {
    let mut out = String::with_capacity(src.len());
    let mut rest = src;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let after = &rest[start..];
        let (raw, open, close) = if after.starts_with("{{{") { (true, 3, "}}}") } else { (false, 2, "}}") };
        let Some(end) = after[open..].find(close) else {
            // Unterminated tag: keep it literally rather than eat the rest.
            out.push_str(after);
            return out;
        };
        let expr = after[open..open + end].trim();
        let (name, fallback) = match expr.split_once('|') {
            Some((n, f)) => (n.trim(), Some(f.trim())),
            None => (expr, None),
        };
        let value = lookup(vars, name).map(as_text).filter(|s| !s.is_empty());
        let value = value.unwrap_or_else(|| fallback.unwrap_or("").to_string());
        if html && !raw {
            out.push_str(&escape_html(&value));
        } else {
            out.push_str(&value);
        }
        rest = &after[open + end + close.len()..];
    }
    out.push_str(rest);
    out
}

/// Variable names a template refers to — shown in the platform so whoever
/// writes the send call knows what to pass.
pub fn variables(src: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = src;
    while let Some(start) = rest.find("{{") {
        let after = rest[start..].trim_start_matches('{');
        let Some(end) = after.find("}}") else { break };
        let expr = after[..end].trim_end_matches('}');
        let name = expr.split('|').next().unwrap_or("").trim().to_string();
        if !name.is_empty() && !names.contains(&name) {
            names.push(name);
        }
        rest = &after[end..];
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn vars() -> Map<String, Value> {
        json!({"name": "Ada <3", "n": 3, "user": {"city": "Paris"}, "empty": ""})
            .as_object()
            .unwrap()
            .clone()
    }

    #[test]
    fn substitutes_and_escapes() {
        let v = vars();
        assert_eq!(render("Hi {{name}}!", &v, false), "Hi Ada <3!");
        assert_eq!(render("Hi {{ name }}!", &v, true), "Hi Ada &lt;3!");
        assert_eq!(render("Hi {{{ name }}}!", &v, true), "Hi Ada <3!");
        assert_eq!(render("{{n}} items in {{user.city}}", &v, false), "3 items in Paris");
    }

    #[test]
    fn fallbacks_and_missing() {
        let v = vars();
        assert_eq!(render("Hi {{ first_name | there }}", &v, false), "Hi there");
        assert_eq!(render("Hi {{ empty | there }}", &v, false), "Hi there");
        assert_eq!(render("[{{ nope }}]", &v, false), "[]");
        assert_eq!(render("broken {{ tag", &v, false), "broken {{ tag");
    }

    #[test]
    fn lists_variables() {
        assert_eq!(
            variables("{{a}} {{{ b }}} {{ c | x }} {{a}}"),
            vec!["a".to_string(), "b".into(), "c".into()]
        );
    }
}
