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
    let validate_impl = validation::render_validate_impl(fcx, &name, "", &members)?;

    // A depth limit (`@max_depth`): serde derives on a `remote` definition,
    // and the struct's own impls count the nesting around it. Decoding runs
    // the checks itself then, with no shadow type.
    if let Some(max) = comline_codegen::bounds::max_depth(&item.parameters) {
        let validate = validation::checks_on_decode(fcx, &members).then(|| validation::render_validate_call(fcx));
        let fields = render_fields(fcx, &item.fields, true)?;

        return Ok(quote! {
            #[derive(Debug, Clone)]
            pub struct $(&name) {
                $(render_fields(fcx, &item.fields, false)?)
            }

            $(bounds::render_depth(fcx, &name, max, fields, validate))
            $(if !validate_impl.is_empty() {
                $['\n']
                $validate_impl
            })
        });
    }

    let fields = render_fields(fcx, &item.fields, true)?;
    let shadow = validation::render_decode_shadow(fcx, &name, &members, fields.clone());

    Ok(quote! {
        #[derive(Debug, Clone, $(fcx.mark("Serialize")), $(fcx.mark("Deserialize")))]
        $(validation::render_try_from_attribute(fcx, &name, &members))
        pub struct $(&name) {
            $fields
        }
        $(if !validate_impl.is_empty() {
            $['\n']
            $validate_impl
        })
        $(if !shadow.is_empty() {
            $['\n']
            $shadow
        })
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

    /// A `char[N]` over 32 is a `String` with an exact length, so it goes
    /// through its bound's `with` alone, not `serde_big_array` as well
    /// (comline-rust#187).
    #[test]
    fn a_long_exact_string_isnt_a_big_array() {
        let item = Struct {
            docstring: None,
            parameters: vec![],
            name: "Article".into(),
            fields: vec![field(
                "title",
                TypeRef::Array { element: Box::new(TypeRef::Primitive(PrimitiveType::Char)), length: Some(64), max: None },
                false,
            )],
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
                pub struct Article {
                    #[serde(with = "__comline_bounds::chars_64")]
                    pub title: String,
                }
            "#}
        );
        assert!(!fcx.needs.borrow().big_array);
    }

    #[test]
    fn a_depth_limited_struct_runs_its_checks_when_decoded() {
        use comline_codegen::validation::ValidateOnDecode;
        use comline_core::schema::ir::compiler::interpreter::incremental::IncrementalInterpreter;
        use comline_core::schema::ir::compiler::Compile;

        let units = IncrementalInterpreter::from_source(indoc! {r#"
            validator Short for string {
                validate {
                    assert(value.length <= 4, "too long")
                }
            }

            @max_depth = 8
            struct Node {
                @validators = [Short]
                label: string
                children: Node[]
            }
        "#});
        let mut req = test_request(vec![("test".into(), units)]);
        req.validate_on_decode = ValidateOnDecode::First;
        let ctx = Context::new(&req).unwrap();
        let fcx = FileContext::new(&ctx, "test", &req.schemas[0].1);
        let FrozenUnit::Struct(item) = req.schemas[0].1.iter().find(|u| matches!(u, FrozenUnit::Struct(_))).unwrap()
        else { unreachable!() };

        let rendered = render_struct(&fcx, item).unwrap().to_file_string().unwrap();
        // Decoding checks through the depth count, with no shadow type.
        assert!(rendered.contains("let value = r?;"), "{rendered}");
        assert!(
            rendered.contains(
                "comline_runtime::validation::Validate::validate_first(&value).map_err(serde::de::Error::custom)?;"
            ),
            "{rendered}"
        );
        assert!(rendered.contains("impl comline_runtime::validation::Validate for Node {"), "{rendered}");
        assert!(rendered.contains("message: \"too long\".into(),"), "{rendered}");
        assert!(!rendered.contains("Unchecked"), "{rendered}");
        assert!(fcx.needs.borrow().runtime);
    }
}
