//! `product`, `summary` and `capability` mean something only where a product
//! is declared; everywhere else they are ordinary names.

use intent_lang_syntax::ast::*;
use intent_lang_syntax::parse;

fn product(src: &str) -> ProductDecl {
    let prog = parse(src).unwrap();
    prog.declarations
        .into_iter()
        .find_map(|d| match d.node {
            Declaration::Product(p) => Some(p),
            _ => None,
        })
        .unwrap()
}

#[test]
fn a_product_keeps_its_capabilities_in_order() {
    let p = product(
        r#"@doc("说明") product "售后工单" {
             summary: "客户自己提交"
             capability "流转协作": "客服接手"
             capability "自助售后"
           }"#,
    );
    assert_eq!(p.name, "售后工单");
    assert_eq!(p.summary.as_deref(), Some("客户自己提交"));
    let caps: Vec<(&str, Option<&str>)> = p
        .capabilities
        .iter()
        .map(|c| (c.node.name.as_str(), c.node.description.as_deref()))
        .collect();
    assert_eq!(
        caps,
        vec![("流转协作", Some("客服接手")), ("自助售后", None)]
    );
    assert_eq!(p.annotations.len(), 1);
}

#[test]
fn the_words_stay_usable_as_names() {
    let prog = parse(
        r#"
        type product { summary: Int }
        type Line { product: product  capability: Int  summary: Int }
        intent Order(product: Line, capability: Int) {
          modifies product.summary
          require product: product.capability == capability
          require summary: product.summary > 0
          ensure capability: product.summary' == capability
        }
        product "名字" {}
        "#,
    )
    .unwrap();
    assert_eq!(prog.declarations.len(), 4);
}

#[test]
fn malformed_products_say_what_is_expected() {
    for (src, message) in [
        ("product Name {}", "expected string literal"),
        (
            "product \"p\" { goal \"g\" {} }",
            "expected summary/capability",
        ),
        (
            "product \"p\" { summary: \"a\" summary: \"b\" }",
            "duplicate `summary`",
        ),
        (
            "product \"p\" { capability: \"a\" }",
            "expected string literal",
        ),
    ] {
        let e = parse(src).unwrap_err();
        assert!(e.message.contains(message), "{src}: {}", e.message);
    }
}
