use super::Translated;
use crate::orm::Value;
use crate::orm::sql_builder::{ColumnType, Nullable, ValueType};
use crate::prelude::TideConfig;
use serde_json::json;

#[test]
fn it_reads_and_writes_the_language_object() {
    let title = Translated::from([("en", "Shoes"), ("ar", "أحذية")]);
    let document = json!({"ar": "أحذية", "en": "Shoes"});
    assert_eq!(serde_json::to_value(&title).unwrap(), document);
    assert_eq!(
        Value::from(title.clone()),
        Value::Json(Some(Box::new(document.clone())))
    );
    let read = <Translated as ValueType>::try_from(Value::from(title.clone())).unwrap();
    assert_eq!(read, title);

    assert_eq!(<Translated as Nullable>::null(), Value::Json(None));
    assert_eq!(
        <Translated as ValueType>::column_type(),
        <serde_json::Value as ValueType>::column_type()
    );
    assert_eq!(<Option<Translated>>::column_type(), ColumnType::JsonBinary);

    for wrong in [json!(null), json!("Shoes"), json!({"en": 1})] {
        let value = Value::Json(Some(Box::new(wrong.clone())));
        assert!(
            <Translated as ValueType>::try_from(value).is_err(),
            "{wrong}"
        );
    }
}

#[test]
fn it_falls_back_to_the_configured_language() {
    let mut title = Translated::from([("en", "Shoes"), ("ar", "أحذية")]);
    TideConfig::reset();
    TideConfig::init().fallback_language("ar").apply();
    let fallback = title.get_or_fallback("de").cloned();
    TideConfig::reset();
    assert_eq!(fallback.as_deref(), Some("أحذية"));
    assert_eq!(
        title.get_or_fallback("de").map(String::as_str),
        Some("Shoes")
    );
    assert_eq!(title.get("de"), None);

    assert_eq!(title.remove("en").as_deref(), Some("Shoes"));
    assert_eq!(title.get_or_fallback("de"), None);
    assert!(title.languages().eq(["ar"]));

    let numbers: Translated<i64> = [("en", 1)].into_iter().collect();
    assert_eq!(numbers.get("en"), Some(&1));
}
