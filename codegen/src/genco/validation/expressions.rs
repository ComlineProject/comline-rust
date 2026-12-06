//! A check's condition and message, as the Rust expressions that compute
//! them.
//!
//! Every check is total. Lengths and integers widen to `i128` (no `usize` or
//! `u64` value overflows it), floats to `f64`, and nothing indexes - so a
//! failing condition is a failed check, never a panic.

//
use crate::message;

//
use comline_codegen::validation::{Check, Value};
use comline_core::schema::ir::frozen::types::{
    CompareOp, Comparison, Condition, LogicalOp, Operand, PrimitiveType, TypeRef,
};

//
use eyre::{eyre, Result};



/// What an operand is, for deciding how two of them compare.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Integer,
    Float,
    Text,
    Bool,
}


/// `expr` over `value` (a reference to a `base`), as a `bool` expression.
pub fn condition(expr: &Condition, check: &Check, base: &TypeRef) -> Result<String> {
    // No precedence in the grammar: grouped left to right, so
    // `a and b or c` is `((a) && (b)) || (c)`.
    let mut text = comparison(&expr.first, check, base)?;
    for (op, next) in &expr.rest {
        let op = match op {
            LogicalOp::And => "&&",
            LogicalOp::Or => "||",
        };
        text = format!("({text}) {op} ({})", comparison(next, check, base)?);
    }
    Ok(text)
}


/// The expression producing a failed check's message, from its `template`.
pub fn message(template: &str, check: &Check, base: &TypeRef) -> String {
    let rendered = message::render_with(template, |placeholder| match placeholder {
        "value.name" => Some("path".to_string()),
        "value.length" => length_expr(base, check).ok(),
        "value" => match base.as_primitive() {
            Some(PrimitiveType::String) => Some("AsRef::<str>::as_ref(value)".to_string()),
            Some(_) => Some("value".to_string()),
            None => None,
        },
        _ => {
            let name = placeholder.strip_prefix("params.")?;
            // An integer typed `i128`, the width every bound fits: a bare
            // literal argument is an `i32`, and `u32::MAX` doesn't fit one.
            check.param(name).map(|value| match value {
                Value::Integer(i) => format!("{i}i128"),
                other => value_text(other),
            })
        },
    });

    if rendered.args.is_empty() {
        format!("{:?}.into()", rendered.literal())
    } else {
        format!("format!({:?}, {})", rendered.format, rendered.args.join(", "))
    }
}


/// A bound property as a Rust literal.
pub fn value_text(value: &Value) -> String {
    match value {
        Value::Integer(i) => i.to_string(),
        Value::Bool(b) => b.to_string(),
        Value::String(s) => format!("{s:?}"),
    }
}


fn comparison(cmp: &Comparison, check: &Check, base: &TypeRef) -> Result<String> {
    let (mut left, left_kind) = operand(&cmp.left, check, base)?;
    let (mut right, right_kind) = operand(&cmp.right, check, base)?;

    match (left_kind, right_kind) {
        // Two bare literals: nothing casts either side, so name the width
        // rather than let `i32` overflow on a `u64::MAX` bound.
        (Kind::Integer, Kind::Integer) if !left.contains(" as ") && !right.contains(" as ") => {
            right = format!("{right}i128");
        },
        (a, b) if a == b => {},
        // Numbers compare by value: an integer meets a float as a float.
        (Kind::Integer, Kind::Float) => left = format!("({left} as f64)"),
        (Kind::Float, Kind::Integer) => right = format!("({right} as f64)"),
        (a, b) => {
            return Err(eyre!(
                "validator '{}': can't compare {a:?} with {b:?} in `{} {} {}`",
                check.validator,
                operand_text(&cmp.left),
                op_text(cmp.op),
                operand_text(&cmp.right)
            ))
        },
    }

    Ok(format!("{left} {} {right}", op_text(cmp.op)))
}


fn op_text(op: CompareOp) -> &'static str {
    match op {
        CompareOp::Eq => "==",
        CompareOp::Ne => "!=",
        CompareOp::Ge => ">=",
        CompareOp::Le => "<=",
        CompareOp::Gt => ">",
        CompareOp::Lt => "<",
    }
}


fn operand_text(operand: &Operand) -> String {
    match operand {
        Operand::Path(segments) => segments.join("."),
        Operand::Integer(i) => i.to_string(),
        Operand::String(s) => format!("{s:?}"),
    }
}


/// An operand as a Rust expression, and its kind.
fn operand(operand: &Operand, check: &Check, base: &TypeRef) -> Result<(String, Kind)> {
    match operand {
        Operand::Integer(i) => Ok((i.to_string(), Kind::Integer)),
        Operand::String(s) => Ok((format!("{s:?}"), Kind::Text)),
        Operand::Path(segments) => {
            let segments: Vec<&str> = segments.iter().map(String::as_str).collect();
            path_operand(&segments, check, base)
        },
    }
}


fn path_operand(segments: &[&str], check: &Check, base: &TypeRef) -> Result<(String, Kind)> {
    match segments {
        ["value"] => value_operand(base)
            .ok_or_else(|| eyre!("validator '{}': `value` of type `{base}` can't be compared", check.validator)),
        ["value", "length"] => Ok((length_expr(base, check)?, Kind::Integer)),
        ["value", "name"] => Ok(("path.as_str()".to_string(), Kind::Text)),
        ["params", name] => match check.param(name) {
            Some(Value::Integer(i)) => Ok((i.to_string(), Kind::Integer)),
            Some(Value::Bool(b)) => Ok((b.to_string(), Kind::Bool)),
            Some(Value::String(s)) => Ok((format!("{s:?}"), Kind::Text)),
            None => Err(eyre!("validator '{}' has no property '{name}'", check.validator)),
        },
        _ => Err(eyre!(
            "validator '{}': `{}` isn't something a check can read",
            check.validator,
            segments.join(".")
        )),
    }
}


fn value_operand(base: &TypeRef) -> Option<(String, Kind)> {
    let p = base.as_primitive()?;
    Some(if p == PrimitiveType::String {
        ("AsRef::<str>::as_ref(value)".to_string(), Kind::Text)
    } else if p == PrimitiveType::Bool {
        ("*value".to_string(), Kind::Bool)
    } else if p.is_float() {
        ("(*value as f64)".to_string(), Kind::Float)
    } else {
        ("(*value as i128)".to_string(), Kind::Integer)
    })
}


/// `value.length`: Unicode scalar values for a string, elements for an
/// array (core fixes the meaning, so every target counts the same).
fn length_expr(base: &TypeRef, check: &Check) -> Result<String> {
    match base {
        TypeRef::Primitive(PrimitiveType::String) => Ok("(value.chars().count() as i128)".to_string()),
        TypeRef::Array { .. } => Ok("(value.len() as i128)".to_string()),
        _ => Err(eyre!("validator '{}': `value.length` isn't defined for `{base}`", check.validator)),
    }
}
