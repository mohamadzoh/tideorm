use std::any::TypeId;
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, OnceLock};

use parking_lot::RwLock;

use crate::error::{Error, Result};
use crate::internal::Value;
use crate::orm::sql_builder::ValueKey;
use crate::orm::{EntityTrait, Iterable, ModelTrait};

use super::Model;

/// A baseline's model type and primary key. The key is shared by the row's
/// slots and their places in the eviction order, so storing one copies none.
type RowKey = (TypeId, Arc<[ValueKey]>);
/// The pool a baseline's row was read from: the same key in two databases is
/// two rows, and each keeps its own baseline.
type Origin = Option<u64>;
/// Whose baseline an entry is: the pool its row came from, and the task that
/// read or wrote it, `None` for the one every task shares.
type Slot = (Origin, Option<Task>);
/// Each field's value, in `field_names()` order, shared so a reader copies
/// no values.
type SnapshotValues = Arc<[Value]>;
/// One row's baselines, by slot. A row rarely has more than a task's and the
/// shared one, so a short list is searched instead of hashing into a map.
type Slots = Vec<(Slot, SnapshotEntry)>;

/// An async task. Two requests a server handles side by side run in two
/// tasks, so each compares its copy of a row with the one it read or wrote,
/// whatever the other writes meanwhile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Task {
    #[cfg(feature = "runtime-tokio")]
    Tokio(tokio::task::Id),
}

/// The task running this code; `None` outside one, such as in a `block_on`
/// body (`#[tokio::main]`, `#[tokio::test]`).
fn current_task() -> Option<Task> {
    #[cfg(feature = "runtime-tokio")]
    if let Some(id) = tokio::task::try_id() {
        return Some(Task::Tokio(id));
    }
    None
}

/// Upper bound on how many dirty-tracking baselines are kept in memory.
///
/// The baseline store is process-global, so leaving it unbounded means a
/// read-heavy service paging through a large table grows until it runs out of
/// memory. Once the bound is reached, the oldest remembered baselines are
/// evicted first; a model whose baseline was evicted stops reporting dirty
/// state instead of returning stale data. A row read in a task takes two
/// entries, the task's and the shared one, which share their values.
const DEFAULT_SNAPSHOT_CAPACITY: usize = 20_000;

struct SnapshotEntry {
    sequence: u64,
    /// `None` when the pool's baseline was forgotten while another pool
    /// still held a different one: a model does not say which pool it came
    /// from, so the other baseline must not become the key's.
    values: Option<SnapshotValues>,
}

/// Bounded, insertion-ordered store of dirty-tracking baselines.
///
/// `entries` holds each row's snapshots by model type, key and slot (pool and
/// task), so invalidating a model touches only its own rows, and `order` maps
/// insertion sequence to row and slot, one per snapshot, so eviction is
/// O(log n) instead of an O(n) scan. Every mutation keeps the two in sync, so
/// `order` can never accumulate stale keys.
struct SnapshotStore {
    entries: HashMap<TypeId, HashMap<Arc<[ValueKey]>, Slots>>,
    order: BTreeMap<u64, (RowKey, Slot)>,
    next_sequence: u64,
    capacity: usize,
}

impl SnapshotStore {
    fn new(capacity: usize) -> Self {
        Self {
            entries: HashMap::new(),
            order: BTreeMap::new(),
            next_sequence: 0,
            capacity: capacity.max(1),
        }
    }

    /// The baseline of `row` for `task`: the task's own, if it read or wrote
    /// the row, or else the shared one, and either only when it is the same
    /// in every pool the row was read from.
    ///
    /// A model does not record which database it came from, so where two
    /// databases gave the key different rows, or one pool's baseline of it
    /// was forgotten, no baseline is known for it: the scope a model is
    /// inspected in need not be the one it was loaded through, and guessing
    /// would report another row's values.
    fn get(&self, row: &RowKey, task: Option<Task>) -> Option<&SnapshotValues> {
        let slots = self.slots(row)?;
        let task = task.filter(|task| slots.iter().any(|((_, owner), _)| *owner == Some(*task)));
        Self::agreed(slots, task)
    }

    /// `owner`'s baseline among `slots`, when it is the same in every pool.
    fn agreed(slots: &Slots, owner: Option<Task>) -> Option<&SnapshotValues> {
        let mut baselines = slots
            .iter()
            .filter(|((_, slot_owner), _)| *slot_owner == owner)
            .map(|(_, entry)| entry.values.as_ref());
        let first = baselines.next()??;
        baselines.all(|other| other == Some(first)).then_some(first)
    }

    /// The baselines of `row`, by slot.
    fn slots(&self, (model, key): &RowKey) -> Option<&Slots> {
        self.entries.get(model)?.get(key)
    }

    /// One slot's baseline of `row`.
    fn entry(&self, row: &RowKey, slot: Slot) -> Option<&SnapshotEntry> {
        let slots = self.slots(row)?;
        slots
            .iter()
            .find_map(|(owner, entry)| (*owner == slot).then_some(entry))
    }

    /// Drop `row`'s emptied slots, and its model's rows once they are empty.
    fn remove_row(&mut self, (model, key): &RowKey) {
        if let Some(rows) = self.entries.get_mut(model) {
            rows.remove(key);
            if rows.is_empty() {
                self.entries.remove(model);
            }
        }
    }

    /// Store one slot's baseline of `row`. Returns the entry it replaces and
    /// the new one's sequence.
    fn insert(
        &mut self,
        row: RowKey,
        slot: Slot,
        values: Option<SnapshotValues>,
    ) -> (Option<SnapshotEntry>, u64) {
        let sequence = self.next_sequence;
        self.next_sequence = self.next_sequence.wrapping_add(1);
        (
            self.put(row, slot, SnapshotEntry { sequence, values }),
            sequence,
        )
    }

    /// Set one slot's baseline of `row` to `entry`, in place of the one it
    /// held, which it returns.
    fn put(&mut self, row: RowKey, slot: Slot, entry: SnapshotEntry) -> Option<SnapshotEntry> {
        let sequence = entry.sequence;
        let slots = self
            .entries
            .entry(row.0)
            .or_default()
            .entry(Arc::clone(&row.1))
            .or_insert_with(|| Vec::with_capacity(2));
        let previous = match slots.iter_mut().find(|(owner, _)| *owner == slot) {
            Some((_, current)) => Some(std::mem::replace(current, entry)),
            None => {
                slots.push((slot, entry));
                None
            }
        };
        if let Some(previous) = &previous {
            self.order.remove(&previous.sequence);
        }
        self.order.insert(sequence, (row, slot));

        while self.order.len() > self.capacity {
            let Some((_, (row, (_, task)))) = self.order.pop_first() else {
                break;
            };
            self.drop_row(&row, task);
        }
        previous
    }

    /// Drop `task`'s baselines of `row` with every pool's, and the shared
    /// ones with them, so neither another pool's baseline nor the shared one
    /// becomes what that task reads.
    fn drop_row(&mut self, row: &RowKey, task: Option<Task>) {
        let Some(slots) = self
            .entries
            .get_mut(&row.0)
            .and_then(|rows| rows.get_mut(&row.1))
        else {
            return;
        };
        slots.retain(|((_, owner), entry)| {
            let keep = owner.is_some() && *owner != task;
            if !keep {
                self.order.remove(&entry.sequence);
            }
            keep
        });
        if slots.is_empty() {
            self.remove_row(row);
        }
    }

    /// Remove one slot's baseline of `row`.
    fn take(&mut self, row: &RowKey, slot: Slot) -> Option<SnapshotEntry> {
        let slots = self.entries.get_mut(&row.0)?.get_mut(&row.1)?;
        let position = slots.iter().position(|(owner, _)| *owner == slot)?;
        let (_, entry) = slots.swap_remove(position);
        if slots.is_empty() {
            self.remove_row(row);
        }
        self.order.remove(&entry.sequence);
        Some(entry)
    }

    /// Set one slot's baseline of `row` to `values`, or forget it for `None`.
    /// Returns the entry it replaces, and the sequence of the entry left in
    /// its place, if any, for [`restore`](Self::restore).
    fn replace(
        &mut self,
        row: RowKey,
        slot: Slot,
        values: Option<SnapshotValues>,
    ) -> (Option<SnapshotEntry>, Option<u64>) {
        if values.is_some() {
            let (previous, sequence) = self.insert(row, slot, values);
            return (previous, Some(sequence));
        }
        let previous = self.take(&row, slot);
        // Forgotten while another pool still holds a different baseline of
        // the key for the same task: that baseline must not become the key's.
        let others_differ = previous.as_ref().is_some_and(|previous| {
            self.slots(&row).is_some_and(|others| {
                others
                    .iter()
                    .filter(|((_, owner), _)| *owner == slot.1)
                    .any(|(_, other)| previous.values.is_none() || other.values != previous.values)
            })
        });
        if !others_differ {
            return (previous, None);
        }
        let (_, sequence) = self.insert(row, slot, None);
        (previous, Some(sequence))
    }

    /// Undo a [`replace`](Self::replace) that left `standing` behind, by
    /// putting `previous` back, unless the slot's baseline of `row` changed
    /// again since: a transaction that rolls back undoes its own reads and
    /// writes, not a later one's.
    fn restore(
        &mut self,
        row: RowKey,
        slot: Slot,
        standing: Option<u64>,
        previous: Option<SnapshotEntry>,
    ) {
        if self.entry(&row, slot).map(|entry| entry.sequence) != standing {
            return;
        }
        match previous {
            Some(previous) => {
                self.put(row, slot, previous);
            }
            None => {
                self.take(&row, slot);
            }
        }
    }

    /// Drop every baseline. Sequences go on from where they were, so an
    /// undo step still pending cannot mistake a new baseline for its own.
    fn clear(&mut self) {
        self.entries.clear();
        self.order.clear();
    }
}

fn snapshot_store() -> &'static RwLock<SnapshotStore> {
    static STORE: OnceLock<RwLock<SnapshotStore>> = OnceLock::new();
    STORE.get_or_init(|| RwLock::new(SnapshotStore::new(DEFAULT_SNAPSHOT_CAPACITY)))
}

/// `model`'s row: its type and its key columns' values, integers by value
/// whatever their width. `None` for a model not saved yet.
fn row_key_for_model<M: Model>(model: &M) -> Option<RowKey> {
    if M::primary_key_is_new(&model.primary_key()) {
        return None;
    }
    Some((TypeId::of::<M>(), crate::internal::primary_key_of(model)))
}

/// What `read` takes from `model`'s baseline in the current task, read under
/// the store's lock; `None` when no baseline is known.
fn read_snapshot<M: Model, T>(model: &M, read: impl FnOnce(&SnapshotValues) -> T) -> Option<T> {
    let row = row_key_for_model(model)?;
    let store = snapshot_store().read();
    store.get(&row, current_task()).map(read)
}

/// Each field with the value its column holds. The generated entity's
/// columns follow `field_names()`, so no name is looked up.
fn field_values<M: Model>(model: &M) -> impl Iterator<Item = (&'static str, Value)> + '_ {
    M::field_names()
        .iter()
        .copied()
        .zip(<<M::Entity as EntityTrait>::Column as Iterable>::iter())
        .map(|(field, column)| (field, ModelTrait::get(model, column)))
}

fn capture_snapshot<M: Model>(model: &M) -> SnapshotValues {
    field_values(model).map(|(_, value)| value).collect()
}

/// Remember each of `models`' current persisted state as its dirty-tracking
/// baseline of the pool `origin` it was read from, all under one lock.
///
/// The baseline store is capacity-bounded; remembering past that point evicts
/// the oldest baselines rather than growing without limit.
pub(crate) fn remember_models_from<M: Model>(models: &[M], origin: Origin) {
    // A task's row takes two entries, its own and the shared one. Rows past
    // what the store holds would only evict this read's own baselines, so
    // only the last rows that fit get one, and the others lose theirs, which
    // this read made stale.
    let task = current_task();
    let fits = DEFAULT_SNAPSHOT_CAPACITY / if task.is_some() { 2 } else { 1 };
    let (unkept, kept) = models.split_at(models.len().saturating_sub(fits));
    // Read before the lock is taken, so no model is read under it.
    let unkept: Vec<_> = unkept.iter().filter_map(row_key_for_model).collect();
    if !unkept.is_empty() {
        let mut store = snapshot_store().write();
        for row in &unkept {
            store.drop_row(row, task);
        }
    }
    let baselines: Vec<_> = kept
        .iter()
        .filter_map(|model| Some((row_key_for_model(model)?, Some(capture_snapshot(model)))))
        .collect();
    set_baselines(baselines, origin);
}

/// Set the pool `origin`'s baseline of each row, or drop it for `None`, for
/// the current task and for the shared one, which a task that never read the
/// row falls back to.
///
/// A row read or written inside a transaction is only what the database
/// holds once it commits, so if it rolls back instead, the baselines this
/// replaced come back, unless the slot's baseline of the row changed again
/// in the meantime.
fn set_baselines(baselines: Vec<(RowKey, Option<SnapshotValues>)>, origin: Origin) {
    let own = current_task().map(|task| (origin, Some(task)));
    set_slots(baselines, own.into_iter().chain([(origin, None)]));
}

/// Set each of `slots`' baseline of each row, or drop it for `None`, with a
/// step that undoes it if the transaction rolls back.
fn set_slots(
    baselines: Vec<(RowKey, Option<SnapshotValues>)>,
    slots: impl Iterator<Item = Slot> + Clone,
) {
    if baselines.is_empty() {
        return;
    }
    // Outside a transaction nothing rolls back, so no undo step is kept.
    let in_transaction = crate::cache::in_transaction();
    let mut store = snapshot_store().write();
    let mut undo = Vec::new();
    for (row, values) in baselines {
        for slot in slots.clone() {
            let (previous, standing) = store.replace(row.clone(), slot, values.clone());
            if in_transaction {
                undo.push((row.clone(), slot, standing, previous));
            }
        }
    }
    drop(store);
    if undo.is_empty() {
        return;
    }
    crate::cache::undo_on_rollback(move || {
        let mut store = snapshot_store().write();
        for (row, slot, standing, previous) in undo.into_iter().rev() {
            store.restore(row, slot, standing, previous);
        }
    });
}

/// Forget one model's dirty-tracking baseline.
pub fn forget_model<M: Model>(model: &M) {
    forget_model_from(model, crate::database::scope_origin())
}

/// Forget `model`'s baseline as read from the pool `origin`.
pub(crate) fn forget_model_from<M: Model>(model: &M, origin: Origin) {
    if let Some(row) = row_key_for_model(model) {
        set_baselines(vec![(row, None)], origin);
    }
}

/// Make `model`'s next `update()` write its soft-delete stamp even when the
/// baseline already holds the same one: the row may have been deleted since
/// this copy was read. Its other columns keep their baseline.
pub(crate) fn forget_deleted_at<M: Model>(model: &M) {
    let Some(position) = super::meta::field_position::<M>(M::deleted_at_column()) else {
        return forget_model(model);
    };
    let Some(row) = row_key_for_model(model) else {
        return;
    };
    let slot = (crate::database::scope_origin(), current_task());
    let Some(baseline) = own_baseline(&row, slot) else {
        return;
    };
    let stamp = model.field_value(M::field_names()[position]);
    if stamp.as_ref() != baseline.get(position) {
        return;
    }
    let mut values = baseline.to_vec();
    // A stamp is never a `bool`, so this NULL differs from every one.
    values[position] = Value::Bool(None);
    set_slots(vec![(row, Some(values.into()))], std::iter::once(slot));
}

/// Forget every dirty-tracking baseline for one model type: the current
/// task's and the shared ones. Another task's stay, as that task's copies
/// were read before this write.
pub fn invalidate_model<M: Model>() {
    let model_type = TypeId::of::<M>();
    let task = current_task();
    let mut store = snapshot_store().write();
    let keys: Vec<_> = store
        .entries
        .get(&model_type)
        .into_iter()
        .flatten()
        .flat_map(|(key, baselines)| {
            baselines
                .iter()
                .map(|(slot, _)| *slot)
                .filter(|(_, owner)| owner.is_none() || *owner == task)
                .map(move |slot| ((model_type, Arc::clone(key)), slot))
        })
        .collect();
    let mut undo = Vec::with_capacity(keys.len());
    for (row, slot) in keys {
        let previous = store.take(&row, slot);
        let (_, standing) = store.insert(row.clone(), slot, None);
        undo.push((row, slot, standing, previous));
    }
    drop(store);
    let mut undo = InvalidatedBaselines(undo);
    crate::cache::undo_on_rollback(move || {
        let mut store = snapshot_store().write();
        for (row, slot, standing, previous) in undo.0.drain(..) {
            store.restore(row, slot, Some(standing), previous);
        }
    });
}

/// A committed invalidation forgets its tombstones. Until then they retain
/// mutation identities so rollback cannot overwrite a newer baseline.
struct InvalidatedBaselines(Vec<(RowKey, Slot, u64, Option<SnapshotEntry>)>);

impl Drop for InvalidatedBaselines {
    fn drop(&mut self) {
        if self.0.is_empty() {
            return;
        }
        let mut store = snapshot_store().write();
        for (row, slot, standing, _) in self.0.drain(..) {
            if store
                .entry(&row, slot)
                .is_some_and(|entry| entry.sequence == standing)
            {
                store.take(&row, slot);
            }
        }
    }
}

/// Clear every remembered dirty-tracking baseline.
pub fn clear_all() {
    snapshot_store().write().clear();
}

/// Fields whose current value differs from the remembered baseline.
///
/// `None` means there is no baseline to compare against — a new or
/// hand-built model, a model rebuilt from JSON, one whose baseline was
/// evicted from the bounded store, or one whose key two databases gave
/// different rows. `Some(fields)` means a baseline was
/// found, so an empty vector really does mean "nothing changed".
pub(crate) fn changed_fields<M: Model>(model: &M) -> Option<Vec<&'static str>> {
    // A shared handle, so the model's fields are not read under the lock.
    let snapshot = read_snapshot(model, Arc::clone)?;
    Some(
        changes(model, &snapshot)
            .filter_map(|(field, changed)| changed.then_some(field))
            .collect(),
    )
}

/// Whether `update()` writes each field, in `field_names()` order: those
/// that differ from the baseline the current task read from, or wrote to, the
/// database the update runs on, or `None`, meaning every field, when it has
/// none of its own there. Another task's baseline may predate a change this
/// task never saw, and another database's is another row: a field skipped
/// because of either would lose its write.
pub(crate) fn fields_to_update<M: Model>(model: &M) -> Option<Vec<bool>> {
    let row = row_key_for_model(model)?;
    let snapshot = own_baseline(&row, (crate::database::scope_origin(), current_task()))?;
    Some(
        changes(model, &snapshot)
            .map(|(_, changed)| changed)
            .collect(),
    )
}

/// The baseline `slot`'s task recorded of `row` in its pool, none if it was
/// forgotten.
fn own_baseline(row: &RowKey, slot: Slot) -> Option<SnapshotValues> {
    snapshot_store().read().entry(row, slot)?.values.clone()
}

/// Each field, and whether its value differs from `snapshot`'s.
fn changes<'a, M: Model>(
    model: &'a M,
    snapshot: &'a SnapshotValues,
) -> impl Iterator<Item = (&'static str, bool)> + 'a {
    field_values(model)
        .zip(snapshot.iter())
        .map(|((field, value), original)| (field, value != *original))
}

/// One field's remembered value.
///
/// The outer `Option` reports baseline presence exactly like [`changed_fields`]
/// does: `Ok(None)` means no baseline exists. The inner `Option` is the
/// remembered value itself, `None` for SQL NULL.
pub(crate) fn original_value<M: Model>(model: &M, field: &str) -> Result<Option<Option<Value>>> {
    let position = known_field::<M>(field)?;
    Ok(read_snapshot(model, |snapshot| {
        snapshot
            .get(position)
            .filter(|value| !crate::query::is_sql_null(value))
            .cloned()
    }))
}

/// Whether one field differs from the baseline: `Ok(None)` when no baseline
/// exists, as for [`changed_fields`].
pub(crate) fn is_field_dirty<M: Model>(model: &M, field: &str) -> Result<Option<bool>> {
    let position = known_field::<M>(field)?;
    // A shared handle, as in `changed_fields`: the baseline value is not copied.
    let Some(snapshot) = read_snapshot(model, Arc::clone) else {
        return Ok(None);
    };
    let current = model.field_value(M::field_names()[position]);
    Ok(Some(current.as_ref() != snapshot.get(position)))
}

/// Where the field `field` names sits in `field_names()` and so in a
/// baseline.
fn known_field<M: Model>(field: &str) -> Result<usize> {
    super::meta::field_position::<M>(field).ok_or_else(|| {
        Error::query(format!(
            "unknown field or column '{}' for model '{}'",
            field,
            M::table_name()
        ))
    })
}

#[cfg(test)]
#[path = "../../tests/unit/model_dirty_tracking_tests.rs"]
mod tests;
