//! A value's `@validators`, lowered into Rust.
//!
//! [`comline_codegen::validation`] works out *what* runs on each field: the
//! alias chain's checks and the field's own, every property bound. This
//! module writes it down.
//!
//! TODO: the `impl Validate`, the `try_from` attribute and the decode shadow
//!  aren't ported yet: a type with anything to check isn't rendered.

//
use crate::genco::context::FileContext;

//
use comline_codegen::validation::Plan;
use comline_core::schema::ir::frozen::unit::FrozenUnit;
use comline_core::schema::ir::frozen::unit_items;

//
use eyre::Result;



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


/// Whether any member has something to check.
pub fn any_checks(members: &[Member]) -> bool {
    members.iter().any(|m| !m.plan.is_empty())
}
