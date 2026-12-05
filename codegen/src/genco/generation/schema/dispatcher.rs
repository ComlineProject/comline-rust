//
use comline_core::schema::ir::frozen::{types::TypeRef, unit::FrozenUnit};

//
use genco::prelude::*;


#[allow(unused)]
// Produces
pub fn make_dispatcher() -> Tokens<Rust> {
    let transport_ref = rust::import("comline_runtime::format", "Json");
    let impl_block = make_dispatcher_impl_block("foo", transport_ref.direct());

    quote!()
}


#[allow(unused)]
/// Produces a Rust struct for a Schema protocol dispatch
pub fn make_dispatcher_struct(name: &str) -> Tokens<Rust> {
    quote!(
        
    )
}


#[allow(unused)]
/// Produces a Rust trait impl block for a Schema protocol dispatcher
pub fn make_dispatcher_impl_block(name: &str, transport_ref: rust::Import) -> Tokens<Rust> {
    let framing_ref = rust::import("comline_runtime::transport", "JsonRpcFraming").direct();

    quote!(
        pub fn serve(&self, transport: &mut T) -> Result<(), RuntimeError> {
            self.server_with_format(transport, $transport_ref::default());
        }

        pub fn serve_with_format<T: Transport, W: WireFormat>(transport: &mut T, format: W) -> Result<(), RuntimeError> {
            let framing = $framing_ref;
            Server::with_framing(self, format, framing).serve(transport, IR_HASH);
        }
    )
}



// -------  Dispatch Trait Implementation in a Dispatch structure ------ //

/// Produces a Rust trait impl block for a Schema protocol dispatcher
pub fn make_dispatcher_dispatch_trait_impl_block(name: &str) -> Tokens<Rust> {
    quote!(
        impl <S: $name> Dispatch for $(format!("{name}Dispatcher")) <S> {
            fn calls(&self) -> &'static [&'static str] { $(format!("{name}_CALLS")) }
        
        }
    )
}



#[cfg(test)]
mod tests {
    //
    use genco::prelude::*;
    use indoc::indoc;


    #[test]
    pub fn dispatcher_impl_block_is_correct() {
        let protocol_name = "Foo";
        
        let transport_ref = rust::import("comline_runtime::format", "BarFormat").direct();
        
        let constant = super::make_dispatcher_impl_block(protocol_name, transport_ref);

        // TODO: This is barely readable in the terminal without pretty format, look up something for it
        pretty_assertions::assert_eq!(
            constant.to_file_string().unwrap(),
            indoc! {r#"
                pub fn serve(&self, transport: &mut T) -> Result<(), RuntimeError> {
                    self.server_with_format(transport, comline_runtime::format::BarFormat::default());
                }
                
                pub fn serve_with_format<T: Transport, W: WireFormat>(transport: &mut T, format: W) -> Result<(), RuntimeError> {
                    let framing = comline_runtime::transport::JsonRpcFraming;
                    Server::with_framing(self, format, framing).serve(transport, IR_HASH);
                }
            "#}
        );
    }
}
