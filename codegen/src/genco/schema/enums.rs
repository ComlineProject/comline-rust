//
use crate::genco::{context::FileContext, ident::serde_rename};
use crate::ident::ident;

//
use comline_core::schema::ir::frozen::unit::FrozenUnit;
use comline_core::schema::ir::frozen::unit_items::Enum;

//
use genco::prelude::*;



/// A C-like enum: one unit variant per schema variant, each serialized by
/// its schema name.
pub fn render_enum(fcx: &FileContext, item: &Enum) -> Tokens<Rust> {
    let variants = item.variants.iter().filter_map(|variant| match variant {
        FrozenUnit::EnumVariant(name, _) => Some(render_variant(name)),
        _ => None,
    });

    quote! {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, $(fcx.mark("Serialize")), $(fcx.mark("Deserialize")))]
        pub enum $(ident(&item.name)) {
            $(for variant in variants => $variant$['\r'])
        }
    }
}


fn render_variant(name: &str) -> Tokens<Rust> {
    quote! {
        $(serde_rename(name))
        $(ident(name)),
    }
}



#[cfg(test)]
mod tests {
    //
    use super::*;

    //
    use crate::genco::context::{test_request, Context};

    //
    use indoc::indoc;


    #[test]
    pub fn enum_is_correct() {
        let item = Enum {
            docstring: None,
            name: "Foo".to_owned(),
            variants: vec![
                FrozenUnit::EnumVariant("One".to_owned(), (0, 0)),
                // A keyword that can't be raw keeps its wire name.
                FrozenUnit::EnumVariant("self".to_owned(), (0, 0)),
            ],
            span: (0, 0),
        };
        let req = test_request(vec![("test".into(), vec![FrozenUnit::Enum(item.clone())])]);
        let ctx = Context::new(&req).unwrap();
        let fcx = FileContext::new(&ctx, "test", &req.schemas[0].1);

        pretty_assertions::assert_eq!(
            render_enum(&fcx, &item).to_file_string().unwrap(),
            indoc! {r#"
                use serde::{Deserialize, Serialize};

                #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
                pub enum Foo {
                    One,
                    #[serde(rename = "self")]
                    self_,
                }
            "#}
        );
    }
}
