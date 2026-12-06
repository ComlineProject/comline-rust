//
use comline_core::schema::ir::frozen::types::{Literal, TypeRef};

//
use genco::prelude::*;



/// Produces a Rust type alias from an IDL alias
pub fn render_type_alias(docstring: &str, name: &str, ty: &TypeRef, val: &Option<Literal>) -> Tokens<Rust> {
    quote!()
}
