//
mod structs;
mod enums;
mod errors;
mod fields;
mod constants;
mod aliases;
mod protocols;

//
use crate::genco::{context::Context, Needs, Rendered};
use errors::ErrorArgs;
use protocols::ProtocolArgs;

//
use comline_core::schema::ir::frozen::unit::FrozenUnit;
use comline_core::schema::ir::frozen::unit_items;

//
use eyre::Result;
use genco::prelude::*;



/// Renders one schema's file: its items, and what they turned out to use.
pub fn render(ctx: &Context, namespace: &str, units: &[FrozenUnit]) -> Result<Rendered> {
    let mut tokens = rust::Tokens::new();

    for unit in units {
        match unit {
            FrozenUnit::Constant(c) => tokens.append(constants::render_constant(c)),
            FrozenUnit::TypeAlias(unit_items::TypeAlias { docstring, name, target, .. }) => {
                tokens.append(aliases::render_type_alias(
                    docstring.as_deref().unwrap_or_default(), name, target, &None
                ));
            },
            FrozenUnit::Enum(unit_items::Enum { variants, .. }) => {
                tokens.append(enums::render_enum(variants));
            },
            FrozenUnit::Struct(_) => tokens.append(structs::render_struct()),
            FrozenUnit::Error(_) => tokens.append(errors::render_error(&ErrorArgs { })),
            FrozenUnit::Protocol(unit_items::Protocol { docstring, parameters, name, functions, .. }) => {
                tokens.append(protocols::render_protocol(
                    &ProtocolArgs { docstring, parameters, name, functions }
                ));
            },

            // Applied where a value uses it, by that value's owner (`validation`).
            FrozenUnit::Validator(_) => {},

            // Nothing of their own in the file: the namespace is passed in,
            // an import is whatever the items' tokens name, and properties and
            // settings are read by whoever they configure.
            FrozenUnit::Name(_)
            | FrozenUnit::Import(_)
            | FrozenUnit::Property { .. }
            | FrozenUnit::Settings(_) => {},

            // Only ever nested inside one of the items above.
            _ => {},
        }
    }

    Ok(Rendered {
        namespace: namespace.to_string(),
        tokens,
        needs: Needs::default(),
    })
}
