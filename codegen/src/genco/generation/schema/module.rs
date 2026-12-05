//
use crate::genco::generation::schema::{error::ErrorArgs, make_constant, make_imports, protocol::ProtocolArgs, validator::ValidatorArgs};

//
use comline_core::schema::ir::frozen::unit::FrozenUnit;
use comline_core::schema::ir::frozen::unit_items;

//
use genco::prelude::*;



#[allow(unused)]
/// Produces a Rust module from an IDL module/schema
pub fn make_schema(units: &[FrozenUnit]) -> Tokens<Rust> {
    let mut schema_name: Option<&str> = None;
    let mut schema_toks: Tokens<Rust> = Tokens::default();

    for unit in units {
        match unit {
            FrozenUnit::Name(n) => schema_name = Some(n),
            FrozenUnit::Import(_) => {
                schema_toks.append(super::make_imports());
            },
            FrozenUnit::Constant(unit_items::Constant { docstring, name, ty, value, .. }) => {
                schema_toks.append(super::make_constant(docstring.into(), name, ty, value));
            },
            FrozenUnit::Property { name, value } => todo!(),
            FrozenUnit::Enum(unit_items::Enum { docstring, name, variants, .. }) => {
                schema_toks.append(super::r#enum::make_enum(variants));
            },
            FrozenUnit::Settings(unit_items::Settings { docstring, name, values, spans }) => todo!(),
            FrozenUnit::Struct(unit_items::Struct { docstring, parameters, name, fields, .. }) => {
                schema_toks.append(super::r#struct::make_struct());
            },
            FrozenUnit::Protocol(unit_items::Protocol { docstring, parameters, name, functions, .. }) => {
                schema_toks.append(super::protocol::make_protocol(
                    &ProtocolArgs { docstring, parameters, name, functions })
                );
            },
            FrozenUnit::Error(unit_items::Error { docstring, parameters, ordinal, imported_from, name, message, fields, span, message_span, uninterpolated }) => {
                schema_toks.append(super::error::make_error(
                    &ErrorArgs { }
                ));
            },
            FrozenUnit::Validator(unit_items::Validator { docstring, properties, name, targets, expression_block, span, validate_span }) => {
                schema_toks.append(super::validator::make_validator(&ValidatorArgs {}));
            },
            FrozenUnit::TypeAlias(unit_items::TypeAlias { docstring, parameters, name, target, span }) => todo!(),
            _ => {
                // TODO: make clear what shouldnt and condition
                panic!("This variant Should not produce at the root schema")
            }
        }
    }

    let module_file_name = format!("{}.rs", schema_name.unwrap());

    quote!()
}
