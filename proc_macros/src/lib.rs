use proc_macro::TokenStream;
use quote::quote;
use syn::{parse_macro_input, AttrStyle, ItemFn};

#[proc_macro_attribute]
pub fn profile(_attr: TokenStream, item: TokenStream) -> TokenStream {
    let input = parse_macro_input!(item as ItemFn);

    let outer_attrs = input
        .attrs
        .iter()
        .filter(|a| matches!(a.style, AttrStyle::Outer));
    let inner_attrs = input
        .attrs
        .iter()
        .filter(|a| matches!(a.style, AttrStyle::Inner(_)));
    let visibility = &input.vis;
    let sig = &input.sig;
    let fn_name = &sig.ident;
    let block = &input.block;

    let expanded = quote! {
        #(#outer_attrs)*
        #visibility #sig {
            #(#inner_attrs)*
            static __PROFILE_ANCHOR_ID: ::std::sync::atomic::AtomicUsize =
                ::std::sync::atomic::AtomicUsize::new(0);
            let __profile_anchor_id =
                match __PROFILE_ANCHOR_ID.load(::std::sync::atomic::Ordering::Relaxed) {
                    0 => crate::profiler::register_anchor(&__PROFILE_ANCHOR_ID),
                    id => id,
                };
            let __profile_guard = crate::profiler::Guard::new(
                __profile_anchor_id,
                concat!(module_path!(), "::", stringify!(#fn_name)),
            );

            #block
        }
    };

    TokenStream::from(expanded)
}
