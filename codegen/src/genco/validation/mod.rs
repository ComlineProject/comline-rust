//! A value's `@validators`, lowered into Rust.
//!
//! [`comline_codegen::validation`] works out *what* runs on each field: the
//! alias chain's checks and the field's own, every property bound. This
//! module writes it down: an `impl comline_runtime::validation::Validate`
//! per struct, error and params struct that has anything to check, and,
//! when `validate_on_decode` asks for it, the shadow type that makes decoding
//! run those checks.

//
mod expressions;

//
use crate::genco::{context::FileContext, schema::render_docs};
use crate::ident::ident;

//
use comline_codegen::validation::{Plan, ValidateOnDecode};
use comline_core::schema::ir::frozen::unit::{FrozenArgument, FrozenUnit};
use comline_core::schema::ir::frozen::unit_items;

//
use eyre::Result;
use genco::prelude::*;



const RT: &str = "comline_runtime::validation";


/// One member of a validated type and what to check on it.
pub struct Member<'a> {
    pub name: String,
    pub optional: bool,
    pub plan: Plan<'a>,
}


/// The plans for the fields of the struct or error `owner`.
pub fn field_members<'c>(fcx: &FileContext<'c, '_>, owner: &str, fields: &'c [FrozenUnit]) -> Result<Vec<Member<'c>>> {
    fields
        .iter()
        .filter_map(|field| match field {
            FrozenUnit::Field(unit_items::Field { name, ty, optional, parameters, .. }) => {
                Some((name, ty, optional, parameters))
            },
            _ => None,
        })
        .map(|(name, ty, optional, parameters)| {
            let at = format!("schema '{}', '{owner}.{name}'", fcx.namespace);
            Ok(Member {
                name: name.clone(),
                optional: *optional,
                plan: fcx.ctx.validation.plan(fcx.namespace, ty, parameters, &at)?,
            })
        })
        .collect()
}


/// The plans for the arguments of `owner` (`Proto.function`), as its
/// params struct's fields.
pub fn argument_members<'c>(fcx: &FileContext<'c, '_>, owner: &str, arguments: &[FrozenArgument]) -> Result<Vec<Member<'c>>> {
    arguments
        .iter()
        .map(|arg| {
            let at = format!("schema '{}', '{owner}' argument '{}'", fcx.namespace, arg.name);
            Ok(Member {
                name: arg.name.clone(),
                optional: false,
                plan: fcx.ctx.validation.plan(fcx.namespace, &arg.ty, &[], &at)?,
            })
        })
        .collect()
}


/// Whether any member has something to check.
pub fn any_checks(members: &[Member]) -> bool {
    members.iter().any(|m| !m.plan.is_empty())
}


/// Whether decoding a type with these `members` runs their checks: the
/// request asks for it, and there's something to check.
pub fn checks_on_decode(fcx: &FileContext, members: &[Member]) -> bool {
    fcx.ctx.req.validate_on_decode != ValidateOnDecode::Off && any_checks(members)
}


/// The call that runs a decoded `value`'s checks, as `validate_on_decode`
/// asks: all of them, or up to the first that fails.
pub fn render_validate_call(fcx: &FileContext) -> rust::Tokens {
    let verb = match fcx.ctx.req.validate_on_decode {
        ValidateOnDecode::First => "validate_first",
        _ => "validate",
    };
    quote!($RT::Validate::$verb(&value))
}


/// `impl Validate for ty`, or nothing when no member has a check.
/// `lifetime` is `<'a>` for a borrowing params struct, else empty.
pub fn render_validate_impl(fcx: &FileContext, ty: &str, lifetime: &str, members: &[Member]) -> Result<rust::Tokens> {
    if !any_checks(members) {
        return Ok(quote!());
    }
    fcx.needs.borrow_mut().runtime = true;

    let mut body = rust::Tokens::new();
    for member in members.iter().filter(|m| !m.plan.is_empty()) {
        let field = ident(&member.name);
        let plan = render_plan(&member.plan)?;
        quote_in! { body =>
            {
                let path = $RT::field_path(path, $(quoted(&member.name)));
                $(if member.optional {
                    if let $(fcx.mark("Some"))(value) = &self.$(&field) {
                        $plan
                    }
                } else {
                    let value = &self.$(&field);
                    $plan
                })
            }
        }
        body.push();
    }

    // A check need not mention `value` (or a member only recurse), and with
    // nothing to check `out` and `first` go unused.
    Ok(quote! {
        impl$lifetime $RT::Validate for $ty$lifetime {
            #[allow(unused_variables)]
            fn validate_into(&self, path: &str, out: &mut $(fcx.mark("Vec"))<$RT::ValidationError>, first: bool) {
                $body
            }
        }
    })
}


/// For `validate_on_decode`: the attribute that routes decoding of `ty`
/// through its unchecked shadow ([`render_decode_shadow`]), or nothing when
/// decoding stays as it is.
pub fn render_try_from_attribute(fcx: &FileContext, ty: &str, members: &[Member]) -> rust::Tokens {
    if !checks_on_decode(fcx, members) {
        return quote!();
    }
    quote!(#[serde(try_from = $(quoted(shadow_name(ty))))])
}


/// The shadow type [`render_try_from_attribute`] names: the same `fields`
/// (with their serde attributes), decoded without checks, and a `TryFrom`
/// that runs them.
pub fn render_decode_shadow(fcx: &FileContext, ty: &str, members: &[Member], fields: rust::Tokens) -> rust::Tokens {
    if !checks_on_decode(fcx, members) {
        return quote!();
    }

    let shadow = shadow_name(ty);
    let error = match fcx.ctx.req.validate_on_decode {
        ValidateOnDecode::First => "ValidationError",
        _ => "ValidationErrors",
    };
    let moves = members.iter().map(|m| ident(&m.name));

    quote! {
        $(render_docs(Some(&format!("[`{ty}`] as decoded, before its checks run."))))
        #[doc(hidden)]
        #[allow(non_camel_case_types)]
        #[derive($(fcx.mark("Deserialize")))]
        pub struct $(&shadow) {
            $fields
        }

        impl TryFrom<$(&shadow)> for $ty {
            type Error = $RT::$error;

            fn try_from(raw: $(&shadow)) -> $(fcx.mark("Result"))<Self, Self::Error> {
                let value = Self {
                    $(for name in moves => $(&name): raw.$(&name),$['\r'])
                };
                $(render_validate_call(fcx))?;
                $(fcx.mark("Ok"))(value)
            }
        }
    }
}


/// After a params struct `p` decodes: `refuse` the call the way an
/// undecodable one is refused, when its checks fail.
pub fn render_params_check(refuse: rust::Tokens) -> rust::Tokens {
    quote! {
        if $RT::Validate::validate_first(&p).is_err() {
            $refuse;
        }
    }
}


fn shadow_name(ty: &str) -> String {
    format!("__{ty}Unchecked")
}


/// The checks on `value` (a reference) at `path` (a `String`), then on its
/// elements, then its own validation.
fn render_plan(plan: &Plan) -> Result<rust::Tokens> {
    let mut tokens = rust::Tokens::new();

    // What a check sees ignores bounds, as its `for` does: a bounded string
    // (`char[max 32]`, or `string` given a default maximum) is still text,
    // its length counted in characters (core#98).
    let base = plan.base.without_bounds();
    for check in &plan.checks {
        let args = check
            .params
            .iter()
            .map(|(name, value)| format!("{name} = {}", expressions::value_text(value)))
            .collect::<Vec<_>>()
            .join(", ");
        tokens.append(format!("// {}({args})", check.validator));
        tokens.push();

        for assert in check.asserts {
            let FrozenUnit::Assert(unit_items::Assert { expr, message, .. }) = assert else { continue };
            let condition = expressions::condition(expr, check, &base)?;
            let message = expressions::message(message, check, &base);
            quote_in! { tokens =>
                if first && !out.is_empty() {
                    return;
                }
                if !($condition) {
                    out.push($RT::ValidationError {
                        field: path.clone(),
                        message: $message,
                    });
                }
            }
            tokens.push();
        }
    }

    if let Some(elements) = &plan.elements {
        let elements = render_plan(elements)?;
        quote_in! { tokens =>
            for (i, value) in value.iter().enumerate() {
                let path = $RT::index_path(&path, i);
                $elements
            }
        }
        tokens.push();
    }

    if plan.nested {
        quote_in!(tokens => $RT::Validate::validate_into(value, &path, out, first););
        tokens.push();
    }

    Ok(tokens)
}
