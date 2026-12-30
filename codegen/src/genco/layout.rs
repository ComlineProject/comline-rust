//
use std::collections::HashMap;
use std::path::{Path, PathBuf};

//
use crate::deps_pin::{RUNTIME_GIT, RUNTIME_REV, STD_GIT, STD_REV};
use crate::genco::{
    cargo::{self, CargoTomlArgs}, context::Context, package::{self, RenderedPackage},
    Needs, Rendered, PACKAGE_MODULE
};
use crate::ident::ident;

//
use comline_codegen::{GeneratedFile, LinkedPackage};
use comline_codegen::modules::{NamespaceTree, TreeLayout};

//
use eyre::Result;



/// Loose files: one `<namespace>.rs` per schema, and each package module's own.
///
/// No manifest to add a dependency to on the caller's behalf here (unlike
/// `lib` mode's `Cargo.toml`): a file that needs one says so at its top.
pub fn code(
    ctx: &Context, schemas: Vec<Rendered>, connections: Vec<RenderedPackage>
) -> Result<Vec<GeneratedFile>> {
    let header = header(ctx);
    let mut files = Vec::new();

    for Rendered { namespace, tokens, needs } in schemas {
        let notes = dependency_notes(ctx, &needs);
        files.push(GeneratedFile {
            path: PathBuf::from(format!("{namespace}.rs")),
            contents: format!("{notes}{}", with_header(&header, &tokens.to_file_string()?)),
        });
    }

    // Loose files have no crate root to put it in: it gets a file of its
    // own, which `Context` made sure no schema is named like.
    for connection in connections {
        let module = connection.module.as_deref().unwrap_or(PACKAGE_MODULE);
        files.push(GeneratedFile {
            path: PathBuf::from(format!("{module}.rs")),
            contents: module_file(&header, &connection)?,
        });
    }

    Ok(files)
}


/// A buildable crate: `Cargo.toml`, `src/lib.rs` and the `src/` tree.
pub fn lib(
    ctx: &Context, schemas: Vec<Rendered>, connections: Vec<RenderedPackage>
) -> Result<Vec<GeneratedFile>> {
    let tree = NamespaceTree::build(&ctx.emitted, &RustLayout)?;
    let header = header(ctx);

    // What the whole crate uses, for its manifest.
    let mut needs = Needs::default();

    let mut sources: HashMap<String, String> = HashMap::new();
    for Rendered { namespace, tokens, needs: file } in schemas {
        needs.merge(&file);
        sources.insert(namespace, with_header(&header, &tokens.to_file_string()?));
    }

    // The package's `Services` and `serve`, at the crate root; a connection
    // set's in a module of its own.
    let mut at_root = None;
    let mut modules = Vec::new();
    for connection in connections {
        needs.merge(&connection.needs);
        match &connection.module {
            Some(module) => modules.push((module.clone(), module_file(&header, &connection)?)),
            None => at_root = Some((connection.docs.to_file_string()?, connection.body.to_file_string()?)),
        }
    }
    let (docs, body) = match at_root {
        Some((docs, body)) => (docs, Some(body)),
        None => (package::render_no_connection_docs(ctx).to_file_string()?, None),
    };

    let encodings = encoding_crates(ctx, &needs);
    let linked = linked_crates(ctx, &needs);
    let mut files = vec![GeneratedFile {
        path: PathBuf::from("Cargo.toml"),
        contents: cargo::render_cargo_toml(&CargoTomlArgs {
            package: &ctx.req.package,
            rust_version: &ctx.req.target.version,
            needs_runtime: needs.runtime,
            needs_async: needs.async_driver,
            needs_std: ctx.needs_std_dependency,
            needs_big_array: needs.big_array,
            encodings: &encodings,
            linked: &linked,
        }),
    }];

    // Every schema this crate emits was rendered: the tree is built from
    // the same list.
    files.extend(tree.emit("src", &RustLayout, &|namespace, _units| {
        sources.get(namespace).cloned().unwrap_or_default()
    }));

    // The crate root says what to use, whatever the package's shape.
    let root = files
        .iter_mut()
        .find(|f| f.path == Path::new("src/lib.rs"))
        .ok_or_else(|| eyre::eyre!("no crate root to put the package's docs and `serve` in"))?;
    
    // The docs apart from the crate's first item by a blank line.
    root.contents = with_crate_docs(&root.contents, &format!("{docs}\n"));
    
    for (module, _) in &modules {
        root.contents.push_str(&format!("pub mod {module};\n"));
    }

    if let Some(body) = body {
        root.contents.push('\n');
        root.contents.push_str(&body);
    }

    // How the crate was generated, which a crate linking it checks.
    root.contents.push_str(&format!(
        "\n/// How this crate was generated: the generator, its API revision and the\n\
         /// options that shape its types. A crate linking this one checks it, beside\n\
         /// each schema's `IR_HASH`.\n\
         pub const GENERATION_FINGERPRINT: u64 = {};\n",
        crate::GENERATOR.fingerprint(ctx.req).hex()
    ));

    files.extend(modules.into_iter().map(|(module, contents)| GeneratedFile {
        path: PathBuf::from(format!("src/{module}.rs")),
        contents,
    }));

    Ok(files)
}


/// A package module in a file of its own: its docs at the top, then its items.
fn module_file(header: &str, connection: &RenderedPackage) -> Result<String> {
    Ok(format!("{header}{}\n{}", connection.docs.to_file_string()?, connection.body.to_file_string()?))
}


/// What opens every Rust file: which toolchains it's for, the target's
/// minimum and the newest this generator's output is verified against.
/// Text, not tokens: it goes above the `use` lines genco writes first.
fn header(ctx: &Context) -> String {
    format!(
        "// Generated by Comline\n// For Rust {} or later; verified up to {}.\n",
        ctx.req.target.version,
        crate::VERSIONS.verified_up_to
    )
}


/// `body` under the `header`: its `use` lines right below it, as the first
/// thing after it, else a blank line before the first item.
fn with_header(header: &str, body: &str) -> String {
    if body.is_empty() || body.starts_with("use ") {
        format!("{header}{body}")
    } else {
        format!("{header}\n{body}")
    }
}


/// The `code` mode file's notes of what to add to the consumer's
/// `Cargo.toml`, each the line to add, in the order they open the file.
fn dependency_notes(ctx: &Context, needs: &Needs) -> String {
    let mut notes = String::new();

    // The code shows that it uses the runtime, but not which revision it was
    // generated for.
    if needs.async_driver {
        // The async driver is behind a runtime feature as well.
        notes.push_str(&format!(
            "// This file uses `comline_runtime`'s async driver - enable its feature in your Cargo.toml:\n\
             // comline-runtime = {{ git = \"{RUNTIME_GIT}\", rev = \"{RUNTIME_REV}\", features = [\"async\"] }}\n"
        ));
    } else if needs.runtime {
        notes.push_str(&format!(
            "// This file uses `comline_runtime` - add it to your Cargo.toml:\n\
             // comline-runtime = {{ git = \"{RUNTIME_GIT}\", rev = \"{RUNTIME_REV}\" }}\n"
        ));
    }

    if needs.big_array {
        notes.push_str(
            "// This file uses `serde_big_array` - add it to your Cargo.toml:\n\
             // serde-big-array = \"0.5\"\n"
        );
    }

    if needs.std {
        notes.push_str(&format!(
            "// This file references `comline_std` - add it to your Cargo.toml:\n\
             // comline_std = {{ git = \"{STD_GIT}\", rev = \"{STD_REV}\" }}\n"
        ));
    }

    for (name, package) in linked_crates(ctx, needs) {
        let name = package.code_name(name);
        notes.push_str(&format!(
            "// This file references `{name}`, a linked dependency - add it to your Cargo.toml:\n\
             // {name} = {}\n",
            cargo::linked_entry(name, package).to_string().trim()
        ));
    }

    notes
}


/// Each linked dependency `needs` names, with its package.
fn linked_crates<'r>(ctx: &Context<'r>, needs: &Needs) -> Vec<(&'r str, &'r LinkedPackage)> {
    ctx.req.linked
        .iter()
        .filter(|(name, _)| needs.linked.contains(*name))
        .map(|(name, package)| (name.as_str(), package))
        .collect()
}


/// Each mapped encoding's crate the code names a type of, once, with the
/// version its mapping asks for.
fn encoding_crates<'c>(ctx: &'c Context, needs: &Needs) -> Vec<(&'c str, Option<&'c str>)> {
    let mut crates: Vec<(&str, Option<&str>)> = Vec::new();

    for name in &needs.encodings {
        let Some(mapping) = ctx.req.wire.get(name) else { continue };
        let Some(package) = mapping.package.as_deref() else { continue };
        if !crates.iter().any(|(p, _)| *p == package) {
            crates.push((package, mapping.version.as_deref()));
        }
    }

    crates
}


/// `contents` with `docs` (`//!` lines) at its top: after the comments that
/// open a generated file, before its first item, where an inner doc comment
/// has to be.
fn with_crate_docs(contents: &str, docs: &str) -> String {
    let mut at = 0;
    for line in contents.split_inclusive('\n') {
        let comment = line.starts_with("//") && !line.starts_with("//!");
        if !(comment || line.trim().is_empty()) {
            break;
        }
        at += line.len();
    }

    format!("{}{docs}{}", &contents[..at], &contents[at..])
}


/// What Rust decides differently about the `src/` tree
/// ([`comline_codegen::modules`] holds the rest).
///
/// Three things: the extension, a module file *beside* its directory rather
/// than inside it (2021-edition style — `src/std.rs` + `src/std/http.rs`, no
/// `mod.rs`), with the crate root the one special case (`src/lib.rs`, not
/// `src.rs`), and `pub mod` as the declaration, the same line whether the
/// child is a schema or a grouping, since Rust resolves `foo` to `foo.rs`
/// or `foo/` itself.
///
/// Plus the one reserved root: `lib` is the crate root.
struct RustLayout;

impl TreeLayout for RustLayout {
    fn ext(&self) -> &str { "rs" }

    /// Beside the directory, except at the crate root.
    fn group_file(&self, prefix: &str, is_root: bool) -> String {
        if is_root {
            format!("{prefix}/lib.rs")
        } else {
            format!("{prefix}.rs")
        }
    }

    fn declare_child(&self, segment: &str, _child_is_leaf: bool) -> String {
        format!("pub mod {};\n", ident(segment))
    }

    fn reserved_roots(&self) -> &[&str] {
        &["lib"]
    }

    /// `src/std.rs` has to be *either* `std`'s own generated code *or* its
    /// `pub mod` declarations, and there is nowhere to put the other.
    fn ambiguity_reason(&self, _path: &str) -> String {
        "there's no single file for that to be".to_string()
    }

    /// A schema named `lib`, or under `lib/`, would be emitted straight over
    /// `src/lib.rs`, taking the whole `pub mod` tree with it. Core refuses the
    /// name when a package is compiled; this catches a `GenerateRequest`
    /// built by hand, since that is a public contract.
    fn reserved_root_reason(&self, _name: &str) -> String {
        "`src/lib.rs` is the crate root, so a schema there would overwrite \
         the module tree - rename the schema"
            .to_string()
    }
}
