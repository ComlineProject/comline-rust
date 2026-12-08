//! A protocol's functions, as the renderers need them.
//!
//! [`Function`] gathers everything about one function that the declarations,
//! the dispatcher and the client each need: its arguments and their Rust
//! types, its return type, the errors it throws, its wire number and method
//! name, its timeout, and the checks its arguments run. Working this out
//! once keeps the three in agreement.

//
use crate::genco::{bounds, context::FileContext, types::render_type, validation::{self, Member}};
use crate::ident::{ident, method_ident};

//
use comline_codegen::connections;
use comline_codegen::naming::pascal;
use comline_core::schema::idl::annotations::MethodNames;
use comline_core::schema::ir::frozen::types::{PrimitiveType, TypeRef};
use comline_core::schema::ir::frozen::unit::{FrozenArgument, FrozenUnit};
use comline_core::schema::ir::frozen::unit_items;

//
use eyre::Result;
use genco::prelude::*;



/// One argument of a function.
pub struct Arg {
    /// The schema's name: the params struct's field on the wire.
    pub name: String,
    /// The same as a Rust identifier ([`ident`]).
    pub ident: String,
    /// The type in the trait's and the client's signatures (`&str`, `u32`).
    pub sig_ty: rust::Tokens,
    /// The type in the params struct: `&'a str` where `sig_ty` is `&str`,
    /// otherwise the same. The params struct decodes borrowed from the wire.
    pub field_ty: rust::Tokens,
    /// Whether `field_ty` borrows (`&'a str`).
    pub borrows: bool,
    /// The params struct field's serde attribute checking its bounds, if any.
    pub bounds: rust::Tokens,
}


/// One function of a protocol, as everything generated for it names it.
pub struct Function<'c> {
    /// The number a call to it carries: its position, or its wire number
    /// under an envelope that calls by number.
    pub call: u16,
    /// What a call names it on the wire, and the call table holds: the
    /// schema's name, or under JSON-RPC's qualified method names
    /// `ns.Proto/name`.
    pub method: String,
    /// The schema's name.
    pub name: String,
    /// The same as a Rust method name ([`method_ident`]).
    pub ident: String,
    /// The params struct, for a function that takes arguments.
    pub params_ty: Option<String>,
    /// Whether the params struct needs a `<'a>` (any `&str` argument).
    pub params_borrows: bool,
    pub args: Vec<Arg>,
    /// What the arguments check, as the params struct's members.
    pub members: Vec<Member<'c>>,
    pub ret: rust::Tokens,
    /// For a return with bounds: its wrapper type, and the attribute on the
    /// wrapper's field.
    pub ret_bounds: Option<(String, rust::Tokens)>,
    pub err_ty: String,
    /// `(ordinal, error struct type)` for each `!` on it.
    pub throws: Vec<(u16, String)>,
    /// `_return: None`, fire-and-forget: `Client::notify`, the dispatcher
    /// writes no envelope, the trait method returns `()` with no error. An
    /// explicit `-> ()` (`TypeRef::Unit`) is *not* this: it's a normal
    /// request/response with an empty ack.
    pub one_way: bool,
    /// `@timeout_ms = N`: the client calls with that timeout.
    pub timeout_ms: Option<u64>,
}

impl<'c> Function<'c> {
    /// The protocol `proto`'s functions, numbered by position: a connection
    /// numbers them again by its addressing.
    pub fn all_of(
        fcx: &FileContext<'c, '_>, proto: &str, parameters: &[FrozenUnit], functions: &[FrozenUnit],
    ) -> Result<Vec<Self>> {
        let names = MethodNames::of_protocol(parameters);

        functions
            .iter()
            .filter_map(|f| match f {
                FrozenUnit::Function(function) => Some(function),
                _ => None,
            })
            .enumerate()
            .map(|(i, function)| Self::of(fcx, proto, names, i as u16, function))
            .collect()
    }

    fn of(
        fcx: &FileContext<'c, '_>, proto: &str, names: MethodNames, call: u16, function: &unit_items::Function,
    ) -> Result<Self> {
        let unit_items::Function { name, parameters, arguments, _return, throws, .. } = function;
        let pascal_fn = pascal(name);

        let args = arguments.iter().map(|arg| Arg::of(fcx, arg)).collect::<Result<Vec<_>>>()?;
        let one_way = _return.is_none();

        let ret_bounds = match _return {
            Some(ty) => {
                let attribute = bounds::attribute(fcx, ty, false)?;
                (!attribute.is_empty()).then(|| (format!("__{proto}{pascal_fn}Return"), attribute))
            },
            None => None,
        };
        let ret = match _return {
            None | Some(TypeRef::Unit) => quote!(()),
            Some(ty) => render_type(fcx, ty),
        };

        // A one-way function carries no `!` (nowhere to deliver it).
        let throws: &[u16] = if one_way { &[] } else { throws };
        let throws = throws
            .iter()
            .map(|ordinal| {
                let error = fcx.errors.get(ordinal).cloned().unwrap_or_else(|| format!("UnknownError{ordinal}"));
                (*ordinal, error)
            })
            .collect();

        let timeout_ms = parameters.iter().find_map(|p| match p {
            FrozenUnit::Property { name, value } if name == "timeout_ms" => value.as_text()?.parse().ok(),
            _ => None,
        });

        Ok(Self {
            call,
            method: connections::method_name(fcx.namespace, proto, name, names),
            name: name.clone(),
            ident: method_ident(name),
            params_ty: (!args.is_empty()).then(|| format!("{proto}{pascal_fn}Params")),
            params_borrows: args.iter().any(|a| a.borrows),
            members: validation::argument_members(fcx, &format!("{proto}.{name}"), arguments)?,
            args,
            ret,
            ret_bounds,
            err_ty: format!("{proto}{pascal_fn}Error"),
            throws,
            one_way,
            timeout_ms,
        })
    }

    /// The value the dispatcher encodes for a returned `value`: through the
    /// bounds wrapper, if the return has bounds.
    pub fn returned(&self, value: &str) -> rust::Tokens {
        match &self.ret_bounds {
            Some((wrapper, _)) => quote!($wrapper($value)),
            None => quote!($value),
        }
    }

    /// What follows a client's `fmt.decode(payload)` to unwrap the bounds
    /// wrapper, if the return has one.
    pub fn unwrap_return(&self) -> rust::Tokens {
        match &self.ret_bounds {
            Some((wrapper, _)) => quote!(.map(|r: $wrapper| r.0)),
            None => quote!(),
        }
    }

    /// The `, name: ty, ..` a method takes after `self`; empty for none.
    pub fn sig_args(&self) -> rust::Tokens {
        quote!($(for arg in &self.args => , $(&arg.ident): $(&arg.sig_ty)))
    }
}


impl Arg {
    fn of(fcx: &FileContext, arg: &FrozenArgument) -> Result<Self> {
        // A string is passed by reference and decoded borrowed from the
        // receive buffer; everything else is owned.
        let (sig_ty, field_ty, borrows) = match &arg.ty {
            TypeRef::Primitive(PrimitiveType::String) => (quote!(&str), quote!(&'a str), true),
            ty => (render_type(fcx, ty), render_type(fcx, ty), false),
        };

        Ok(Self {
            name: arg.name.clone(),
            ident: ident(&arg.name),
            sig_ty,
            field_ty,
            borrows,
            bounds: bounds::attribute(fcx, &arg.ty, false)?,
        })
    }
}
