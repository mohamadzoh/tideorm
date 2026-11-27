use std::fmt::{self, Write as _};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime};

/// Log level for query logging
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Default)]
pub enum LogLevel {
    /// No logging
    #[default]
    Off = 0,
    /// Only errors
    Error = 1,
    /// Errors and slow queries
    Warn = 2,
    /// Errors, slow queries, and a one-line summary of every other query
    Info = 3,
    /// All queries with timing
    Debug = 4,
    /// All queries with timing, row counts, and any parameters attached to the
    /// entry
    Trace = 5,
}

/// Reads a level as `TIDE_LOG_LEVEL` takes it, ignoring case: `off` (or
/// `none`), `error`, `warn` (or `warning`), `info`, `debug`, `trace` (or
/// `all`), or the level's number, `0` to `5`.
impl std::str::FromStr for LogLevel {
    type Err = crate::Error;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Ok(match s.to_ascii_lowercase().as_str() {
            "off" | "none" | "0" => Self::Off,
            "error" | "1" => Self::Error,
            "warn" | "warning" | "2" => Self::Warn,
            "info" | "3" => Self::Info,
            "debug" | "4" => Self::Debug,
            "trace" | "all" | "5" => Self::Trace,
            _ => {
                return Err(crate::Error::configuration(format!(
                    "unknown log level '{s}'; expected off, error, warn, info, debug or trace"
                )));
            }
        })
    }
}

impl LogLevel {
    /// Return the stable uppercase label used in logs.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Off => "OFF",
            Self::Error => "ERROR",
            Self::Warn => "WARN",
            Self::Info => "INFO",
            Self::Debug => "DEBUG",
            Self::Trace => "TRACE",
        }
    }
}

impl fmt::Display for LogLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// Query operation type
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueryOperation {
    /// SELECT query
    Select,
    /// INSERT query
    Insert,
    /// UPDATE query
    Update,
    /// DELETE query
    Delete,
    /// Transaction operation
    Transaction,
    /// Unknown operation
    Unknown,
}

impl QueryOperation {
    /// Classify a rendered SQL statement by its leading keyword.
    pub fn from_sql(sql: &str) -> Self {
        let mut words = crate::internal::sql_lexer::top_words(sql);
        let Some(first) = words.next() else {
            return Self::Unknown;
        };
        let operation = if first.eq_ignore_ascii_case("with") {
            words
                .find(|word| {
                    ["select", "insert", "update", "delete"]
                        .iter()
                        .any(|op| word.eq_ignore_ascii_case(op))
                })
                .unwrap_or("")
        } else {
            first
        };
        match operation.to_ascii_uppercase().as_str() {
            "SELECT" => Self::Select,
            "INSERT" => Self::Insert,
            "UPDATE" => Self::Update,
            "DELETE" => Self::Delete,
            "BEGIN" | "COMMIT" | "ROLLBACK" => Self::Transaction,
            _ => Self::Unknown,
        }
    }

    /// Return the display label for this operation.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Select => "SELECT",
            Self::Insert => "INSERT",
            Self::Update => "UPDATE",
            Self::Delete => "DELETE",
            Self::Transaction => "TRANSACTION",
            Self::Unknown => "UNKNOWN",
        }
    }
}

impl fmt::Display for QueryOperation {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.as_str())
    }
}

/// Query log entry
#[derive(Debug, Clone)]
pub struct QueryLogEntry {
    /// The SQL query string
    pub sql: String,
    /// Query parameters (if available)
    pub params: Vec<String>,
    /// Operation type
    pub operation: QueryOperation,
    /// Table name (if known)
    pub table: Option<String>,
    /// Execution duration
    pub duration: Option<Duration>,
    /// Number of rows affected/returned
    pub rows: Option<u64>,
    /// Whether the query was successful
    pub success: bool,
    /// Error message if failed
    pub error: Option<String>,
    /// Timestamp when query started
    pub timestamp: SystemTime,
}

impl QueryLogEntry {
    /// Start a log entry from raw SQL.
    pub fn new(sql: impl Into<String>) -> Self {
        let sql = sql.into();
        let operation = QueryOperation::from_sql(&sql);
        Self {
            sql,
            params: Vec::new(),
            operation,
            table: None,
            duration: None,
            rows: None,
            success: true,
            error: None,
            timestamp: SystemTime::now(),
        }
    }

    /// Attach rendered parameter values.
    pub fn with_params(mut self, params: Vec<String>) -> Self {
        self.params = params;
        self
    }

    /// Attach the table name when it is known.
    pub fn with_table(mut self, table: impl Into<String>) -> Self {
        self.table = Some(table.into());
        self
    }

    /// Attach the measured execution time.
    pub fn with_duration(mut self, duration: Duration) -> Self {
        self.duration = Some(duration);
        self
    }

    /// Attach affected or returned row count.
    pub fn with_rows(mut self, rows: u64) -> Self {
        self.rows = Some(rows);
        self
    }

    /// Mark the entry as failed and store the error message.
    pub fn with_error(mut self, error: impl Into<String>) -> Self {
        self.success = false;
        self.error = Some(error.into());
        self
    }

    /// True when the recorded duration meets the slow-query threshold; an
    /// entry without a duration never does.
    pub fn is_slow(&self, threshold: Duration) -> bool {
        self.duration.is_some_and(|duration| duration >= threshold)
    }

    /// Render the entry in the multiline console format used by trace logging.
    pub fn format_console(&self) -> String {
        let mut output = super::format::format_summary(self);

        let _ = write!(output, "\n  SQL: {}", self.sql);

        if !self.params.is_empty() {
            let _ = write!(output, "\n  Params: {:?}", self.params);
        }

        output
    }
}

/// Query timer for measuring execution time
pub struct QueryTimer {
    start: Instant,
    sql: String,
    table: Option<String>,
}

impl QueryTimer {
    /// Start timing one query.
    pub fn start(sql: impl Into<String>) -> Self {
        Self {
            start: Instant::now(),
            sql: sql.into(),
            table: None,
        }
    }

    /// Attach the table name to the finished entry.
    pub fn with_table(mut self, table: impl Into<String>) -> Self {
        self.table = Some(table.into());
        self
    }

    /// Stop timing and build a successful log entry.
    pub fn finish(self) -> QueryLogEntry {
        let duration = self.start.elapsed();
        let mut entry = QueryLogEntry::new(self.sql).with_duration(duration);
        if let Some(table) = self.table {
            entry = entry.with_table(table);
        }
        entry
    }

    /// Stop timing and attach row count to the resulting entry.
    pub fn finish_with_rows(self, rows: u64) -> QueryLogEntry {
        self.finish().with_rows(rows)
    }

    /// Stop timing and build a failed log entry.
    pub fn finish_with_error(self, error: impl Into<String>) -> QueryLogEntry {
        self.finish().with_error(error)
    }
}

/// Aggregate counters over recorded queries
///
/// [`QueryLogger::stats`](super::QueryLogger::stats) returns one, and so does
/// [`GlobalProfiler::stats`](crate::profiling::GlobalProfiler::stats); each
/// keeps its own counters and its own slow-query threshold.
#[derive(Debug, Clone, Copy)]
pub struct QueryStats {
    /// Number of recorded queries.
    pub total_queries: u64,
    /// Number of queries at or above the slow threshold.
    pub slow_queries: u64,
    /// Sum of recorded query time in nanoseconds.
    pub total_time_ns: u64,
    /// Slow-query threshold in milliseconds.
    pub slow_threshold: Duration,
}

impl QueryStats {
    /// Convert the accumulated nanoseconds into a `Duration`.
    pub fn total_time(&self) -> Duration {
        Duration::from_nanos(self.total_time_ns)
    }

    /// Average duration per recorded query, or zero when nothing ran.
    pub fn avg_query_time(&self) -> Duration {
        self.total_time_ns
            .checked_div(self.total_queries)
            .map_or(Duration::ZERO, Duration::from_nanos)
    }

    /// Percentage of recorded queries that crossed the slow-query threshold.
    pub fn slow_percentage(&self) -> f64 {
        if self.total_queries == 0 {
            0.0
        } else {
            (self.slow_queries as f64 / self.total_queries as f64) * 100.0
        }
    }
}

/// Query counters kept with atomics against a slow-query threshold; the
/// logger and the global profiler keep one each.
#[derive(Debug)]
pub(crate) struct StatsCounters {
    total_queries: AtomicU64,
    slow_queries: AtomicU64,
    total_time_ns: AtomicU64,
    /// The slow-query threshold in nanoseconds.
    slow_threshold_ns: AtomicU64,
}

impl StatsCounters {
    pub(crate) fn new(slow_threshold: Duration) -> Self {
        let counters = Self {
            total_queries: AtomicU64::new(0),
            slow_queries: AtomicU64::new(0),
            total_time_ns: AtomicU64::new(0),
            slow_threshold_ns: AtomicU64::new(0),
        };
        counters.set_slow_threshold(slow_threshold);
        counters
    }

    /// Count one query, and its time when it has one. Returns whether it
    /// reached the threshold, which a query without a duration never does.
    pub(crate) fn record(&self, duration: Option<Duration>) -> bool {
        self.total_queries.fetch_add(1, Ordering::SeqCst);
        let Some(duration) = duration else {
            return false;
        };
        self.total_time_ns
            .fetch_add(duration.as_nanos() as u64, Ordering::SeqCst);
        let slow = duration >= self.slow_threshold();
        if slow {
            self.slow_queries.fetch_add(1, Ordering::SeqCst);
        }
        slow
    }

    pub(crate) fn slow_threshold(&self) -> Duration {
        Duration::from_nanos(self.slow_threshold_ns.load(Ordering::SeqCst))
    }

    pub(crate) fn set_slow_threshold(&self, threshold: Duration) {
        let nanos = u64::try_from(threshold.as_nanos()).unwrap_or(u64::MAX);
        self.slow_threshold_ns.store(nanos, Ordering::SeqCst);
    }

    pub(crate) fn snapshot(&self) -> QueryStats {
        QueryStats {
            total_queries: self.total_queries.load(Ordering::SeqCst),
            slow_queries: self.slow_queries.load(Ordering::SeqCst),
            total_time_ns: self.total_time_ns.load(Ordering::SeqCst),
            slow_threshold: self.slow_threshold(),
        }
    }

    /// Zero the counters, keeping the threshold.
    pub(crate) fn reset(&self) {
        self.total_queries.store(0, Ordering::SeqCst);
        self.slow_queries.store(0, Ordering::SeqCst);
        self.total_time_ns.store(0, Ordering::SeqCst);
    }
}

impl fmt::Display for QueryStats {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let millis = |duration: Duration| duration.as_secs_f64() * 1000.0;

        writeln!(f, "═══════════════════════════════════════════════════")?;
        writeln!(f, "TIDEORM QUERY STATISTICS")?;
        writeln!(f, "═══════════════════════════════════════════════════")?;
        writeln!(f, "Total Queries:     {}", self.total_queries)?;
        writeln!(
            f,
            "Slow Queries:      {} ({:.1}%)",
            self.slow_queries,
            self.slow_percentage()
        )?;
        writeln!(f, "Total Time:        {:.2}ms", millis(self.total_time()))?;
        writeln!(
            f,
            "Avg Query Time:    {:.2}ms",
            millis(self.avg_query_time())
        )?;
        writeln!(f, "Slow Threshold:    {:?}", self.slow_threshold)?;
        write!(f, "═══════════════════════════════════════════════════")
    }
}
