//
use crate::genco::derived::derived_names;
use crate::genco::imports;
use crate::ident::ident;

//
use comline_codegen::{collisions, connections, facts, features, linking, wire, GenerateRequest};

//
use eyre::Result;



/// Everything the request is refused for, before a single file is rendered:
/// each refusal names every use, so nothing is half generated.
pub fn run(req: &GenerateRequest) -> Result<()> {
    // What this generator can't render at all (`crate::SUPPORT`).
    features::refuse_unsupported("rust", req, crate::SUPPORT)?;

    // Every encoding the package uses (its format, each protocol's envelope
    // and handshake) has to be mapped to a type: an unmapped one is refused
    // here, never rendered as something else.
    wire::check(req)?;

    // A protocol addressed by wire numbers, or running a handshake that
    // compares schemas per protocol, has the facts it needs; nothing is ever
    // numbered by position instead.
    facts::check(req)?;

    // A name the generator is about to make up may already mean something in
    // the schema: `protocol Gateway` beside an `error GatewayError` would be
    // two types of one name, in code the author never wrote. Checked for
    // every schema the crate emits before any is rendered.
    let emitted = linking::split(req).emitted;
    for (namespace, units) in emitted.iter() {
        collisions::check(namespace, units, derived_names(req, namespace, units))?;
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

    // A linked dependency's crate is named in the code by the dependency's
    // name, or its alias, at the root of every path (`::shared::..`): one
    // named like a crate the output depends on already would be that crate
    // instead.
    let taken: Vec<String> = ["core", "alloc", "std", "serde", "serde_big_array", "comline_runtime", "comline_std"]
        .into_iter()
        .map(str::to_string)
        .chain(req.wire.values().filter_map(|m| m.package.as_deref()).map(|p| p.replace('-', "_")))
        .collect();
    let clashing: Vec<&str> = req.linked
        .iter()
        .map(|(name, package)| package.code_name(name))
        .filter(|name| taken.contains(&ident(name)))
        .collect();
    if !clashing.is_empty() {
        eyre::bail!(
            "linked dependencies named like a crate the generated code uses already: `{}` - give the \
             dependency another name in config.idp, or inline it (`dependencies = \"inline\"`)",
            clashing.join("`, `")
        );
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
    fn a_helper_name_of_bounds_or_validation_is_refused_when_the_schema_declares_it() {
        let cases = [
            ("@max_depth = 4\nstruct Node { children: Node[] }\n\nstruct __NodeDepth { x: u8 }\n", "__NodeDepth"),
            ("struct Point { x: u8 }\n\nstruct __PointUnchecked { x: u8 }\n", "__PointUnchecked"),
            ("struct __comline_bounds { x: u8 }\n", "__comline_bounds"),
            (
                "struct __GatewayNameReturn { x: u8 }\n\nprotocol Gateway {\n    function name() -> char[max 8];\n}\n",
                "__GatewayNameReturn",
            ),
        ];
        for (source, name) in cases {
            let units = IncrementalInterpreter::from_source(source);
            let error = run(&test_request(vec![("api".into(), units)])).unwrap_err().to_string();
            assert!(error.contains(name), "{name}: {error}");
        }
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
