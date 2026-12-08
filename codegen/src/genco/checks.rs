//
use crate::genco::derived::derived_names;
use crate::genco::imports;

//
use comline_codegen::{collisions, connections, encodings, facts, features, stdlib, GenerateRequest};

//
use eyre::Result;



/// Everything the request is refused for, before a single file is rendered:
/// each refusal names every use, so nothing is half generated.
pub fn run(req: &GenerateRequest) -> Result<()> {
    // What this generator can't render at all (`crate::SUPPORT`).
    features::refuse_unsupported("rust", req, crate::SUPPORT)?;

    // Every encoding the package uses (its format, each protocol's framing
    // and handshake) has to be mapped to a type: an unmapped one is refused
    // here, never rendered as something else.
    encodings::check(req)?;

    // A protocol addressed by wire numbers, or running a handshake that
    // compares schemas per protocol, has the facts it needs; nothing is ever
    // numbered by position instead.
    facts::check(req)?;

    // A name the generator is about to make up may already mean something in
    // the schema: `protocol Gateway` beside an `error GatewayError` would be
    // two types of one name, in code the author never wrote. Checked for
    // every schema the crate emits before any is rendered.
    let emitted = stdlib::split(&req.schemas, req.external_std).emitted;
    for (namespace, units) in emitted.iter() {
        collisions::check(namespace, units, derived_names(req, units))?;
    }

    // An import that names no schema in the request would be written as a
    // path to a module the crate doesn't have.
    let unresolved: Vec<String> = emitted
        .iter()
        .flat_map(|(namespace, units)| {
            imports::unresolved(req, namespace, units)
                .into_iter()
                .map(move |import| format!("`{import}` in `{namespace}`"))
        })
        .collect();
    if !unresolved.is_empty() {
        eyre::bail!("imports that name no schema in the request: {}", unresolved.join(", "));
    }

    // JSON-RPC protocols sharing a connection whose bare method names one
    // side couldn't tell apart. Only the protocols the package reaches take
    // part: a dependency's that shares a method name with the package's own
    // isn't on its connection.
    connections::check_in(req)?;

    Ok(())
}



#[cfg(test)]
mod tests {
    //
    use super::*;

    //
    use crate::genco::context::test_request;

    //
    use comline_core::schema::ir::compiler::interpreter::incremental::IncrementalInterpreter;
    use comline_core::schema::ir::compiler::Compile;


    #[test]
    fn a_name_the_generator_derives_is_refused_when_the_schema_declares_it() {
        let units = IncrementalInterpreter::from_source(
            "error GatewayError { message = \"down\" }\n\nprotocol Gateway {\n    function ping() -> u8;\n}\n",
        );
        let error = run(&test_request(vec![("api".into(), units)])).unwrap_err().to_string();
        assert!(error.contains("GatewayError"), "{error}");
    }

    #[test]
    fn an_import_of_no_schema_in_the_request_is_refused() {
        use comline_core::schema::ir::frozen::unit::FrozenUnit;
        use comline_core::schema::ir::frozen::unit_items;

        let units = vec![FrozenUnit::Import(unit_items::Import { path: "geo::Point".into(), alias: None, span: (0, 0) })];
        let error = run(&test_request(vec![("api".into(), units)])).unwrap_err().to_string();
        assert!(error.contains("`geo::Point` in `api`"), "{error}");
    }
}
