//! The names the generator makes up from the names in a schema.
//!
//! For each protocol it adds a dispatcher, a client or sender, an error
//! union and one params struct per function. Each file also gets a few
//! constants (`IR_HASH`, `CONNECTION_IR_HASH`, and `Format` when it's used),
//! and the `__`-prefixed helpers of bounds and validation.
//! A schema could declare one of these names itself, so they're listed here
//! and [`checks`](crate::genco::checks) refuses a collision before anything
//! is rendered.

//
use comline_codegen::collisions::Derived;
use comline_codegen::naming::{pascal, screaming_snake};
use comline_codegen::validation::ValidateOnDecode;
use comline_codegen::{connections, sets, GenerateRequest, Mode};
use comline_core::schema::ir::frozen::types::TypeRef;
use comline_core::schema::ir::frozen::unit::FrozenUnit;
use comline_core::schema::ir::frozen::unit_items;
use comline_core::wire::WireKind;



/// Every name the file of the schema `namespace`, made of `units`, derives, and
/// what it derives it from.
/// Only once `checks` has vouched for every encoding the package uses.
pub fn derived_names(req: &GenerateRequest, namespace: &str, units: &[FrozenUnit]) -> Vec<Derived> {
    let mut derived = Vec::new();
    let mut any_protocol = false;
    let mut any_connection = false;
    let mut any_formatted = false;
    let mut any_bounded = false;
    let decode_checks = req.validate_on_decode != ValidateOnDecode::Off;

    for unit in units {
        // The bounds and validation helpers, prefixed `__` but still names a
        // schema could declare. Whether a bound or a check needs one is only
        // known while rendering, so each is listed wherever it may appear:
        // adding a bound never makes a name that was fine clash.
        match unit {
            FrozenUnit::Struct(unit_items::Struct { name, parameters, .. }) => {
                any_bounded = true;
                // A depth-limited struct decodes through its depth count,
                // never a shadow type.
                if comline_codegen::bounds::max_depth(parameters).is_some() {
                    derived.push(Derived::new(format!("__{name}Depth"), format!("struct `{name}`'s depth count")));
                } else if decode_checks {
                    derived.push(Derived::new(format!("__{name}Unchecked"), format!("struct `{name}`'s unchecked shadow")));
                }
            },
            FrozenUnit::Error(unit_items::Error { name, imported_from: None, .. }) => {
                any_bounded = true;
                if decode_checks {
                    derived.push(Derived::new(format!("__{name}Unchecked"), format!("error `{name}`'s unchecked shadow")));
                }
            },
            _ => {},
        }

        let FrozenUnit::Protocol(unit_items::Protocol { name: proto, functions, parameters, .. }) = unit else {
            continue;
        };
        any_bounded = true;
        any_protocol = true;

        // One in a connection set is on its set's wire, which the set's module
        // names and this file doesn't.
        let in_a_set = req.connection_sets.iter().any(|set| sets::member(set, namespace, proto).is_some());
        let connection =
            in_a_set || connections::on_connection_among(&req.schemas, req.packages(), &req.wire, parameters);
        any_connection |= connection && !in_a_set;
        // An envelope that writes no grammar of its own carries what the
        // package's `Format` encodes.
        let envelope = connections::envelope_name(parameters);
        any_formatted |=
            !in_a_set && comline_codegen::wire::grammar(&req.wire, WireKind::Envelope, &envelope).is_none();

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
            if !matches!(_return, None | Some(TypeRef::Unit)) {
                derived.push(Derived::new(format!("__{proto}{}Return", pascal(name)), format!("{from}'s bounded return")));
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
    if any_bounded {
        derived.push(Derived::new("__comline_bounds", "the file's bounds helpers module"));
    }

    derived
}
