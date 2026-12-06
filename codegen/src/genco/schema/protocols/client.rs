//
use genco::prelude::*;



/// Produces a Rust struct from a Schema protocol asyncness
pub fn render_async_sender(protocol_name: &str) -> Tokens<Rust> {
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


#[cfg(test)]
mod tests {
    #[test]
    fn async_sender_is_correct() {
        let protocol_name = "Foo";

        pretty_assertions::assert_eq!(
            super::render_async_sender(protocol_name).to_file_string().unwrap(),
            indoc::indoc! {r#"
                pub struct FooAsyncSender<'p, P: Fooff>(pub &'p P);

                impl<'p, P: Fooff> FooAsyncSender<'p, P> {

                }
            "#}
        )
    }
}
