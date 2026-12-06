//
mod structs;
mod enums;
mod errors;
mod fields;
mod constants;
mod aliases;
mod protocols;

//
use crate::genco::{bounds, context::{Context, FileContext}, Rendered};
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
    let fcx = FileContext::new(ctx, namespace, units);
    let mut tokens = rust::Tokens::new();

    for unit in units {
        let item = match unit {
            FrozenUnit::Constant(c) => constants::render_constant(&fcx, c),
            FrozenUnit::TypeAlias(alias) => aliases::render_type_alias(&fcx, alias),
            FrozenUnit::Enum(item) => enums::render_enum(&fcx, item),
            FrozenUnit::Struct(item) => structs::render_struct(&fcx, item)?,
            FrozenUnit::Error(_) => errors::render_error(&ErrorArgs { }),
            FrozenUnit::Protocol(unit_items::Protocol { docstring, parameters, name, functions, .. }) => {
                protocols::render_protocol(&ProtocolArgs { docstring, parameters, name, functions })
            },

            // Applied where a value uses it, by that value's owner (`validation`).
            FrozenUnit::Validator(_) => continue,

            // Nothing of their own in the file: the namespace is passed in,
            // an import is whatever the items' tokens name, and properties and
            // settings are read by whoever they configure.
            FrozenUnit::Name(_)
            | FrozenUnit::Import(_)
            | FrozenUnit::Property { .. }
            | FrozenUnit::Settings(_) => continue,

            // Only ever nested inside one of the items above.
            _ => continue,
        };

        // Each item apart from the next by a blank line.
        if !item.is_empty() {
            tokens.append(item);
            tokens.line();
        }
    }

    // The bounds helpers the items above turned out to share.
    tokens.append(bounds::render_helpers(&fcx));

    Ok(Rendered {
        namespace: namespace.to_string(),
        tokens,
        needs: fcx.needs.into_inner(),
    })
}

/// A docstring as `///` lines, one per line of it.
pub fn render_docs(docstring: Option<&str>) -> Tokens<Rust> {
    let mut tokens = Tokens::new();
    for line in docstring.unwrap_or_default().lines() {
        tokens.append(format!("/// {line}"));
        tokens.push();
    }
    tokens
}

