//
use comline_core::schema::ir::frozen::{types::TypeRef, unit::FrozenUnit};

//
use genco::prelude::*;


#[allow(unused)]
// Produces
pub fn render_dispatcher(format: &rust::Tokens, framing: &rust::Tokens) -> Tokens<Rust> {
    let impl_block = render_dispatcher_impl_block("foo", format, framing);

    quote!()
}


#[allow(unused)]
/// Produces a Rust struct for a Schema protocol dispatch
pub fn render_dispatcher_struct(name: &str) -> Tokens<Rust> {
    quote!(
        
    )
}


#[allow(unused)]
/// Produces a Rust trait impl block for a Schema protocol dispatcher.
/// `format` and `framing` are the types their encodings map to
/// (`FileContext::encoding_type`).
pub fn render_dispatcher_impl_block(
    name: &str, format: &rust::Tokens, framing: &rust::Tokens
) -> Tokens<Rust> {
    quote!(
        pub fn serve(&self, transport: &mut T) -> Result<(), RuntimeError> {
            self.server_with_format(transport, $format::default());
        }

        pub fn serve_with_format<T: Transport, W: WireFormat>(transport: &mut T, format: W) -> Result<(), RuntimeError> {
            let framing = $framing;
            Server::with_framing(self, format, framing).serve(transport, IR_HASH);
        }
    )
}



// -------  Dispatch Trait Implementation in a Dispatch structure ------ //

/// Produces a Rust trait impl block for a Schema protocol dispatcher
pub fn render_dispatcher_dispatch_trait_impl_block(name: &str) -> Tokens<Rust> {
    quote!(
        impl <S: $name> Dispatch for $(format!("{name}Dispatcher")) <S> {
            fn calls(&self) -> &'static [&'static str] { $(format!("{name}_CALLS")) }
        
        }
    )
}



/// Produces a Rust struct from a Schema protocol asyncness
pub fn render_async_dispatcher(protocol_name: &str) -> Tokens<Rust> {
    let proto_trait = "";
    let calls_const = "";


    quote!(
        pub struct $(protocol_name)AsyncDispatcher<S>(pub S);

        impl <S: $(proto_trait)> AsyncDispatch for $(protocol_name)AsyncDispatcher {
            fn calls(&self) -> &'static [&'static str] {
                $calls_const
            }
        }

        async fn dispatch<'a, P: AsyncPeer>(
            &'a self, call: Kind, params: &'a [u8], peer: &'a P,
        ) -> Result<Answer, RuntimeError> {
            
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
        
        // As `Encoding::ty` gives them: imported where they're from.
        let format = quote!($(rust::import("comline_runtime::format", "BarFormat")));
        let framing = quote!($(rust::import("acme_wire", "BazFraming")));

        let constant = super::render_dispatcher_impl_block(protocol_name, &format, &framing);

        // TODO: This is barely readable in the terminal without pretty format, look up something for it
        pretty_assertions::assert_eq!(
            constant.to_file_string().unwrap(),
            indoc! {r#"
                use acme_wire::BazFraming;
                use comline_runtime::format::BarFormat;

                pub fn serve(&self, transport: &mut T) -> Result<(), RuntimeError> {
                    self.server_with_format(transport, BarFormat::default());
                }
                
                pub fn serve_with_format<T: Transport, W: WireFormat>(transport: &mut T, format: W) -> Result<(), RuntimeError> {
                    let framing = BazFraming;
                    Server::with_framing(self, format, framing).serve(transport, IR_HASH);
                }
            "#}
        );
    }

    #[test]
    fn async_dispatcher_is_correct() {
        let protocol_name = "Foo";

        pretty_assertions::assert_eq!(
            super::render_async_dispatcher(protocol_name).to_file_string().unwrap(),
            indoc::indoc! {r#"
                pub struct FooAsyncDispatcher<S>(pub S);

                impl <S: FooTrait> AsyncDispatch for FooAsyncDispatcher {
                    fn calls(&self) -> &'static [&'static str] {
                        $calls_const
                    }
                }

                async fn dispatch<'a, P: AsyncPeer>(
                    &'a self, call: Kind, params: &'a [u8], peer: &'a P,
                ) -> Result<Answer, RuntimeError> {
                    
                }
            "#}
        )
    }
}
