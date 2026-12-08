//
use crate::genco::context::FileContext;
use crate::genco::imports;
use crate::ident::ident;

//
use comline_core::schema::ir::frozen::types::{PrimitiveType, TypeRef};

//
use genco::prelude::*;



/// A schema type as the file writes it: a primitive, a type of its own or
/// another schema's (by the path its import names), an array, or `()`.
pub fn render_type(fcx: &FileContext, ty: &TypeRef) -> rust::Tokens {
    match ty {
        TypeRef::Primitive(PrimitiveType::String) => fcx.mark("String"),
        TypeRef::Primitive(p) => quote!($(primitive_type(*p))),
        // Imported, named by its full path, or the schema's own.
        TypeRef::Named(name) => match fcx.imports.get(name).cloned()
            .or_else(|| imports::qualified(fcx.ctx.req, fcx.namespace, name))
        {
            Some(path) => {
                // `std` under `external_std` is another crate to depend on,
                // and so is a linked dependency.
                if path.starts_with("comline_std::") {
                    fcx.needs.borrow_mut().std = true;
                }
                if let Some(dependency) = imports::linked_dependency_of(fcx.ctx.req, &path) {
                    fcx.needs.borrow_mut().linked.insert(dependency.to_string());
                }
                quote!($(path.as_str()))
            },
            None => quote!($(ident(name))),
        },
        // An array of `char` is a string, whatever its bound.
        TypeRef::Array { element, .. } if **element == TypeRef::Primitive(PrimitiveType::Char) => {
            fcx.mark("String")
        },
        TypeRef::Array { element, length: None, .. } => {
            quote!($(fcx.mark("Vec"))<$(render_type(fcx, element))>)
        },
        TypeRef::Array { element, length: Some(n), .. } => {
            quote!([$(render_type(fcx, element)); $(n.to_string())])
        },
        TypeRef::Unit => quote!(()),
        // Refused by `checks` before anything is rendered.
        TypeRef::Union(_) => unreachable!("unions are refused before rendering"),
    }
}


/// A primitive's Rust type. `String`, which a schema may declare a name like,
/// goes through [`FileContext::mark`] instead ([`render_type`]).
pub fn primitive_type(p: PrimitiveType) -> &'static str {
    match p {
        PrimitiveType::S8 => "i8",
        PrimitiveType::S16 => "i16",
        PrimitiveType::S32 => "i32",
        PrimitiveType::S64 => "i64",
        PrimitiveType::S128 => "i128",
        PrimitiveType::U8 => "u8",
        PrimitiveType::U16 => "u16",
        PrimitiveType::U32 => "u32",
        PrimitiveType::U64 => "u64",
        PrimitiveType::U128 => "u128",
        PrimitiveType::F32 => "f32",
        PrimitiveType::F64 => "f64",
        PrimitiveType::Bool => "bool",
        PrimitiveType::String => "String",

        // One Unicode scalar value, as Rust's own `char` is.
        // TODO: being unicode only is not that good, this has to be addressed in core
        PrimitiveType::Char => "char",
    }
}



#[cfg(test)]
mod tests {
    //
    use super::*;

    //
    use crate::genco::context::{test_request, Context};

    //
    use comline_core::schema::ir::frozen::unit::FrozenUnit;
    use comline_core::schema::ir::frozen::unit_items;


    fn array(element: TypeRef, length: Option<u64>) -> TypeRef {
        TypeRef::Array { element: Box::new(element), length, max: None }
    }

    /// `ty` as written in the schema `units` of a package with a `shared`
    /// schema declaring `Point`.
    fn rendered(units: Vec<FrozenUnit>, ty: &TypeRef) -> String {
        let shared = vec![FrozenUnit::Struct(unit_items::Struct {
            docstring: None, parameters: vec![], name: "Point".into(), fields: vec![], span: (0, 0),
        })];
        let req = test_request(vec![("api".into(), units), ("shared".into(), shared)]);
        let ctx = Context::new(&req).unwrap();
        let fcx = FileContext::new(&ctx, "api", &req.schemas[0].1);

        quote!(type T = $(render_type(&fcx, ty));).to_file_string().unwrap()
    }

    #[test]
    fn types_are_written_as_rust_writes_them() {
        let render = |ty: &TypeRef| rendered(vec![], ty);
        let u8 = TypeRef::Primitive(PrimitiveType::U8);
        let string = TypeRef::Primitive(PrimitiveType::String);
        let char = TypeRef::Primitive(PrimitiveType::Char);

        assert_eq!(render(&u8), "type T = u8;\n");
        assert_eq!(render(&string), "type T = String;\n");
        assert_eq!(render(&array(u8.clone(), None)), "type T = Vec<u8>;\n");
        assert_eq!(render(&array(u8.clone(), Some(4))), "type T = [u8; 4];\n");
        // An array of `char` is a string, whatever its bound.
        assert_eq!(render(&array(char, Some(4))), "type T = String;\n");
        assert_eq!(render(&TypeRef::Unit), "type T = ();\n");
        // A type of the schema's own, by its Rust name.
        assert_eq!(render(&TypeRef::Named("match".into())), "type T = r#match;\n");
    }

    #[test]
    fn an_imported_type_is_written_by_its_path() {
        let import = |alias: Option<&str>| FrozenUnit::Import(unit_items::Import {
            path: "shared::Point".into(), alias: alias.map(str::to_string), span: (0, 0),
        });
        let point = TypeRef::Named("Point".into());

        assert_eq!(rendered(vec![import(None)], &point), "type T = crate::shared::Point;\n");
        // By the name the import binds.
        assert_eq!(
            rendered(vec![import(Some("Spot"))], &TypeRef::Named("Spot".into())),
            "type T = crate::shared::Point;\n"
        );
    }

    #[test]
    fn a_type_named_by_its_full_path_is_written_from_the_crate() {
        // generation#176: written `shared::Point`, which no module resolves.
        assert_eq!(rendered(vec![], &TypeRef::Named("shared::Point".into())), "type T = crate::shared::Point;\n");
        assert_eq!(rendered(vec![], &TypeRef::Named("package::shared::Point".into())), "type T = crate::shared::Point;\n");
    }

    #[test]
    fn a_name_the_schema_declares_is_reached_past_by_its_path() {
        let own_string = FrozenUnit::Struct(unit_items::Struct {
            docstring: None, parameters: vec![], name: "String".into(), fields: vec![], span: (0, 0),
        });
        let string = TypeRef::Primitive(PrimitiveType::String);

        assert_eq!(rendered(vec![own_string], &string), "type T = ::std::string::String;\n");
    }
}
