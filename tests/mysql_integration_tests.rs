//! MySQL integration tests: the scenarios every backend runs, in
//! `support/integration_parity.rs`; those of the server backends, in
//! `support/review_backend.rs`; and the MySQL-family ones, in
//! `support/mysql_family.rs`.
//!
//! Opt-in: set `RUN_MYSQL_TESTS` or `MYSQL_DATABASE_URL`; `SKIP_MYSQL_TESTS`
//! turns them off again. Once enabled, an unreachable server fails the run.
//!
//! Run with:
//! cargo test --test mysql_integration_tests --no-default-features --features mysql,runtime-tokio

#[path = "support/mysql_family_test_config.rs"]
mod test_config;

static SERVER: test_config::Server = test_config::Server::new("MySQL", "MYSQL");

mod backend {
    use tideorm::TideConfig;
    use tideorm::config::DatabaseType;

    use super::SERVER;

    pub const DATABASE_TYPE: DatabaseType = DatabaseType::MySQL;

    pub fn database_url() -> &'static str {
        SERVER.database_url()
    }

    pub async fn connect() -> bool {
        if !SERVER.enabled() {
            println!("{}", SERVER.skipped("test"));
            return false;
        }
        TideConfig::init()
            .database_type(DatabaseType::MySQL)
            .database(SERVER.database_url())
            .max_connections(5)
            .connect()
            .await
            .expect("failed to connect to MySQL");
        true
    }
}

#[path = "support/schema_script.rs"]
mod schema_script;

#[path = "support/integration_parity.rs"]
mod parity;

#[path = "support/catalog_parity.rs"]
mod catalog_parity;

#[path = "support/features/mod.rs"]
mod features;

#[path = "support/review_backend.rs"]
mod review_backend;

#[path = "support/mysql_family.rs"]
mod mysql_family;
