//
use crate::genco::{context::FileContext, types::primitive_type};
use super::render_docs;

//
use comline_codegen::validation::Value;
use comline_core::schema::ir::frozen::types::PrimitiveType;
use comline_core::schema::ir::frozen::unit_items::Constant;

//
use genco::prelude::*;



/// `const MAX_RETRIES: u8 = 5` → `pub const MAX_RETRIES: u8 = 5;`, with its
/// docstring.
///
/// The type is the declared one, never inferred from the value. A text
/// constant is `&str`: a `String` can't be built in a `const`, and the
/// `'static` a `const` would take is what clippy's
/// `redundant_static_lifetimes` fires on.
///
/// Validation refuses a constant that isn't a primitive with a value of its
/// type, so the empty renders below aren't reachable from a real build.
pub fn render_constant(fcx: &FileContext, constant: &Constant) -> Tokens<Rust> {
    let Some(primitive) = constant.ty.as_primitive() else { return quote!() };
    // A constant can name another, or an integer type's bound (core#168):
    // it's written as the value that comes to, as a literal is.
    let Some(Ok(value)) = constant.value.as_ref().map(|literal| fcx.ctx.validation.value(fcx.namespace, literal)) else {
        return quote!();
    };

    let (ty, value) = match (primitive, value) {
        (PrimitiveType::String, Value::String(text)) => ("&str", format!("{text:?}")),
        // A float written as an integer (`= 2`) needs a decimal point to be
        // a float in Rust.
        (p, Value::Integer(i)) if p.is_float() => (primitive_type(p), format!("{i}.0")),
        (p, Value::Integer(i)) if p.is_integer() => (primitive_type(p), i.to_string()),
        (PrimitiveType::Bool, Value::Bool(b)) => ("bool", b.to_string()),
        _ => return quote!(),
    };

    quote! {
        $(render_docs(constant.docstring.as_deref()))
        pub const $(constant.name.as_str()): $ty = $value;
    }
}

