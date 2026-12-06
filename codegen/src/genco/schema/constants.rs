//
use comline_core::schema::ir::frozen::unit_items::Constant;

//
use genco::prelude::*;



/// Produces a Rust constant from an IDL constant
pub fn render_constant(constant: &Constant) -> Tokens<Rust> {
    quote!()
}
