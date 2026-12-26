//! Bounds on types (core#98), such as `char[max 64]` or `u32[max 10]`, and
//! byte arrays (`u8[]`, `u8[max N]`).
//!
//! A bound is part of the type, so every encoder and decoder checks it,
//! always. (The optional validators that `validate_on_decode` turns on are
//! separate.) Decoding refuses an oversized length before allocating
//! anything, and encoding checks the whole value first, so nothing is written
//! for a value over its bound. Both go through `comline_runtime::bounds`.
//!
//! How a bounded value is written:
//!
//! - An **inline bound** keeps the native type (`String`, `Vec<T>`), with an
//!   attribute on the field that checks it.
//! - A **bounded alias** stays a plain alias (`type Name = char[max 32]` is
//!   `pub type Name = String`), and every place that uses the alias checks
//!   its bound ([`expand`]).
//! - A **byte array** stays a `Vec<u8>`, bounded or not, and goes to and from
//!   the format in one run (`bounds::encode::bytes` and the like) instead of
//!   item by item, which is what serde does with a `Vec<u8>`. The encoding is
//!   the same (runtime#215).
//! - A **single maximum** uses one of the runtime's field adapters directly
//!   (`bounds::decode::string::<_, N>` and the like). Anything more involved
//!   (nested bounds, an optional bounded value, an exact string length) gets
//!   its own `with` module in the file's `__comline_bounds`, built from the
//!   runtime's `CharsSeed`, `ItemsSeed` and `BytesSeed`.
//! - **`@max_depth`** on a struct counts nesting depth per thread while it's
//!   serialized and deserialized ([`render_depth`]).

//
use std::collections::BTreeMap;

//
use crate::genco::context::FileContext;
use crate::genco::imports;
use crate::genco::schema::render_docs;

//
use comline_codegen::{bounds::has_bounds, facts, GenerateRequest};
use comline_core::schema::ir::frozen::types::{PrimitiveType, TypeRef};
use comline_core::schema::ir::frozen::{unit::FrozenUnit, unit_items};

//
use eyre::{eyre, Result};
use genco::prelude::*;



const RT: &str = "comline_runtime::bounds";

/// The file's helper module.
const MODULE: &str = "__comline_bounds";


/// How a position is read and written, from its type with the aliases that
/// matter expanded ([`expand`]).
#[derive(Debug, Clone, PartialEq, Eq)]
enum Shape {
    /// As the value's own type does it.
    Plain,
    CharsMax(u64),
    CharsExact(u64),
    /// A dynamic array of `u8`, in one run, with a maximum or without.
    Bytes(Option<u64>),
    /// A dynamic array, with a maximum or (holding items that aren't plain)
    /// without.
    Items { of: Box<Shape>, max: Option<u64> },
    Option(Box<Shape>),
}

impl Shape {
    fn of(ty: &TypeRef) -> Result<Shape> {
        Ok(match ty {
            TypeRef::Array { element, length, max } if **element == TypeRef::Primitive(PrimitiveType::Char) => {
                match (length, max) {
                    (Some(n), _) => Shape::CharsExact(*n),
                    (None, Some(n)) => Shape::CharsMax(*n),
                    (None, None) => Shape::Plain,
                }
            },
            TypeRef::Array { element, length: Some(_), .. } => {
                // Byte arrays in it, if any, go item by item, as serde does it.
                if Shape::of(element)?.has_bound() {
                    return Err(eyre!(
                        "a fixed-length array of bounded values isn't supported by the Rust generator yet \
                         (core#98): bound the array (`T[max N]`) instead"
                    ));
                }
                Shape::Plain
            },
            TypeRef::Array { element, length: None, max } if **element == TypeRef::Primitive(PrimitiveType::U8) => {
                Shape::Bytes(*max)
            },
            TypeRef::Array { element, length: None, max } => {
                let of = Shape::of(element)?;
                if max.is_none() && of == Shape::Plain {
                    Shape::Plain
                } else {
                    Shape::Items { of: Box::new(of), max: *max }
                }
            },
            _ => Shape::Plain,
        })
    }

    /// Whether anything in it is checked.
    fn has_bound(&self) -> bool {
        match self {
            Shape::Plain => false,
            Shape::CharsMax(_) | Shape::CharsExact(_) => true,
            Shape::Bytes(max) => max.is_some(),
            Shape::Items { of, max } => max.is_some() || of.has_bound(),
            Shape::Option(of) => of.has_bound(),
        }
    }

    fn holds_bytes(&self) -> bool {
        match self {
            Shape::Bytes(_) => true,
            Shape::Items { of, .. } | Shape::Option(of) => of.holds_bytes(),
            _ => false,
        }
    }

    /// Whether it writes a list that holds byte arrays, through `Each`.
    fn uses_each(&self) -> bool {
        match self {
            Shape::Items { of, .. } => of.holds_bytes(),
            Shape::Option(of) => of.uses_each(),
            _ => false,
        }
    }

    /// A name for its `with` module, unique to the shape.
    fn key(&self) -> String {
        match self {
            Shape::Plain => "value".into(),
            Shape::CharsMax(n) => format!("chars_max_{n}"),
            Shape::CharsExact(n) => format!("chars_{n}"),
            Shape::Bytes(Some(n)) => format!("bytes_max_{n}"),
            Shape::Bytes(None) => "bytes".into(),
            Shape::Items { of, max: Some(n) } => format!("items_max_{n}_of_{}", of.key()),
            Shape::Items { of, max: None } => format!("items_of_{}", of.key()),
            Shape::Option(of) => format!("option_of_{}", of.key()),
        }
    }

    /// The Rust type, `T` standing for the plain leaf.
    fn rust(&self, fcx: &FileContext) -> rust::Tokens {
        match self {
            Shape::Plain => quote!(T),
            Shape::CharsMax(_) | Shape::CharsExact(_) => fcx.mark("String"),
            Shape::Bytes(_) => quote!($(fcx.mark("Vec"))<u8>),
            Shape::Items { of, .. } => quote!($(fcx.mark("Vec"))<$(of.rust(fcx))>),
            Shape::Option(of) => quote!($(fcx.mark("Option"))<$(of.rust(fcx))>),
        }
    }

    fn has_plain_leaf(&self) -> bool {
        match self {
            Shape::Plain => true,
            Shape::CharsMax(_) | Shape::CharsExact(_) | Shape::Bytes(_) => false,
            Shape::Items { of, .. } | Shape::Option(of) => of.has_plain_leaf(),
        }
    }

    fn uses_exact(&self) -> bool {
        match self {
            Shape::CharsExact(_) => true,
            Shape::Items { of, .. } | Shape::Option(of) => of.uses_exact(),
            _ => false,
        }
    }

    /// The `DeserializeSeed` that decodes it.
    fn seed(&self, fcx: &FileContext) -> rust::Tokens {
        match self {
            Shape::Plain => quote!(::core::marker::PhantomData::<T>),
            Shape::CharsMax(n) => quote!($RT::CharsSeed::<$(fcx.mark("String"))>::new($(limit(*n)))),
            Shape::CharsExact(n) => quote!(Exact($(limit(*n)))),
            Shape::Bytes(Some(n)) => quote!($RT::BytesSeed::new($(limit(*n)))),
            Shape::Bytes(None) => quote!($RT::BytesSeed::unbounded()),
            Shape::Items { of, max } => quote! {
                $RT::ItemsSeed::<_, $(self.rust(fcx))>::new($(of.seed(fcx)), $(max.map_or(u32::MAX, limit)))
            },
            Shape::Option(of) => quote!(Opt($(of.seed(fcx)))),
        }
    }

    /// The statements that check `value` (a reference) before encoding.
    /// `depth` only keeps the names of nested bindings apart.
    fn checks(&self, fcx: &FileContext, value: &str, depth: usize) -> rust::Tokens {
        match self {
            _ if !self.has_bound() => quote!(),
            Shape::Plain | Shape::Bytes(None) => quote!(),
            Shape::Bytes(Some(n)) => quote! {
                $RT::check_items($value.len(), $(limit(*n))).map_err($RT::ser_error)?;
            },
            Shape::CharsMax(n) => quote! {
                $RT::check_chars($value, $(limit(*n))).map_err($RT::ser_error)?;
            },
            Shape::CharsExact(n) => quote! {
                if $value.chars().count() != $(n.to_string()) {
                    return $(fcx.mark("Err"))(serde::ser::Error::custom($(quoted(format!("a string of exactly {n} characters")))));
                }
            },
            Shape::Items { of, max } => {
                let item = format!("item{depth}");
                quote! {
                    $(if let Some(n) = max {
                        $RT::check_items($value.len(), $(limit(*n))).map_err($RT::ser_error)?;
                    })
                    $(if of.has_bound() {
                        for $(&item) in $value.iter() {
                            $(of.checks(fcx, &item, depth + 4))
                        }
                    })
                }
            },
            Shape::Option(of) => {
                let inner = format!("inner{depth}");
                quote! {
                    if let $(fcx.mark("Some"))($(&inner)) = $value {
                        $(of.checks(fcx, &inner, depth + 4))
                    }
                }
            },
        }
    }

    /// What serializes `value` (a reference), its bounds already checked:
    /// `value` itself, unless it holds a byte array, which serde would write
    /// item by item.
    fn written(&self, fcx: &FileContext, value: &str, depth: usize) -> rust::Tokens {
        match self {
            Shape::Bytes(_) => quote!($RT::Bytes($value)),
            Shape::Items { of, .. } if of.holds_bytes() => {
                let item = format!("item{depth}");
                quote!(each($value, |$(&item)| $(of.written(fcx, &item, depth + 4))))
            },
            Shape::Option(of) if of.holds_bytes() => {
                let inner = format!("inner{depth}");
                quote!($value.as_ref().map(|$(&inner)| $(of.written(fcx, &inner, depth + 4))))
            },
            _ => quote!($value),
        }
    }

    /// The `with` module for it.
    fn module(&self, fcx: &FileContext) -> rust::Tokens {
        let plain = self.has_plain_leaf();
        let rust = self.rust(fcx);
        let result = fcx.mark("Result");

        quote! {
            pub mod $(self.key()) {
                use super::*;

                pub fn deserialize<'de, D: serde::Deserializer<'de>$(if plain { , T: serde::Deserialize<'de> })>(d: D) -> $(&result)<$(&rust), D::Error> {
                    serde::de::DeserializeSeed::deserialize($(self.seed(fcx)), d)
                }

                pub fn serialize<S: serde::Serializer$(if plain { , T: serde::Serialize })>(value: &$(&rust), s: S) -> $(&result)<S::Ok, S::Error> {
                    $(self.checks(fcx, "value", 12))
                    serde::Serialize::serialize($(if self.holds_bytes() { & })$(self.written(fcx, "value", 12)), s)
                }
            }
        }
    }
}


fn limit(n: u64) -> u32 {
    u32::try_from(n).unwrap_or(u32::MAX)
}


/// The `with` modules a file needs, collected while its positions render.
#[derive(Default)]
pub struct Helpers {
    modules: BTreeMap<String, rust::Tokens>,
    exact: bool,
    opt: bool,
    each: bool,
}


/// `ty`, written in schema `ns`, with the aliases that decide how it's encoded
/// replaced by what they stand for: one that carries a bound, as
/// [`Validation::expand_bounds`](comline_codegen::validation::Validation::expand_bounds)
/// does it, and also one that is `u8` or holds a `u8[]`. Any other alias stays
/// named. Names inside an expanded alias are as its own schema writes them.
fn expand(req: &GenerateRequest, ns: &str, ty: &TypeRef, depth: usize) -> TypeRef {
    // As deep as generation follows an alias; core already reports a cycle.
    if depth == 32 {
        return ty.clone();
    }
    match ty {
        TypeRef::Named(name) => match alias(req, ns, name) {
            Some((alias_ns, target)) => {
                let expanded = expand(req, alias_ns, target, depth + 1);
                if has_bounds(&expanded) || is_or_holds_bytes(&expanded) { expanded } else { ty.clone() }
            },
            None => ty.clone(),
        },
        TypeRef::Array { element, length, max } => TypeRef::Array {
            element: Box::new(expand(req, ns, element, depth + 1)), length: *length, max: *max,
        },
        other => other.clone(),
    }
}

/// `u8`, or a dynamic array of it at any depth.
fn is_or_holds_bytes(ty: &TypeRef) -> bool {
    match ty {
        TypeRef::Primitive(PrimitiveType::U8) => true,
        TypeRef::Array { element, length: None, .. } => is_or_holds_bytes(element),
        _ => false,
    }
}

/// The alias that `name`, as schema `ns` writes it, stands for: the schema
/// declaring it and its target. `None` for any other type.
fn alias<'r>(req: &'r GenerateRequest, ns: &str, name: &str) -> Option<(&'r str, &'r TypeRef)> {
    let declared = |ns: &str, name: &str| {
        let (ns, units) = req.schemas.iter().find(|(n, _)| facts::canonical_namespace(n) == facts::canonical_namespace(ns))?;
        units.iter().find_map(|unit| match unit {
            FrozenUnit::TypeAlias(unit_items::TypeAlias { name: n, target, .. }) if n == name => Some((ns.as_str(), target)),
            _ => None,
        })
    };

    declared(ns, name).or_else(|| {
        let origin = imports::origin(req, ns, name)?;
        declared(&origin.namespace, &origin.declared)
    })
}


/// The serde attribute a value of `ty` (as the file's schema writes it)
/// goes through, for its bounds or because it holds a byte array; `optional`
/// for an optional field. Empty when serde's own way does.
pub fn attribute(fcx: &FileContext, ty: &TypeRef, optional: bool) -> Result<rust::Tokens> {
    let expanded = expand(fcx.ctx.req, fcx.namespace, ty, 0);
    let inner = Shape::of(&expanded)?;
    if inner == Shape::Plain {
        return Ok(quote!());
    }
    fcx.needs.borrow_mut().runtime = true;

    // A maximum one level deep and a byte array go straight through the
    // runtime's own field adapters.
    if !optional {
        let adapters = match &inner {
            Shape::CharsMax(n) => Some(("string", format!("::<_, {}>", limit(*n)))),
            Shape::Bytes(None) => Some(("bytes", String::new())),
            Shape::Bytes(Some(n)) => Some(("bytes_max", format!("::<_, {}>", limit(*n)))),
            Shape::Items { of, max: Some(n) } if **of == Shape::Plain => Some(("vec", format!("::<_, _, {}>", limit(*n)))),
            _ => None,
        };
        if let Some((kind, generics)) = adapters {
            return Ok(quote! {
                #[serde(
                    deserialize_with = $(quoted(format!("{RT}::decode::{kind}{generics}"))),
                    serialize_with = $(quoted(format!("{RT}::encode::{kind}{generics}")))
                )]
            });
        }
    }

    let shape = if optional { Shape::Option(Box::new(inner)) } else { inner };
    let key = shape.key();
    {
        let mut helpers = fcx.bounds.borrow_mut();
        helpers.exact |= shape.uses_exact();
        helpers.opt |= optional;
        helpers.each |= shape.uses_each();
        if !helpers.modules.contains_key(&key) {
            helpers.modules.insert(key.clone(), shape.module(fcx));
        }
    }

    Ok(quote! {
        $(if optional {
            // An optional field may be left out of a JSON object, as one
            // without `with` may.
            #[serde(default)]
        })
        #[serde(with = $(quoted(format!("{MODULE}::{key}"))))]
    })
}


/// The file's `__comline_bounds` module; empty when nothing used it.
pub fn render_helpers(fcx: &FileContext) -> rust::Tokens {
    let helpers = fcx.bounds.borrow();
    if helpers.modules.is_empty() {
        return quote!();
    }

    let string = fcx.mark("String");
    let option = fcx.mark("Option");
    let result = fcx.mark("Result");

    let exact = helpers.exact.then(|| quote! {
        $(render_docs(Some("A string of exactly `.0` characters: more is refused before\nit's allocated, as a maximum is.")))
        #[derive(Clone, Copy)]
        pub struct Exact(pub u32);

        impl<'de> serde::de::DeserializeSeed<'de> for Exact {
            type Value = $(&string);

            fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> $(&result)<$(&string), D::Error> {
                let s: $(&string) = serde::de::DeserializeSeed::deserialize($RT::CharsSeed::<$(&string)>::new(self.0), d)?;
                if s.chars().count() != self.0 as usize {
                    return $(fcx.mark("Err"))(serde::de::Error::custom(::core::format_args!("a string of exactly {} characters", self.0)));
                }
                $(fcx.mark("Ok"))(s)
            }
        }
    });

    let opt = helpers.opt.then(|| quote! {
        $(render_docs(Some("An optional value, decoded through the seed `.0` when present.")))
        #[derive(Clone, Copy)]
        pub struct Opt<S>(pub S);

        impl<'de, S: serde::de::DeserializeSeed<'de>> serde::de::DeserializeSeed<'de> for Opt<S> {
            type Value = $(&option)<S::Value>;

            fn deserialize<D: serde::Deserializer<'de>>(self, d: D) -> $(&result)<Self::Value, D::Error> {
                d.deserialize_option(self)
            }
        }

        impl<'de, S: serde::de::DeserializeSeed<'de>> serde::de::Visitor<'de> for Opt<S> {
            type Value = $(&option)<S::Value>;

            fn expecting(&self, f: &mut ::core::fmt::Formatter<'_>) -> ::core::fmt::Result {
                f.write_str("an optional value")
            }

            fn visit_none<E: serde::de::Error>(self) -> $(&result)<Self::Value, E> {
                $(fcx.mark("Ok"))($(fcx.mark("None")))
            }

            fn visit_unit<E: serde::de::Error>(self) -> $(&result)<Self::Value, E> {
                $(fcx.mark("Ok"))($(fcx.mark("None")))
            }

            fn visit_some<D: serde::Deserializer<'de>>(self, d: D) -> $(&result)<Self::Value, D::Error> {
                self.0.deserialize(d).map($(fcx.mark("Some")))
            }
        }
    });

    let each = helpers.each.then(|| quote! {
        $(render_docs(Some("A list whose items are each written as `.1` makes them.")))
        pub struct Each<'a, T, F>(&'a [T], F);

        pub fn each<'a, T, R: serde::Serialize, F: Fn(&'a T) -> R>(items: &'a [T], f: F) -> Each<'a, T, F> {
            Each(items, f)
        }

        impl<'a, T, R: serde::Serialize, F: Fn(&'a T) -> R> serde::Serialize for Each<'a, T, F> {
            fn serialize<S: serde::Serializer>(&self, s: S) -> $(&result)<S::Ok, S::Error> {
                s.collect_seq(self.0.iter().map(&self.1))
            }
        }
    });

    quote! {
        $(render_docs(Some("How this file's bounded values (core#98) and byte arrays decode and\nencode: each module is a `#[serde(with)]` for one shape of them.")))
        #[doc(hidden)]
        #[allow(dead_code, unused_imports)]
        mod $MODULE {
            $(if let Some(exact) = exact {
                $exact
                $['\n']
            })
            $(if let Some(opt) = opt {
                $opt
                $['\n']
            })
            $(if let Some(each) = each {
                $each
                $['\n']
            })
            $(for module in helpers.modules.values() join ($['\n']) => $module)
        }
    }
}


/// For a struct with `@max_depth = max`: the public struct is declared
/// without serde's derive, which goes on `__<Name>Depth` as a `remote`
/// definition holding `fields` (with their serde attributes) instead, and
/// the struct's own `Serialize` and `Deserialize` count the nesting around
/// it. `validate` is the check a decoded value runs when `validate_on_decode`
/// is on ([`render_validate_call`](crate::genco::validation::render_validate_call)).
pub fn render_depth(
    fcx: &FileContext, name: &str, max: u64, fields: rust::Tokens, validate: Option<rust::Tokens>,
) -> rust::Tokens {
    fcx.needs.borrow_mut().runtime = true;

    let def = format!("__{name}Depth");
    let max = limit(max);
    let result = fcx.mark("Result");

    quote! {
        $(render_docs(Some(&format!(
            "[`{name}`]'s fields as serde reads and writes them; its own impls\ncount how deep it nests, at most {max} levels (`@max_depth`)."
        ))))
        #[doc(hidden)]
        #[allow(dead_code, non_camel_case_types)]
        #[derive($(fcx.mark("Serialize")), $(fcx.mark("Deserialize")))]
        #[serde(remote = $(quoted(name)))]
        struct $(&def) {
            $fields
        }

        impl $(&def) {
            fn depth<R>(f: impl FnOnce(&mut $RT::Depth) -> R) -> R {
                ::std::thread_local! {
                    static DEPTH: ::core::cell::Cell<$RT::Depth> =
                        const { ::core::cell::Cell::new($RT::Depth::new($max)) };
                }
                DEPTH.with(|cell| {
                    let mut depth = cell.get();
                    let r = f(&mut depth);
                    cell.set(depth);
                    r
                })
            }
        }

        impl $(fcx.mark("Serialize")) for $name {
            fn serialize<S: serde::Serializer>(&self, s: S) -> $(&result)<S::Ok, S::Error> {
                $(&def)::depth(|d| d.enter()).map_err($RT::ser_error)?;
                let r = $(&def)::serialize(self, s);
                $(&def)::depth(|d| d.leave());
                r
            }
        }

        impl<'de> $(fcx.mark("Deserialize"))<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(d: D) -> $(&result)<Self, D::Error> {
                $(&def)::depth(|d| d.enter()).map_err($RT::de_error)?;
                let r = $(&def)::deserialize(d);
                $(&def)::depth(|d| d.leave());
                $(match validate {
                    Some(call) => {
                        let value = r?;
                        $call.map_err(serde::de::Error::custom)?;
                        $(fcx.mark("Ok"))(value)
                    },
                    None => r,
                })
            }
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    use crate::genco::context::{test_request, Context};
    use comline_core::schema::ir::compiler::interpreter::incremental::IncrementalInterpreter;
    use comline_core::schema::ir::compiler::Compile;

    /// The shape and the attribute of each field of `api`'s one struct, in a
    /// package that also has a `shared` schema.
    fn fields(api: &str, shared: &str) -> Vec<(String, Shape, String)> {
        let req = test_request(vec![
            ("api".into(), IncrementalInterpreter::from_source(api)),
            ("shared".into(), IncrementalInterpreter::from_source(shared)),
        ]);
        let ctx = Context::new(&req).unwrap();
        let fcx = FileContext::new(&ctx, "api", &req.schemas[0].1);
        let fields = req.schemas[0].1.iter().find_map(|unit| match unit {
            FrozenUnit::Struct(unit_items::Struct { fields, .. }) => Some(fields),
            _ => None,
        });

        fields
            .unwrap()
            .iter()
            .filter_map(|field| match field {
                FrozenUnit::Field(unit_items::Field { name, ty, optional, .. }) => Some((name, ty, *optional)),
                _ => None,
            })
            .map(|(name, ty, optional)| {
                let shape = Shape::of(&expand(&req, "api", ty, 0)).unwrap();
                let attribute = attribute(&fcx, ty, optional).unwrap().to_string().unwrap();
                (name.clone(), shape, attribute)
            })
            .collect()
    }

    fn list(of: Shape, max: Option<u64>) -> Shape {
        Shape::Items { of: Box::new(of), max }
    }

    #[test]
    fn a_byte_array_is_recognised_through_any_alias() {
        let api = "use shared::Blob\nuse shared::Chunks\n\ntype Byte = u8\ntype Own = Byte[]\ntype Short = u8[max 3]\n\n\
                   struct Message {\n    a: u8[]\n    b: Byte[]\n    c: Own\n    d: Short\n    e: Short[]\n    \
                   f: Blob\n    g: Chunks\n    h: Own[max 2]\n}\n";
        // `Byte` is another type in `shared`: each alias is read where it's declared.
        let shared = "type Byte = u16\ntype Item = u8\ntype Blob = Item[]\ntype Chunks = Blob[]\ntype Label = Byte[]\n";

        let shapes: Vec<_> = fields(api, shared).into_iter().map(|(name, shape, _)| (name, shape)).collect();
        let expected = [
            ("a", Shape::Bytes(None)),
            ("b", Shape::Bytes(None)),
            ("c", Shape::Bytes(None)),
            ("d", Shape::Bytes(Some(3))),
            ("e", list(Shape::Bytes(Some(3)), None)),
            ("f", Shape::Bytes(None)),
            ("g", list(Shape::Bytes(None), None)),
            ("h", list(Shape::Bytes(None), Some(2))),
        ];
        pretty_assertions::assert_eq!(shapes, expected.map(|(name, shape)| (name.to_string(), shape)));
    }

    /// A dependency's schemas are in the request under its name, and import
    /// each other without it.
    #[test]
    fn an_alias_a_dependency_imports_from_itself_is_followed() {
        let shapes = "use geo::Blob\nuse geo::Name\n\nstruct Shape {\n    a: Blob\n    b: Name\n}\n";
        let mut req = test_request(vec![
            ("shared/shapes".into(), IncrementalInterpreter::from_source(shapes)),
            ("shared/geo".into(), IncrementalInterpreter::from_source("type Blob = u8[]\ntype Name = char[max 4]\n")),
        ]);
        req.dependencies = vec!["shared".into()];

        let shape = |name: &str| Shape::of(&expand(&req, "shared/shapes", &TypeRef::Named(name.into()), 0)).unwrap();
        assert_eq!(shape("Blob"), Shape::Bytes(None));
        assert_eq!(shape("Name"), Shape::CharsMax(4));
    }

    #[test]
    fn what_isnt_a_byte_array_is_left_to_serde() {
        let api = "use shared::Label\n\ntype Byte = u8\n\n\
                   struct Message {\n    a: u8\n    b: Byte\n    c: u8[4]\n    d: s8[]\n    e: u16[]\n    \
                   f: Label\n    g: u8[4][]\n    h: u8[][4]\n    i: string[]\n    optional j: Byte\n}\n";
        for (name, shape, attribute) in fields(api, "type Byte = u16\ntype Label = Byte[]\n") {
            assert_eq!(shape, Shape::Plain, "{name}");
            assert_eq!(attribute, "", "{name}");
        }
    }

    #[test]
    fn a_byte_array_goes_through_the_runtimes_own_adapters() {
        let api = "struct Message {\n    a: u8[]\n    b: u8[max 3]\n    optional c: u8[]\n    d: u8[max 3][]\n}\n";
        let attributes: Vec<_> = fields(api, "").into_iter().map(|(_, _, attribute)| attribute).collect();
        for (attribute, adapter) in attributes.iter().zip([
            "comline_runtime::bounds::decode::bytes\"",
            "comline_runtime::bounds::decode::bytes_max::<_, 3>\"",
            "__comline_bounds::option_of_bytes\"",
            "__comline_bounds::items_of_bytes_max_3\"",
        ]) {
            assert!(attribute.contains(adapter), "{attribute} instead of {adapter}");
        }
    }
}
