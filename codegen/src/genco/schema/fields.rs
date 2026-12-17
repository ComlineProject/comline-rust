//
use crate::genco::{bounds, context::FileContext, ident::serde_rename, types::render_type};
use crate::ident::ident;

//
use comline_core::schema::ir::frozen::{types::{PrimitiveType, TypeRef}, unit::FrozenUnit};
use comline_core::schema::ir::frozen::unit_items;

//
use eyre::Result;
use genco::prelude::*;



/// The fields of a struct or error, `pub name: Type,` each. With `serde`,
/// each is preceded by the attributes serde reads it through: a big array's,
/// its bound's ([`bounds::attribute`]) and its wire name's.
pub fn render_fields(fcx: &FileContext, fields: &[FrozenUnit], serde: bool) -> Result<rust::Tokens> {
    let mut tokens = rust::Tokens::new();

    for field in fields {
        let FrozenUnit::Field(unit_items::Field { name, ty, optional, .. }) = field else { continue };

        if serde {
            // serde's own derive covers arrays up to 32; past that the field
            // goes through `serde_big_array`. `checks` has already refused
            // the cases this attribute can't reach.
            if !*optional && is_big_array(ty) {
                fcx.needs.borrow_mut().big_array = true;
                quote_in!(tokens => #[serde(with = "serde_big_array::BigArray")]);
                tokens.push();
            }
            for attribute in [bounds::attribute(fcx, ty, *optional)?, serde_rename(name)] {
                if !attribute.is_empty() {
                    tokens.append(attribute);
                    tokens.push();
                }
            }
        }

        let ty = render_type(fcx, ty);
        let ty = if *optional { quote!($(fcx.mark("Option"))<$ty>) } else { ty };
        quote_in!(tokens => pub $(ident(name)): $ty,);
        tokens.push();
    }

    Ok(tokens)
}


/// A fixed array longer than the 32 elements serde's derive covers. A
/// `char[N]` isn't one: it's a `String`, checked by its bound's own `with`.
fn is_big_array(ty: &TypeRef) -> bool {
    matches!(
        ty,
        TypeRef::Array { element, length: Some(n), .. }
            if *n > 32 && **element != TypeRef::Primitive(PrimitiveType::Char)
    )
}
