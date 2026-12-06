//! Bounds on types (core#98), checked while decoding and encoding.
//!
//! A bound is part of the type, so it's checked always, by every decoder and
//! encoder: it isn't one of the optional validators `validate_on_decode`
//! turns on. Every bounded position (a struct or error field, a function's
//! argument or its return) decodes through `comline_runtime::bounds`, which
//! refuses an oversized length before allocating, and encodes after checking
//! the whole value, so nothing is written for a value over its bound.
//!
//! - **Inline bounds** (`char[max 64]`, `u32[max 10]`, `char[2]`) are the
//!   native type, checked: `String`, `Vec<T>`.
//! - **Bounded aliases** stay plain aliases (`type Name = char[max 32]` is
//!   `pub type Name = String`), and each use site checks the alias's bound
//!   ([`Validation::expand_bounds`](comline_codegen::validation::Validation::expand_bounds)).
//! - **A single-level maximum** goes straight through the runtime's field
//!   adapters (`bounds::decode::string::<_, N>` and the rest). Anything
//!   else (nested bounds, an optional bounded value, an exact string length)
//!   gets a `with` module of its own in the file's `__comline_bounds`, built
//!   from the runtime's `CharsSeed` and `ItemsSeed`.
//! - **`@max_depth`** puts the struct's `Serialize` and `Deserialize`
//!   through a `Depth` count per thread ([`render_depth`]).

//
use std::collections::BTreeMap;

//
use crate::genco::context::FileContext;
use crate::genco::schema::render_docs;

//
use comline_core::schema::ir::frozen::types::{PrimitiveType, TypeRef};

//
use eyre::{eyre, Result};
use genco::prelude::*;



const RT: &str = "comline_runtime::bounds";

/// The file's helper module.
const MODULE: &str = "__comline_bounds";


/// What a position checks, from its type with bounded aliases expanded.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Shape {
    /// Nothing here: the value's own type checks whatever it holds.
    Plain,
    CharsMax(u64),
    CharsExact(u64),
    /// A dynamic array, with a maximum or (holding bounded items) without.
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
                if Shape::of(element)? != Shape::Plain {
                    return Err(eyre!(
                        "a fixed-length array of bounded values isn't supported by the Rust generator yet \
                         (core#98): bound the array (`T[max N]`) instead"
                    ));
                }
                Shape::Plain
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

    /// A name for its `with` module, unique to the shape.
    fn key(&self) -> String {
        match self {
            Shape::Plain => "value".into(),
            Shape::CharsMax(n) => format!("chars_max_{n}"),
            Shape::CharsExact(n) => format!("chars_{n}"),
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
            Shape::Items { of, .. } => quote!($(fcx.mark("Vec"))<$(of.rust(fcx))>),
            Shape::Option(of) => quote!($(fcx.mark("Option"))<$(of.rust(fcx))>),
        }
    }

    fn has_plain_leaf(&self) -> bool {
        match self {
            Shape::Plain => true,
            Shape::CharsMax(_) | Shape::CharsExact(_) => false,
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
            Shape::Plain => quote!(),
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
                    $(if **of != Shape::Plain {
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
                    serde::Serialize::serialize(value, s)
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
}


/// The serde attribute that checks a value of `ty` (as the file's schema
/// writes it, bounded aliases included), `optional` for an optional field;
/// empty for no bound.
pub fn attribute(fcx: &FileContext, ty: &TypeRef, optional: bool) -> Result<rust::Tokens> {
    let expanded = fcx.ctx.validation.expand_bounds(fcx.namespace, ty);
    let inner = Shape::of(&expanded)?;
    if inner == Shape::Plain {
        return Ok(quote!());
    }
    fcx.needs.borrow_mut().runtime = true;

    // A maximum one level deep goes straight through the runtime's own
    // field adapters.
    if !optional {
        let adapters = match &inner {
            Shape::CharsMax(n) => Some(("string", format!("_, {}", limit(*n)))),
            Shape::Items { of, max: Some(n) } if **of == Shape::Plain => Some(("vec", format!("_, _, {}", limit(*n)))),
            _ => None,
        };
        if let Some((kind, generics)) = adapters {
            return Ok(quote! {
                #[serde(
                    deserialize_with = $(quoted(format!("{RT}::decode::{kind}::<{generics}>"))),
                    serialize_with = $(quoted(format!("{RT}::encode::{kind}::<{generics}>")))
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

    quote! {
        $(render_docs(Some("How this file's bounded values decode and encode (core#98): each\nmodule is a `#[serde(with)]` for one shape of bounds.")))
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
