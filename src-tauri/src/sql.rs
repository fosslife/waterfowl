//! SQL text helpers shared by the drivers and the exporters.
//!
//! Identifiers (schemas, tables, columns, type names) cannot be bound as
//! parameters, so anything that splices one into a statement must go
//! through these.

/// Append `name` as a quoted SQL identifier, doubling any embedded quote.
/// Always quoting keeps mixed-case and reserved-word identifiers working
/// without a keyword list.
pub(crate) fn push_ident(name: &str, out: &mut String) {
    out.reserve(name.len() + 2);
    out.push('"');
    for ch in name.chars() {
        if ch == '"' {
            out.push('"');
        }
        out.push(ch);
    }
    out.push('"');
}

/// `name` as a quoted SQL identifier.
pub(crate) fn quote_ident(name: &str) -> String {
    let mut s = String::new();
    push_ident(name, &mut s);
    s
}

/// `schema.name`, each part quoted.
pub(crate) fn qualified(schema: &str, name: &str) -> String {
    let mut s = String::new();
    push_ident(schema, &mut s);
    s.push('.');
    push_ident(name, &mut s);
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quotes_plain_identifier() {
        assert_eq!(quote_ident("users"), r#""users""#);
    }

    #[test]
    fn doubles_embedded_quotes() {
        assert_eq!(quote_ident(r#"a"b"#), r#""a""b""#);
        // A name crafted to break out of the quotes stays one identifier.
        assert_eq!(
            quote_ident(r#"x"; DROP TABLE t; --"#),
            r#""x""; DROP TABLE t; --""#
        );
    }

    #[test]
    fn qualifies_schema_and_name() {
        assert_eq!(
            qualified("public", r#"My"Table"#),
            r#""public"."My""Table""#
        );
    }
}
