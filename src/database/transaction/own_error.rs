//! Transactions whose code fails with an error type of its own.

use std::future::Future;

use crate::error::Error;
use crate::tide_warn;

use super::super::state::with_connection_override;
use super::super::{Database, TransactionOptions};
use super::{LEAKED_TRANSACTION_MESSAGE, Transaction, TransactionScope, transaction_error};

impl Database {
    /// [`Database::transaction`] for a closure that fails with an error type
    /// of its own, which comes back as it is once the transaction is rolled
    /// back.
    ///
    /// Name the error type first; TideORM's own failures, in the closure or
    /// in the commit, convert into it with `From`:
    ///
    /// ```
    /// use tideorm::prelude::*;
    /// # #[tideorm::model(table = "items")]
    /// # struct Item { #[tideorm(primary_key)] id: i64, stock: i64 }
    /// #[derive(Debug)]
    /// enum BuyError {
    ///     SoldOut,
    ///     Database(tideorm::Error),
    /// }
    ///
    /// impl From<tideorm::Error> for BuyError {
    ///     fn from(error: tideorm::Error) -> Self {
    ///         Self::Database(error)
    ///     }
    /// }
    ///
    /// async fn buy(db: &Database, id: i64) -> Result<Item, BuyError> {
    ///     db.try_transaction::<BuyError, _, _>(async |_tx| {
    ///         let mut item = Item::find_or_fail(id).await?;
    ///         if item.stock < 1 {
    ///             return Err(BuyError::SoldOut); // rolls back
    ///         }
    ///         item.stock -= 1;
    ///         Ok(item.update().await?)
    ///     })
    ///     .await
    /// }
    /// ```
    ///
    /// Should the transaction's handle also have leaked out of a closure that
    /// failed, the closure's error is the one returned and the leak is logged.
    pub async fn try_transaction<E, T, F>(&self, f: F) -> Result<T, E>
    where
        E: From<Error>,
        F: AsyncFnOnce(&Transaction) -> Result<T, E>,
    {
        let connection = self.__get_connection()?;
        let scope = TransactionScope::begin(&connection, TransactionOptions::default())
            .await
            .map_err(transaction_error)?;
        let tx = Transaction {
            connection: scope.connection(),
        };
        let outcome = with_connection_override(scope.connection(), f(&tx)).await;
        drop(tx);
        scope.end_with_own_error(outcome).await
    }

    /// [`Database::atomically`] for a future that fails with an error type of
    /// its own, as [`Database::try_transaction`] is for a closure:
    /// `db.try_atomically::<BuyError, _, _>(async { .. })`.
    pub async fn try_atomically<E, T, F>(&self, future: F) -> Result<T, E>
    where
        E: From<Error>,
        F: Future<Output = Result<T, E>>,
    {
        let connection = self.__get_connection()?;
        let scope = TransactionScope::begin(&connection, TransactionOptions::default())
            .await
            .map_err(transaction_error)?;
        let outcome = with_connection_override(scope.connection(), future).await;
        scope.end_with_own_error(outcome).await
    }
}

impl TransactionScope {
    /// [`end`](Self::end) an outcome that failed with the caller's own error
    /// type, returned as it is once the transaction is rolled back.
    async fn end_with_own_error<T, E: From<Error>>(self, outcome: Result<T, E>) -> Result<T, E> {
        let (outcome, own_error) = match outcome {
            Ok(value) => (Ok(value), None),
            Err(error) => (
                Err(Error::transaction("the transaction's own code failed")),
                Some(error),
            ),
        };
        self.end(outcome, transaction_error)
            .await
            .map_err(|error| match own_error {
                Some(own_error) => {
                    if error.to_string().contains(LEAKED_TRANSACTION_MESSAGE) {
                        tide_warn!("{error}");
                    }
                    own_error
                }
                None => error.into(),
            })
    }
}
