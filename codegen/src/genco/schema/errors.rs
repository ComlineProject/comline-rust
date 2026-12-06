//
use crate::genco::{context::FileContext, validation};
use crate::ident::ident;
use crate::message;
use super::fields::render_fields;

//
use comline_core::schema::ir::frozen::unit::FrozenUnit;
use comline_core::schema::ir::frozen::unit_items::{self, Error};

//
use eyre::Result;
use genco::prelude::*;



/// A schema `error`: a struct of its fields that displays as its `message`
/// and is a `core::error::Error`, with the validation a struct gets.
pub fn render_error(fcx: &FileContext, item: &Error) -> Result<rust::Tokens> {
    let name = ident(&item.name);

    let members = validation::field_members(fcx, &item.name, &item.fields)?;
    let validate_impl = validation::render_validate_impl(fcx, &name, "", &members)?;
    let fields = render_fields(fcx, &item.fields, true)?;
    let shadow = validation::render_decode_shadow(fcx, &name, &members, fields.clone());

    // `{self.field}` in the message reads the error's own field.
    let field_names: Vec<String> = item.fields
        .iter()
        .filter_map(|f| match f {
            FrozenUnit::Field(unit_items::Field { name, .. }) => Some(name.clone()),
            _ => None,
        })
        .collect();
    let write = message::render(&item.message, &field_names).write_call("f");

    Ok(quote! {
        #[derive(Debug, Clone, PartialEq, $(fcx.mark("Serialize")), $(fcx.mark("Deserialize")))]
        $(validation::render_try_from_attribute(fcx, &name, &members))
        pub struct $(&name) {
            $fields
        }

        impl core::fmt::Display for $(&name) {
            fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                $write
            }
        }

        impl core::error::Error for $(&name) {}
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
    use comline_core::schema::ir::frozen::unit_items::Field;

    //
    use indoc::indoc;


    fn error(message: &str, fields: Vec<FrozenUnit>) -> Error {
        Error {
            docstring: None,
            parameters: vec![],
            ordinal: 1,
            imported_from: None,
            name: "TooLong".into(),
            message: message.into(),
            fields,
            span: Some((0, 0)),
            message_span: None,
            uninterpolated: vec![],
        }
    }

    fn rendered(item: Error) -> String {
        let req = test_request(vec![("test".into(), vec![FrozenUnit::Error(item.clone())])]);
        let ctx = Context::new(&req).unwrap();
        let fcx = FileContext::new(&ctx, "test", &req.schemas[0].1);
        render_error(&fcx, &item).unwrap().to_file_string().unwrap()
    }

    #[test]
    fn error_displays_its_message_with_its_fields() {
        let limit = FrozenUnit::Field(Field {
            docstring: None,
            parameters: vec![],
            optional: false,
            name: "limit".into(),
            ty: TypeRef::Primitive(PrimitiveType::U32),
            default: None,
            span: (0, 0),
        });

        pretty_assertions::assert_eq!(
            rendered(error("longer than {self.limit} ({{bytes}})", vec![limit])),
            indoc! {r#"
                use serde::{Deserialize, Serialize};

                #[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
                pub struct TooLong {
                    pub limit: u32,
                }

                impl core::fmt::Display for TooLong {
                    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
                        write!(f, "longer than {} ({{bytes}})", self.limit)
                    }
                }

                impl core::error::Error for TooLong {}
            "#}
        );
    }

    #[test]
    fn a_message_without_fields_is_written_as_is() {
        assert!(rendered(error("too long", vec![])).contains(r#"f.write_str("too long")"#));
    }
}
