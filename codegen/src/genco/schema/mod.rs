//
mod structs;
mod enums;
mod errors;
mod fields;
mod constants;
mod aliases;
mod protocols;

//
use crate::genco::{bounds, context::{Context, FileContext}, imports, Rendered};

//
use comline_codegen::{connections, linking, Mode};
use comline_core::schema::ir::frozen::schema_ir_hash;
use comline_core::schema::ir::frozen::unit::FrozenUnit;
use comline_core::schema::ir::frozen::unit_items;

//
use eyre::Result;
use genco::prelude::*;



/// Renders one schema's file: its items, and what they turned out to use.
pub fn render(ctx: &Context, namespace: &str, units: &[FrozenUnit]) -> Result<Rendered> {
    let fcx = FileContext::new(ctx, namespace, units);
    let mut tokens = render_file_items(&fcx)?;

    for unit in units {
        let item = match unit {
            FrozenUnit::Constant(c) => constants::render_constant(&fcx, c),
            FrozenUnit::TypeAlias(alias) => aliases::render_type_alias(&fcx, alias),
            FrozenUnit::Enum(item) => enums::render_enum(&fcx, item),
            FrozenUnit::Struct(item) => structs::render_struct(&fcx, item)?,
            FrozenUnit::Error(item) => errors::render_error(&fcx, item)?,
            FrozenUnit::Protocol(item) => protocols::render_protocol(&fcx, item)?,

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

    // That each linked dependency the items name was generated from the
    // schemas this file was.
    tokens.append(render_link_checks(&fcx));

    // A trait the schema took the name of is written by its full path, and
    // imported as `_` above everything else so its methods stay callable.
    // Not every file calls one, and a warning there is one a consumer can't
    // fix.
    let traits = fcx.unnamed_traits.take();
    if !traits.is_empty() {
        let mut head = rust::Tokens::new();
        for path in traits {
            quote_in! { head =>
                #[allow(unused_imports)]
                use $(path.trim_start_matches("::")) as _;
            }
            head.push();
        }
        head.line();
        head.append(tokens);
        tokens = head;
    }

    Ok(Rendered {
        namespace: namespace.to_string(),
        tokens,
        needs: fcx.needs.into_inner(),
    })
}

/// What a file with protocols declares before its items: its IR hash, and
/// what its protocols share with the rest of the package (the connection's
/// hash, the package's format).
fn render_file_items(fcx: &FileContext) -> Result<rust::Tokens> {
    let ctx = fcx.ctx;
    let req = ctx.req;
    let protocols: Vec<&unit_items::Protocol> = fcx.units
        .iter()
        .filter_map(|unit| match unit {
            FrozenUnit::Protocol(protocol) => Some(protocol),
            _ => None,
        })
        .collect();

    let mut tokens = rust::Tokens::new();
    if protocols.is_empty() {
        // A `lib` crate may be linked by another package's, which checks
        // what each of its modules was generated from.
        if req.mode == Mode::Lib {
            quote_in! { tokens =>
                $(render_docs(Some(
                    "Canonical digest of the frozen IR this file was generated from — what\n\
                     a package that links this crate checks it was generated against."
                )))
                pub const IR_HASH: u64 = $(format!("{:#018x}", schema_ir_hash(fcx.units)));
            }
            tokens.line();
        }
        return Ok(tokens);
    }

    quote_in! { tokens =>
        $(render_docs(Some(
            "Canonical digest of the frozen IR this file was generated from — the\n\
             two ends of a connection must agree on it, and the handshake checks."
        )))
        pub const IR_HASH: u64 = $(format!("{:#018x}", schema_ir_hash(fcx.units)));
    }
    tokens.line();

    // One in a connection set takes its connection's hash and format from the
    // set's module.
    let protocols: Vec<_> = protocols.into_iter().filter(|p| !ctx.in_a_set(fcx.namespace, &p.name)).collect();
    let has_connection = protocols
        .iter()
        .any(|p| connections::on_connection_among(&req.schemas, req.packages(), &req.wire, &p.parameters));
    // An envelope that writes no grammar of its own carries what the
    // package's format encodes, so only a file with such a protocol has use
    // for it.
    let mut needs_format = false;
    for protocol in &protocols {
        needs_format |= ctx.opening(&protocol.parameters)?.grammar.is_none();
    }

    if let Some(package) = ctx.package() {
        // The package module defines these once, and this file refers to
        // them: what it says for the connection and for the format is the
        // same in every file. Kept `pub` here, so what named
        // `chat::CONNECTION_IR_HASH` before still does.
        let shared: Vec<&str> = [(has_connection, "CONNECTION_IR_HASH"), (needs_format, "Format")]
            .into_iter()
            .filter_map(|(needed, name)| needed.then_some(name))
            .collect();
        let path = match shared.as_slice() {
            [] => return Ok(tokens),
            [name] => format!("{}::{name}", package.path),
            _ => format!("{}::{{{}}}", package.path, shared.join(", ")),
        };
        quote_in! { tokens =>
            #[doc(hidden)]
            pub use $path;
        }
        tokens.line();
        return Ok(tokens);
    }

    if has_connection {
        quote_in! { tokens =>
            $(render_docs(Some(
                "Digest of every schema in the package — what a connection's handshake\n\
                 checks, so both ends agree on each protocol's number."
            )))
            pub const CONNECTION_IR_HASH: u64 = $(format!("{:#018x}", connections::connection_ir_hash(&req.schemas)));
        }
        tokens.line();
    }
    if needs_format {
        quote_in! { tokens =>
            $(render_docs(Some(
                "The package's wire format (`wire.format`): what this file's helpers\n\
                 encode with, and what the peer has to speak too."
            )))
            pub type Format = $(fcx.encoding_path(&ctx.wire_format()));
        }
        tokens.line();
    }

    Ok(tokens)
}

/// A compile-time check, for each linked dependency the file names, that
/// each of the dependency's schemas has the IR hash in its crate that the
/// dependency was compiled with for this package: a crate generated from
/// another version of the dependency fails to build here, with the schema
/// named, rather than with whatever type no longer fits.
fn render_link_checks(fcx: &FileContext) -> rust::Tokens {
    let req = fcx.ctx.req;
    let mut tokens = rust::Tokens::new();
    for dependency in &fcx.needs.borrow().linked {
        // What the code calls the dependency's crate.
        let code = req.linked.get(dependency).map_or(dependency.as_str(), |p| p.code_name(dependency));
        // Generated the way this package expects: the same options, with the
        // wire its own protocols use (generation#180).
        let expected = crate::GENERATOR.fingerprint(req).for_linked(req, dependency);
        let message = format!(
            "`{dependency}` was generated differently from this package (another generator release, or other options): generate them alike"
        );
        quote_in! { tokens =>
            const _: () = assert!(
                $(format!("::{}", crate::ident::ident(code)))::GENERATION_FINGERPRINT == $(expected.hex()),
                $(quoted(message)),
            );
        }
        tokens.push();
        for (namespace, units) in &req.schemas {
            let Some(linked) = linking::linked_namespace(req, namespace) else { continue };
            if linked.name != dependency {
                continue;
            }
            let hash = format!("{:#018x}", linked.ir_hash(units));
            let message = format!(
                "`{dependency}` was generated from another version of its schema `{}`: generate it again",
                linked.namespace
            );
            quote_in! { tokens =>
                const _: () = assert!(
                    $(imports::linked_module(code, &linked.namespace))::IR_HASH == $hash,
                    $(quoted(message)),
                );
            }
            tokens.push();
        }
    }
    if !tokens.is_empty() {
        tokens.line();
    }
    tokens
}

/// A docstring as `///` lines, one per line of it.
pub fn render_docs(docstring: Option<&str>) -> Tokens<Rust> {
    let mut tokens = Tokens::new();
    for line in docstring.unwrap_or_default().lines() {
        match line.is_empty() {
            true => tokens.append("///"),
            false => tokens.append(format!("/// {line}")),
        }
        tokens.push();
    }
    tokens
}

