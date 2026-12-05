//
use genco::prelude::*;



/// Produces a Rust struct from a Schema protocol asyncness
pub fn make_async_sender(protocol_name: &str) -> Tokens<Rust> {
    let async_peer = "";
    let protocol_number = "";

    quote!(
        pub struct $(protocol_name)AsyncSender<'p, P: $(async_peer)>(pub &'p P);
        
        impl<'p, P: $(async_peer)> $(protocol_name)AsyncSender<'p, P> {
            pub const PROTOCOL: ProtocolNumber = $(protocol_number);

            pub fn new(peer: &'p P) -> Self { Self(peer) }
        }
    )
}


/// Produces a Rust struct from a Schema protocol asyncness
pub fn make_async_dispatcher(protocol_name: &str) -> Tokens<Rust> {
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
    #[test]
    fn async_sender_is_correct() {
        let protocol_name = "Foo";

        pretty_assertions::assert_eq!(
            super::make_async_sender(protocol_name).to_file_string().unwrap(),
            indoc::indoc! {r#"
                pub struct FooAsyncSender<'p, P: Fooff>(pub &'p P);

                impl<'p, P: Fooff> FooAsyncSender<'p, P> {

                }
            "#}
        )
    }

    #[test]
    fn async_dispatcher_is_correct() {
        let protocol_name = "Foo";

        pretty_assertions::assert_eq!(
            super::make_async_sender(protocol_name).to_file_string().unwrap(),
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

