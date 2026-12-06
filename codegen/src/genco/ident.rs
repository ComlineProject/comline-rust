//
use crate::ident::NOT_RAW;

//
use genco::prelude::*;



/// `#[serde(rename = "…")]` for a field or variant whose identifier
/// ([`ident`]) isn't its wire name to serde.
/// indented by `indent`; empty otherwise.
pub fn serde_rename(name: &str) -> rust::Tokens {
    if !NOT_RAW.contains(&name) { return rust::Tokens::new() }

    quote!(#[serde(rename = $(quoted(name)))])

    //format!("{indent}#[serde(rename = \"{name}\")]\n")
}
