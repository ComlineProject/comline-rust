//! The names the generator makes up from the names in a schema.
//!
//! For each protocol it adds a dispatcher, a client or sender, an error
//! union and one params struct per function. Each file also gets a few
//! constants (`IR_HASH`, `CONNECTION_IR_HASH`, and `Format` when it's used).
//! A schema could declare one of these names itself, so they're listed here
//! and [`checks`](crate::genco::checks) refuses a collision before anything
//! is rendered.

//
use crate::genco::encodings::Encoding;

//
use comline_codegen::collisions::Derived;
use comline_codegen::naming::{pascal, screaming_snake};
use comline_codegen::{connections, GenerateRequest, Mode};
use comline_core::schema::ir::frozen::unit::FrozenUnit;
use comline_core::schema::ir::frozen::unit_items;



/// Every name the file of `units` derives, and what it derives it from.
/// Only once `checks` has vouched for every encoding the package uses.
pub fn derived_names(req: &GenerateRequest, units: &[FrozenUnit]) -> Vec<Derived> {
    let mut derived = Vec::new();
    let mut any_protocol = false;
    let mut any_connection = false;
    let mut any_formatted = false;

    for unit in units {
        let FrozenUnit::Protocol(unit_items::Protocol { name: proto, functions, parameters, .. }) = unit else {
            continue;
        };
        any_protocol = true;

        let connection = connections::on_connection_among(&req.schemas, req.packages(), &req.wire, parameters);
        any_connection |= connection;
        // An envelope that writes no grammar of its own carries what the
        // package's `Format` encodes.
        let envelope = Encoding::of(&req.wire, &connections::envelope_name(parameters));
        any_formatted |= envelope.grammar().is_none();

        derived.push(Derived::new(format!("{proto}Error"), format!("protocol `{proto}`'s error union")));
        // An async protocol's dispatcher and sender say so in their names.
        let flavour = if connection && req.async_api { "Async" } else { "" };
        derived.push(Derived::new(
            format!("{proto}{flavour}Dispatcher"),
            format!("protocol `{proto}`'s dispatcher"),
        ));
        if connection {
            derived.push(Derived::new(format!("{proto}{flavour}Sender"), format!("protocol `{proto}`'s sender")));
        } else {
            derived.push(Derived::new(format!("{proto}Client"), format!("protocol `{proto}`'s client")));
        }
        derived.push(Derived::new(
            format!("{}_CALLS", screaming_snake(proto)),
            format!("protocol `{proto}`'s call table"),
        ));

        for function in functions {
            let FrozenUnit::Function(unit_items::Function { name, arguments, _return, .. }) = function else {
                continue;
            };
            let from = format!("protocol `{proto}`, function `{name}`");
            // A one-way function gets no error type (nowhere to deliver one).
            if _return.is_some() {
                derived.push(Derived::new(format!("{proto}{}Error", pascal(name)), format!("{from}'s error type")));
            }
            if !arguments.is_empty() {
                derived.push(Derived::new(format!("{proto}{}Params", pascal(name)), format!("{from}'s params struct")));
            }
        }
    }

    // A `lib` crate's every module has one, for a package linking it to check.
    if any_protocol || req.mode == Mode::Lib {
        derived.push(Derived::new("IR_HASH", "the schema's IR hash constant"));
    }
    if any_connection {
        derived.push(Derived::new("CONNECTION_IR_HASH", "the package's connection hash constant"));
    }
    if any_formatted {
        derived.push(Derived::new("Format", "the package's wire format type"));
    }

    derived
}
