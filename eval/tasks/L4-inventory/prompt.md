This is our small inventory package (`inventory/`, tests in `tests/`). Make these changes:

1. **Case-insensitive SKUs (bug).** Users type SKUs in any case. `"a-1"` and `"A-1"` must refer to the same item everywhere (`add` duplicate check, `get`, `remove`, `adjust`). An item keeps the SKU spelling it was first added with (that is what `Item.sku`, `items()`, reports and saved files show).

2. **Undo / redo** on `Store`: `undo()` reverts the most recent successful `add`, `remove` or `adjust`; `redo()` re-applies the most recently undone one. A new successful operation clears the redo history. `undo()`/`redo()` with nothing to undo/redo raise `InventoryError`. Failed operations (those that raise) are not recorded. `can_undo()` / `can_redo()` return booleans. Undoing a `remove` restores the item exactly (same SKU spelling, name, quantity, price). History is unlimited.

3. **Persistence:** `Store.save(path)` writes the current items as UTF-8 JSON in the form `{"items": [{"sku": ..., "name": ..., "quantity": ..., "unit_price_cents": ...}, ...]}`, and the classmethod `Store.load(path)` returns a new `Store` with those items (empty undo/redo history). Round-tripping must preserve every field exactly, including non-ASCII names. `load` raises `InventoryError` for a missing file, invalid JSON, or data that would violate the store's rules (negative quantity or price, duplicate SKUs, case-insensitively).

Keep the existing public API and behavior working (the existing tests must still pass), and keep the code clean. Add tests for the new behavior.
