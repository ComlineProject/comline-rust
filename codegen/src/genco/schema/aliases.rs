//
use crate::genco::{context::FileContext, types::render_type};
use crate::ident::ident;

//
use comline_core::schema::ir::frozen::unit_items::TypeAlias;

//
use genco::prelude::*;



/// `type NAME = TARGET;`: transparent like Rust's own `type`, not a newtype.
/// The target goes through the same mapping as any field's type.
pub fn render_type_alias(fcx: &FileContext, alias: &TypeAlias) -> Tokens<Rust> {
    quote! {
        pub type $(ident(&alias.name)) = $(render_type(fcx, &alias.target));
    }
}
