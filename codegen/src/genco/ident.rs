//
use crate::ident::NOT_RAW;

//
use genco::prelude::*;



/// `#[serde(rename = "…")]` for a field or variant whose Rust identifier
/// ([`ident`](crate::ident::ident)) isn't its wire name, such as `self`
/// written `self_` (serde reads `r#type` as `type` itself); nothing otherwise.
pub fn serde_rename(name: &str) -> rust::Tokens {
    if !NOT_RAW.contains(&name) { return rust::Tokens::new() }

    quote!(#[serde(rename = $(quoted(name)))])

    //format!("{indent}#[serde(rename = \"{name}\")]\n")
}
