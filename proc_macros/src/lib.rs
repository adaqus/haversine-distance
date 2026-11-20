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
            let call_path = crate::profiler::PROFILE_STACK.with(|stack| {
                let stack_b = stack.borrow();
                stack_b.iter().map(|frame| frame.name.as_str()).collect::<Vec<_>>().join("/")
            });

            let frame_name = format!("{}/{}", call_path, stringify!(#fn_name));
            let frame = crate::profiler::Frame {
                name: frame_name.clone(),
            };
            let __guard = crate::profiler::Guard::new(frame_name);
            crate::profiler::PROFILE_STACK.with(|stack| {
                let mut stack_b = stack.borrow_mut();
                stack_b.push(frame);
            });
            
            let result = (|| #block)();
            
            result
        }
    };

    TokenStream::from(expanded)
}
