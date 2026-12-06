//
use crate::genco::{bounds, context::FileContext, validation};
use crate::ident::ident;
use super::fields::render_fields;

//
use comline_core::schema::ir::frozen::unit_items::Struct;

//
use eyre::Result;
use genco::prelude::*;



/// A data struct: its fields, serialized by serde's derive, or with
/// `@max_depth` through a definition that counts the nesting
/// ([`bounds::render_depth`]).
pub fn render_struct(fcx: &FileContext, item: &Struct) -> Result<rust::Tokens> {
    let name = ident(&item.name);

    let members = validation::field_members(fcx, &item.name, &item.fields)?;
    if validation::any_checks(&members) {
        todo!("`{}` has validators to render, which `genco::validation` doesn't port yet", item.name)
    }

    if let Some(max) = comline_codegen::bounds::max_depth(&item.parameters) {
        return Ok(quote! {
            #[derive(Debug, Clone)]
            pub struct $(&name) {
                $(render_fields(fcx, &item.fields, false)?)
            }

            $(bounds::render_depth(fcx, &name, max, render_fields(fcx, &item.fields, true)?))
        });
    }

    Ok(quote! {
        #[derive(Debug, Clone, $(fcx.mark("Serialize")), $(fcx.mark("Deserialize")))]
        pub struct $name {
            $(render_fields(fcx, &item.fields, true)?)
        }
    })
}



#[cfg(test)]
mod tests {
    //
    use super::*;

    //
    use crate::genco::context::{test_request, Context};

    //
    use comline_core::schema::ir::frozen::types::{PrimitiveType, TypeRef};
    use comline_core::schema::ir::frozen::unit::FrozenUnit;
    use comline_core::schema::ir::frozen::unit_items::Field;

    //
    use indoc::indoc;


    fn field(name: &str, ty: TypeRef, optional: bool) -> FrozenUnit {
        FrozenUnit::Field(Field {
            docstring: None, parameters: vec![], optional, name: name.into(), ty, default: None, span: (0, 0),
        })
    }

    #[test]
    fn struct_is_correct() {
        let item = Struct {
            docstring: None,
            parameters: vec![],
            name: "Foo".into(),
            fields: vec![
                field("count", TypeRef::Primitive(PrimitiveType::U32), false),
                field("type", TypeRef::Primitive(PrimitiveType::String), true),
                field(
                    "digest",
                    TypeRef::Array { element: Box::new(TypeRef::Primitive(PrimitiveType::U8)), length: Some(64), max: None },
                    false,
                ),
            ],
            span: (0, 0),
        };
        let req = test_request(vec![("test".into(), vec![FrozenUnit::Struct(item.clone())])]);
        let ctx = Context::new(&req).unwrap();
        let fcx = FileContext::new(&ctx, "test", &req.schemas[0].1);

        pretty_assertions::assert_eq!(
            render_struct(&fcx, &item).unwrap().to_file_string().unwrap(),
            indoc! {r#"
                use serde::{Deserialize, Serialize};

                #[derive(Debug, Clone, Serialize, Deserialize)]
                pub struct Foo {
                    pub count: u32,
                    pub r#type: Option<String>,
                    #[serde(with = "serde_big_array::BigArray")]
                    pub digest: [u8; 64],
                }
            "#}
        );
        assert!(fcx.needs.borrow().big_array);
    }
}
