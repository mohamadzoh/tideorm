//! Rewriting the paths in a field's type for the places the derive writes it.

use proc_macro2::{Group, Ident, TokenStream, TokenTree};
use quote::{ToTokens, quote_spanned};
use syn::Type;

/// `ty` with `Self` written as the model: the derive also names the type
/// outside the model's impls, where `Self` is another type or none.
pub(crate) fn with_self_named(ty: &Type, model: &Ident) -> Type {
    let mut found = false;
    let named = rewrite(ty.to_token_stream(), &mut |ident| {
        (ident == "Self").then(|| {
            found = true;
            let mut model = model.clone();
            model.set_span(ident.span());
            model.into_token_stream()
        })
    });
    if !found {
        return ty.clone();
    }
    syn::parse2(named).expect("a type names the model wherever it names `Self`")
}

/// `tokens`, written beside the model, as the hidden entity module below it
/// has to write them: `super::Status` is `super::super::Status` there.
pub(crate) fn one_module_down(tokens: TokenStream) -> TokenStream {
    rewrite(tokens, &mut |ident| {
        (ident == "super").then(|| quote_spanned!(ident.span()=> super::super))
    })
}

/// `tokens` with each identifier that begins a path replaced by what
/// `replace` answers for it, inside groups too.
fn rewrite(
    tokens: TokenStream,
    replace: &mut impl FnMut(&Ident) -> Option<TokenStream>,
) -> TokenStream {
    let mut rewritten = TokenStream::new();
    let mut colons = 0;
    for token in tokens {
        let begins_path = colons < 2;
        colons = match &token {
            TokenTree::Punct(punct) if punct.as_char() == ':' => colons + 1,
            _ => 0,
        };
        match token {
            TokenTree::Group(group) => {
                let mut inner = Group::new(group.delimiter(), rewrite(group.stream(), replace));
                inner.set_span(group.span());
                rewritten.extend([TokenTree::Group(inner)]);
            }
            TokenTree::Ident(ident) if begins_path => match replace(&ident) {
                Some(replacement) => rewritten.extend(replacement),
                None => rewritten.extend([TokenTree::Ident(ident)]),
            },
            token => rewritten.extend([token]),
        }
    }
    rewritten
}
