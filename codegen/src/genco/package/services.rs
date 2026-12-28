//! `Services` and `ClientServices`, which say what each side of the
//! connection provides.
//!
//! `Services` is for the side that accepts the connection, `ClientServices`
//! for the side that dials it. Each has one field per protocol that side can
//! provide. A field holds either an implementation of the protocol's trait,
//! or `Absent` to leave the protocol out.
//!
//! What a field may hold is expressed by a small trait per protocol (a
//! "slot" trait, `Provide<Protocol>`), implemented both for every
//! implementor of the protocol and for `Absent`. That way a field's type
//! decides at compile time whether the protocol is provided, and
//! `provide_on` registers only the ones that are.

//
use std::collections::HashSet;

//
use super::{display_path, per_protocol, entry_const, protocol_path, runtime_error, slot_of, Package, Shape};
use crate::genco::schema::render_docs;
use crate::ident::ident;

//
use comline_codegen::connections::Provided;
use comline_codegen::naming::pascal;

//
use genco::prelude::*;



/// The sides that have `provided` among them, as a doc links them.
fn sides_of(servers: bool, clients: bool) -> String {
    let mut named = Vec::new();
    if servers {
        named.push("[`Services`]");
    }
    if clients {
        named.push("[`ClientServices`]");
    }
    named.join(" or ")
}


/// `Absent`, what stands for a protocol left out.
pub fn render_absent(package: &Package, shape: &Shape) -> rust::Tokens {
    let left_out = match shape.negotiates {
        true => format!("and the `{}` handshake doesn't list it unless this end calls it.", package.connection.handshake),
        false => "and the connection has no dispatcher for it.".to_string(),
    };

    quote! {
        $(render_docs(Some(&format!(
            "A protocol left out of {}: it isn't provided,\n{left_out}",
            sides_of(!package.server.is_empty(), !package.client.is_empty())
        ))))
        #[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
        pub struct Absent;
    }
}


/// One trait per protocol, with the two ways to fill its slot: its
/// implementor, or `Absent`.
pub fn render_slots(package: &Package, shape: &Shape) -> rust::Tokens {
    let (any, conn) = shape.any_connection();
    let result = quote!(Result<(), $(runtime_error())>);
    let entry_ty = quote!(Option<$(per_protocol("ProtocolEntry"))<'static>>);

    let mut written: Vec<String> = Vec::new();
    let mut tokens = rust::Tokens::new();
    for p in package.server.iter().chain(&package.client) {
        let slot = slot_of(p);
        if written.contains(&slot) {
            continue;
        }
        if !written.is_empty() {
            tokens.line();
        }
        written.push(slot.clone());

        let path = protocol_path(p);
        let entry = entry_const(&p.namespace, &p.name);
        // A protocol the peer refused isn't registered: nothing will call
        // it, and `provide` would fail. With no negotiation there's nothing to
        // check against.
        let refused = shape.negotiates.then(|| {
            let agreed = match shape.asynchronous {
                true => "negotiated(&conn.weak_handle())",
                false => "negotiated(&mut *conn)",
            };
            quote! {
                if $agreed.is_some_and(|n| !n.accepts($(&entry).number)) {
                    return Ok(());
                }
            }
        });
        let dispatcher = if shape.asynchronous { "AsyncDispatcher" } else { "Dispatcher" };

        quote_in! { tokens =>
            $(render_docs(Some(&format!(
                "What provides `{}` in {}: its trait's implementor, or [`Absent`].",
                display_path(&p.namespace, &p.name),
                sides_of(package.server.contains(p), package.client.contains(p))
            ))))
            #[doc(hidden)]
            pub trait $(&slot) {
                $(if shape.negotiates {
                    $(render_docs(Some("Its entry in the protocols the handshake lists, when something provides it.")))
                    const ENTRY: $(&entry_ty);
                })
                fn provide<$(&any)>(self, conn: &mut $conn) -> $(&result);
            }

            impl $(&slot) for Absent {
                $(if shape.negotiates {
                    const ENTRY: $(&entry_ty) = None;
                })
                fn provide<$(&any)>(self, _conn: &mut $conn) -> $(&result) {
                    Ok(())
                }
            }

            impl<P: $(&path)$(shape.bound())> $(&slot) for P {
                $(if shape.negotiates {
                    const ENTRY: $(&entry_ty) = Some($(&entry));
                })
                fn provide<$(&any)>(self, conn: &mut $conn) -> $(&result) {
                    $refused
                    $(format!("{path}{dispatcher}"))(self).provide_on(conn)
                }
            }
        }
    }

    tokens
}


/// `Services` or `ClientServices`: what one side provides.
pub struct Side<'p> {
    pub ty: &'static str,
    /// What it's said to be in its docs.
    who: &'static str,
    provided: &'p [Provided],
    /// The generic standing for each protocol, by field.
    generics: Vec<String>,
}

impl<'p> Side<'p> {
    /// The sides that provide anything: the accepting side's, then the
    /// dialling side's.
    pub fn all(package: &'p Package, shape: &Shape) -> Vec<Side<'p>> {
        [Self::server(package, shape), Self::client(package, shape)].into_iter().flatten().collect()
    }

    pub fn server(package: &'p Package, _shape: &Shape) -> Option<Side<'p>> {
        Self::of("Services", "the accepting side", &package.server, package)
    }

    pub fn client(package: &'p Package, _shape: &Shape) -> Option<Side<'p>> {
        Self::of("ClientServices", "the dialling side", &package.client, package)
    }

    fn of(ty: &'static str, who: &'static str, provided: &'p [Provided], package: &Package) -> Option<Side<'p>> {
        if provided.is_empty() {
            return None;
        }

        // Generic names that nothing else in the module can mean: a protocol
        // is named after its trait, and one named `Transport` or
        // `Connection` would otherwise hide the item the signatures use.
        let used: HashSet<&str> = package
            .reserved
            .iter()
            .map(String::as_str)
            .chain(["T", "O", "P", "Services", "ClientServices", "Option", "Some", "None", "Result", "Ok", "Err", "Vec", "String", "Box"])
            .collect();
        let generics = provided
            .iter()
            .map(|p| {
                let mut name = pascal(&p.field);
                while used.contains(name.as_str()) {
                    name.push_str("Impl");
                }
                name
            })
            .collect();

        Some(Side { ty, who, provided, generics })
    }

    /// `A: ProvideA, B: ProvideB`.
    pub fn bounds(&self) -> String {
        self.provided
            .iter()
            .zip(&self.generics)
            .map(|(p, g)| format!("{g}: {}", slot_of(p)))
            .collect::<Vec<_>>()
            .join(", ")
    }

    /// `A, B`.
    pub fn generics(&self) -> String {
        self.generics.join(", ")
    }

    /// The struct, its constructors, a `with_` per field, and `provide_on`.
    pub fn render(&self, package: &Package, shape: &Shape) -> rust::Tokens {
        let ty = self.ty;
        let (any, conn) = shape.any_connection();
        let generics = self.generics();
        let absent = vec!["Absent"; self.provided.len()].join(", ");
        let fields: Vec<String> = self.provided.iter().map(|p| ident(&p.field)).collect();

        let withs = self.provided.iter().enumerate().map(|(i, p)| {
            let mut into = self.generics.clone();
            into[i] = "P".into();
            let moved = fields.iter().enumerate().map(|(j, field)| match i == j {
                true => quote!($field: provider,),
                false => quote!($field: self.$field,),
            });
            quote! {
                $(render_docs(Some(&format!(
                    "Provide `{}` with `provider`, in place of what was there.", display_path(&p.namespace, &p.name)
                ))))
                pub fn $(format!("with_{}", p.field))<P: $(protocol_path(p))$(shape.bound())>(self, provider: P) -> $ty<$(into.join(", "))> {
                    $ty {
                        $(for field in moved => $field$['\r'])
                    }
                }
            }
        });

        let provide_docs = match shape.negotiates {
            true => format!(
                "Provide every protocol given on `conn`: the peer's calls to them come here.\n\
                 The protocols left [`Absent`] aren't provided, and neither is one the\n\
                 `{}` handshake didn't accept (the peer refused it): it is skipped.",
                package.connection.handshake
            ),
            false => "Provide every protocol given on `conn`: the peer's calls to them come here.\n\
                      The protocols left [`Absent`] aren't provided."
                .to_string(),
        };
        let entries = shape.negotiates.then(|| {
            let entries = self.provided.iter().zip(&self.generics).map(|(p, g)| format!("<{g} as {}>::ENTRY", slot_of(p)));
            quote! {
                $['\n']
                $(render_docs(Some("The handshake's entries for the protocols given.")))
                #[doc(hidden)]
                pub fn entries(&self) -> Vec<$(per_protocol("ProtocolEntry"))<'static>> {
                    [$(for entry in entries join (, ) => $entry)].into_iter().flatten().collect()
                }
            }
        });

        quote! {
            $(render_docs(Some(&format!(
                "What {} provides: one field per protocol. Every field is a\n\
                 protocol's implementation, or [`Absent`] to leave the protocol out;\n\
                 `{ty}::new()` has them all absent, and `with_<field>` provides one.",
                self.who
            ))))
            pub struct $ty<$(&generics)> {
                $(for (field, g) in fields.iter().zip(&self.generics) => pub $field: $g,$['\r'])
            }

            impl $ty<$(&absent)> {
                $(render_docs(Some("Nothing provided yet.")))
                pub fn new() -> Self {
                    $ty {
                        $(for field in &fields => $field: Absent,$['\r'])
                    }
                }
            }

            impl Default for $ty<$(&absent)> {
                fn default() -> Self {
                    Self::new()
                }
            }

            impl<$(&generics)> $ty<$(&generics)> {
                $(for with in withs => $with$['\r'])
            }

            impl<$(self.bounds())> $ty<$(&generics)> {
                $(render_docs(Some(&provide_docs)))
                pub fn provide_on<$any>(self, conn: &mut $conn) -> Result<(), $(runtime_error())> {
                    $(for (p, field) in self.provided.iter().zip(&fields) => $(slot_of(p))::provide(self.$field, conn)?;$['\r'])
                    Ok(())
                }
                $entries
            }
        }
    }
}
