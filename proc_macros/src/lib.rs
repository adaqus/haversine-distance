use proc_macro::TokenStream;
use quote::quote;
use syn::{parse_macro_input, ItemFn};

#[proc_macro_attribute]
pub fn profile(_attr: TokenStream, item: TokenStream) -> TokenStream {
    let input = parse_macro_input!(item as ItemFn);
    
    let visibility = &input.vis;
    let sig = &input.sig;
    let fn_name = &sig.ident;
    let block = &input.block;

    let expanded = quote! {
        #visibility #sig {
            static FRAME_NAME: &'static str = stringify!(#fn_name);
            crate::profiler::PROFILE_STACK.with(|stack| {
                let mut stack_b = stack.borrow_mut();
                stack_b.push(FRAME_NAME);
            });

            let __guard = crate::profiler::Guard::new(FRAME_NAME);
            
            #block
        }
    };

    TokenStream::from(expanded)
}
