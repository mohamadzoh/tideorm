use std::collections::HashMap;
use std::sync::OnceLock;

use parking_lot::RwLock;
use regex::Regex;

use super::{ModelSchema, SyncRegistry};

pub(super) static MODEL_SCHEMAS: RwLock<Vec<ModelSchema>> = RwLock::new(Vec::new());

/// Distributed registration emitted by `#[tideorm::model]` for sync discovery and column metadata.
#[doc(hidden)]
pub struct CompiledModelRegistration {
    pub source_path: &'static str,
    pub sync_schema: fn() -> ModelSchema,
    /// The model's table, which a query joining it names.
    pub table_name: fn() -> &'static str,
    pub schema_name: fn() -> Option<&'static str>,
    /// Physical column names used to resolve wildcard projections.
    pub column_names: fn() -> &'static [&'static str],
    /// Encryption metadata used by projections of a joined model.
    pub encrypted_column: fn(&str) -> Option<crate::model::EncryptedColumn>,
    /// The model's type for one of its columns, which binds a filter value on
    /// that column when another model's query joins the table.
    pub column_type: ColumnTypeOf,
    /// `std::any::type_name` of the model, which code knowing it only as
    /// `Serialize` finds it by.
    pub type_name: fn() -> &'static str,
    /// The model's `ModelMeta::__strip_hidden_payload`.
    pub strip_hidden: fn(&mut serde_json::Value, &[String]),
    /// Whether the project's rules forbid raw SQL, whatever the model's
    /// exceptions: what a raw statement naming no model is held to.
    pub forbids_raw_sql: bool,
    /// Whether the model is `read_only`, whose table sync leaves alone.
    pub read_only: bool,
}

/// A model's column-type lookup, as its registration carries it.
#[doc(hidden)]
pub type ColumnTypeOf = fn(&str) -> Option<crate::orm::ColumnType>;

inventory::collect!(CompiledModelRegistration);

/// The compiled models of `table` in `schema`, in registration order. The
/// registrations are fixed at link time, so they are grouped by table once.
fn registered<'a>(
    schema: Option<&'a str>,
    table: &str,
) -> impl Iterator<Item = &'static CompiledModelRegistration> + 'a {
    static BY_TABLE: OnceLock<HashMap<&str, Vec<&CompiledModelRegistration>>> = OnceLock::new();
    BY_TABLE
        .get_or_init(|| {
            let mut by_table = HashMap::<_, Vec<_>>::new();
            for model in inventory::iter::<CompiledModelRegistration> {
                by_table
                    .entry((model.table_name)())
                    .or_default()
                    .push(model);
            }
            by_table
        })
        .get(table)
        .map_or(&[][..], Vec::as_slice)
        .iter()
        .copied()
        .filter(move |model| (model.schema_name)() == schema)
}

/// The column type a compiled model declares for `column` of `table`, including
/// its schema when qualified: `None` when no model matches that identity.
pub(crate) fn registered_column_type(table: &str, column: &str) -> Option<crate::orm::ColumnType> {
    let (schema, table) = table
        .rsplit_once('.')
        .map_or((None, table), |(schema, table)| (Some(schema), table));
    registered(schema, table)
        .next()
        .and_then(|model| (model.column_type)(column))
}

/// Columns of the compiled model for a table in the requested schema.
pub(crate) fn registered_column_names(
    schema: Option<&str>,
    table: &str,
) -> &'static [&'static str] {
    registered(schema, table)
        .next()
        .map_or(&[], |model| (model.column_names)())
}

/// Resolve encryption metadata without conflating same-named tables in different schemas.
pub(crate) fn registered_encrypted_column(
    schema: Option<&str>,
    table: &str,
    column: &str,
) -> Option<crate::model::EncryptedColumn> {
    registered(schema, table).find_map(|model| (model.encrypted_column)(column))
}

/// Leave out of `value`, serialized from the type named `type_name`, what
/// `to_json` hides; a type that is no model hides only the global attributes.
#[cfg(feature = "translations")]
pub(crate) fn strip_hidden_of(type_name: &str, value: &mut serde_json::Value) {
    let global_hidden = crate::config::Config::get_hidden_attributes();
    let model = inventory::iter::<CompiledModelRegistration>
        .into_iter()
        .find(|model| (model.type_name)() == type_name);
    if let Some(model) = model {
        (model.strip_hidden)(value, &global_hidden);
    } else if let serde_json::Value::Object(members) = value {
        for attribute in &global_hidden {
            members.remove(attribute);
        }
    }
}

pub(super) fn register_compiled_models_matching(pattern: &str) -> usize {
    let Some(compiled_pattern) = compile_glob_pattern(pattern) else {
        return 0;
    };

    let mut registered = 0;

    for model in inventory::iter::<CompiledModelRegistration> {
        if glob_path_matches(&compiled_pattern, model.source_path) {
            if !model.read_only {
                SyncRegistry::register_schema((model.sync_schema)());
            }
            registered += 1;
        }
    }

    registered
}

fn compile_glob_pattern(pattern: &str) -> Option<Regex> {
    let normalized_pattern = normalize_path(pattern);
    let regex = glob_to_regex(&normalized_pattern);

    Regex::new(&regex).ok()
}

fn glob_path_matches(pattern: &Regex, candidate: &str) -> bool {
    let normalized_candidate = normalize_path(candidate);
    pattern.is_match(&normalized_candidate)
}

fn normalize_path(path: &str) -> String {
    path.replace('\\', "/")
}

fn glob_to_regex(pattern: &str) -> String {
    let mut regex = String::from("^");
    let mut chars = pattern.chars().peekable();

    while let Some(ch) = chars.next() {
        match ch {
            '*' => {
                if chars.peek() == Some(&'*') {
                    chars.next();
                    if chars.peek() == Some(&'/') {
                        chars.next();
                        regex.push_str("(?:[^/]+/)*");
                    } else {
                        regex.push_str(".*");
                    }
                } else {
                    regex.push_str("[^/]*");
                }
            }
            '?' => regex.push_str("[^/]"),
            '.' | '+' | '(' | ')' | '|' | '^' | '$' | '{' | '}' | '[' | ']' | '\\' => {
                regex.push('\\');
                regex.push(ch);
            }
            _ => regex.push(ch),
        }
    }

    regex.push('$');
    regex
}

/// Trait for models that can be synced with the database
///
/// This trait is automatically implemented by TideORM's model macros, which
/// describe the model's table as a `ModelSchema`.
pub trait SyncModel {
    /// Get the schema for this model
    fn sync_schema() -> ModelSchema;

    /// Register this model for synchronization; a `read_only` model, whose
    /// table sync never touches, is left out.
    fn register_for_sync() {
        if !Self::__read_only() {
            SyncRegistry::register_schema(Self::sync_schema());
        }
    }

    /// Whether the model is `read_only`.
    #[doc(hidden)]
    fn __read_only() -> bool {
        false
    }
}

/// Trait for registering one model or several at once
///
/// This is implemented for every model and for tuples of up to 16 model types.
/// Used by `TideConfig::models::<User>()` and `TideConfig::models::<(User, Post)>()`.
pub trait RegisterModels {
    /// Register the model, or every model in the tuple
    fn register_all();

    /// Each named model's type name and schema, which
    /// `Database::check_schema_for` compares with the database. `None` for an
    /// implementation of one's own, whose models TideORM cannot name.
    #[doc(hidden)]
    fn __schemas() -> Option<Vec<(&'static str, ModelSchema)>> {
        None
    }
}

impl<M: SyncModel> RegisterModels for M {
    fn register_all() {
        M::register_for_sync();
    }

    fn __schemas() -> Option<Vec<(&'static str, ModelSchema)>> {
        Some(vec![(std::any::type_name::<M>(), M::sync_schema())])
    }
}

impl RegisterModels for () {
    fn register_all() {}

    fn __schemas() -> Option<Vec<(&'static str, ModelSchema)>> {
        Some(Vec::new())
    }
}

macro_rules! impl_register_models_tuples {
    ($first:ident) => {
        impl<$first: SyncModel> RegisterModels for ($first,) {
            fn register_all() {
                $first::register_for_sync();
            }

            fn __schemas() -> Option<Vec<(&'static str, ModelSchema)>> {
                <$first as RegisterModels>::__schemas()
            }
        }
    };
    ($first:ident, $($rest:ident),+) => {
        impl_register_models_tuples!($($rest),+);

        impl<$first: SyncModel, $($rest: SyncModel),+> RegisterModels for ($first, $($rest),+) {
            fn register_all() {
                $first::register_for_sync();
                $($rest::register_for_sync();)+
            }

            fn __schemas() -> Option<Vec<(&'static str, ModelSchema)>> {
                let mut schemas = <$first as RegisterModels>::__schemas()?;
                $(schemas.extend(<$rest as RegisterModels>::__schemas()?);)+
                Some(schemas)
            }
        }
    };
}

impl_register_models_tuples!(
    T1, T2, T3, T4, T5, T6, T7, T8, T9, T10, T11, T12, T13, T14, T15, T16
);
