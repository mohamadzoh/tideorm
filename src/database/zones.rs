//! The check that the server knows the time zones a statement names.

use std::collections::HashSet;
use std::sync::LazyLock;

use super::Database;
use crate::error::{Error, Result};
use crate::logging::EngineLog;

impl Database {
    /// Refuse to run `sql`, a statement TideORM rendered, when it names a time
    /// zone the server does not know and would answer with NULL dates rather
    /// than an error. A zone found known is remembered per pool.
    pub(crate) async fn ensure_zones_known(&self, sql: &str) -> Result<()> {
        const MAX_KNOWN_ZONES: usize = 1024;
        static KNOWN: LazyLock<parking_lot::Mutex<HashSet<(u64, String)>>> =
            LazyLock::new(Default::default);

        let connection = self.__get_connection()?;
        for (zone, probe) in connection.backend().dialect().zone_probes(sql) {
            let key = (connection.identity(), zone);
            if KNOWN.lock().contains(&key) {
                continue;
            }
            let rows = self
                .__raw_json_typed(&probe, Vec::new(), &|_| None, EngineLog::Off)
                .await?;
            let known = rows.first().and_then(|row| row.get("known"));
            if known.and_then(|known| known.as_i64()) != Some(1) {
                return Err(Error::query(format!(
                    "the server does not know the time zone '{}': check its spelling, load the server's time zone tables (mysql_tzinfo_to_sql), or give an offset such as '+03:00'",
                    key.1
                )));
            }
            let mut remembered = KNOWN.lock();
            // Pools come and go, and a zone checked again costs one small query.
            if remembered.len() >= MAX_KNOWN_ZONES {
                remembered.clear();
            }
            remembered.insert(key);
        }
        Ok(())
    }
}
