//
pub mod dispatcher;
pub mod client;

//
use comline_core::schema::ir::frozen::unit::FrozenUnit;
use comline_core::schema::ir::frozen::unit_items;

//
use genco::prelude::*;


pub struct ProtocolArgs<'a> {
    pub docstring: &'a str,
    pub name: &'a str,
    pub parameters: &'a Vec<FrozenUnit>,
    pub functions: &'a Vec<FrozenUnit>
}


/// Produces a Rust constant from a Schema constant
pub fn render_protocol(args: &ProtocolArgs) -> Tokens<Rust> {
    quote!()
}


/// Produces a Rust trait (for a Schema protocol) from a Schema protocol
fn render_protocol_trait(args: &ProtocolArgs) -> Tokens<Rust> {
    quote!(fn )
}


/// Produces a Rust trait function (for a Schema protocol function) from a Schema protocol function
fn render_protocol_trait_function(name: &str) -> Tokens<Rust> {
    quote!(fn $name )
}


/// Produces a Rust constant 
fn render_protocol_calls_constant(protocol_name: &str, calls: &[FrozenUnit]) -> Tokens<Rust> {
    let const_name = format!("{}_CALLS", protocol_name.to_uppercase());

    let calls_names = calls.iter().map(|c| match c {
        FrozenUnit::Function(unit_items::Function { name, ..}) => name,
        _ => {
            panic!("Shouldnt be here")
        }
    }).collect::<Vec<&String>>();


    quote!(pub const $const_name = &[$(for call in calls_names join(, ) => $(quoted(call)))];)
}


#[cfg(test)]
mod tests {
    //
    use comline_core::schema::ir::frozen::unit::FrozenUnit;
    use comline_core::schema::ir::frozen::unit_items;

    #[test]
    pub fn protocol_calls_constant_is_correct() {
        /*
        let protocol = &[
            FrozenUnit::Protocol(unit_items::Protocol {
                docstring: "".to_string(), parameters: vec![],
                name: "Foo".to_owned(), functions: vec![
                    
                ],
                span: (0, 0)
            })
        ];
        */

        let protocol_functions = &[
          FrozenUnit::Function(unit_items::Function {
                docstring: "".to_string(), parameters: vec![],
                name: "bar".to_owned(), arguments: vec![],
                 _return: None, throws: vec![],
                span: (0, 0)
            }),
            FrozenUnit::Function(unit_items::Function {
                docstring: "".to_string(), parameters: vec![],
                name: "baz".to_owned(), arguments: vec![],
                _return: None, throws: vec![],
                span: (0, 0)
            }),  
        ];
        
        let constant = super::render_protocol_calls_constant("Foo", protocol_functions);

        pretty_assertions::assert_eq!(
            constant.to_file_string().unwrap(),
            "pub const FOO_CALLS = &[\"bar\", \"baz\"];\n"
        );
    }
}
