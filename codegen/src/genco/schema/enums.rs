//
use crate::genco::ident::serde_rename;

//
use comline_core::schema::ir::frozen::unit::FrozenUnit;
use comline_core::schema::ir::frozen::unit_items;

//
use genco::prelude::*;


/// Produces a Rust enum from an IDS enum
pub fn render_enum(variants: &[FrozenUnit]) -> Tokens<Rust> {
    let name = "Foo";

    let mut toks_variants = vec![];

    // First lets generate the tokens of the variants of this enum
    for variant in variants {
        if let FrozenUnit::EnumVariant(variant_name, _) = variant {
            toks_variants.push(render_variant(variant_name));
        }
    }

    // Now lets make the tokens of the whole enum
    let toks: rust::Tokens = quote! {
        #[derive(Debug, Clone, Copy, PartialEq, Eq)]
        #[derive(Serialize, Deserialize)]
        pub enum $name {
            $toks_variants
        }
    };

    toks
}


pub fn render_variant(name: &str) -> Tokens<Rust> {
    let clean_name = serde_rename(name);

    quote! {    $clean_name$['\n']}
}


#[cfg(test)]
mod tests {
    //
    use comline_core::schema::ir::frozen::unit::FrozenUnit;
    use comline_core::schema::ir::frozen::unit_items;
    use indoc::indoc;

    
    #[test]
    pub fn enum_is_correct() {
        let variants = &[
            FrozenUnit::Enum(unit_items::Enum {
                docstring: None, name: "Foo".to_owned(),
                variants: vec![
                    FrozenUnit::EnumVariant("One".to_owned(), (0, 0))
                ],
                span: (0, 0)
            })
        ];
        
        pretty_assertions::assert_eq!(
            super::render_enum(variants).to_file_string().unwrap(),
            indoc! {r#"
                #[derive(Debug, Clone, Copy, PartialEq, Eq)]
                #[derive(Serialize, Deserialize)]
                pub enum Foo {
                    One
                }
            "#}
        );
    }
}
