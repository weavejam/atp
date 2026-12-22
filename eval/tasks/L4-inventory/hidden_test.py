import json

import pytest
from inventory import InventoryError, Store, format_report, low_stock, total_value_cents


def make():
    s = Store()
    s.add("B-2", "Bolt", 10, 25)
    s.add("A-1", "Anchor", 2, 1999)
    return s


# ---- existing behavior
def test_existing_behavior():
    s = make()
    assert [i.sku for i in s.items()] == ["A-1", "B-2"]
    assert total_value_cents(s) == 4248
    assert low_stock(s, 5) == ["A-1"]
    assert format_report(s).splitlines()[-1].endswith("42.48")
    with pytest.raises(InventoryError):
        s.add("C", "neg", -1, 5)
    with pytest.raises(InventoryError):
        s.adjust("B-2", -11)
    with pytest.raises(InventoryError):
        s.get("zzz")


# ---- case-insensitive SKUs
def test_case_insensitive_lookup():
    s = make()
    assert s.get("a-1").name == "Anchor"
    assert s.get("a-1").sku == "A-1"
    s.adjust("b-2", 5)
    assert s.get("B-2").quantity == 15
    with pytest.raises(InventoryError):
        s.add("a-1", "Dup", 1, 1)
    assert s.remove("a-1").sku == "A-1"
    assert [i.sku for i in s.items()] == ["B-2"]


def test_original_spelling_kept_and_report_totals():
    s = Store()
    s.add("abc", "x", 1, 100)
    s.add("XyZ", "y", 2, 100)
    with pytest.raises(InventoryError):
        s.add("ABC", "dupe", 5, 999)
    assert sorted(i.sku for i in s.items()) == ["XyZ", "abc"]
    assert total_value_cents(s) == 300


# ---- undo / redo
def test_undo_redo_add():
    s = Store()
    s.add("A", "a", 1, 1)
    assert s.can_undo() and not s.can_redo()
    s.undo()
    assert s.items() == [] and s.can_redo() and not s.can_undo()
    s.redo()
    assert [i.sku for i in s.items()] == ["A"]


def test_undo_remove_restores_exactly():
    s = Store()
    s.add("Ab-9", "Wïdget", 7, 1234)
    s.remove("ab-9")
    s.undo()
    it = s.get("AB-9")
    assert (it.sku, it.name, it.quantity, it.unit_price_cents) == ("Ab-9", "Wïdget", 7, 1234)


def test_undo_adjust_sequence():
    s = make()
    s.adjust("B-2", 5)
    s.adjust("b-2", -3)
    s.undo()
    assert s.get("B-2").quantity == 15
    s.undo()
    assert s.get("B-2").quantity == 10
    s.redo()
    s.redo()
    assert s.get("B-2").quantity == 12
    with pytest.raises(InventoryError):
        s.redo()


def test_new_operation_clears_redo():
    s = Store()
    s.add("A", "a", 1, 1)
    s.undo()
    s.add("B", "b", 1, 1)
    assert not s.can_redo()
    with pytest.raises(InventoryError):
        s.redo()


def test_failed_operations_not_recorded():
    s = Store()
    s.add("A", "a", 1, 1)
    with pytest.raises(InventoryError):
        s.adjust("A", -5)
    with pytest.raises(InventoryError):
        s.add("a", "dup", 1, 1)
    with pytest.raises(InventoryError):
        s.remove("nope")
    s.undo()  # undoes the add
    assert s.items() == []
    with pytest.raises(InventoryError):
        s.undo()


def test_undo_empty_raises():
    s = Store()
    with pytest.raises(InventoryError):
        s.undo()
    with pytest.raises(InventoryError):
        s.redo()


def test_long_history():
    s = Store()
    s.add("A", "a", 0, 1)
    for _ in range(500):
        s.adjust("A", 1)
    for _ in range(500):
        s.undo()
    assert s.get("A").quantity == 0
    s.undo()
    assert s.items() == []


def test_undo_does_not_alias_returned_items():
    s = Store()
    s.add("A", "a", 5, 1)
    s.adjust("A", 3)
    s.undo()
    assert s.get("A").quantity == 5
    s.redo()
    assert s.get("A").quantity == 8


# ---- persistence
def test_save_load_roundtrip(tmp_path):
    s = make()
    s.add("ü-1", "Ünïcode ✓", 3, 0)
    p = tmp_path / "inv.json"
    s.save(p)
    json.loads(p.read_text(encoding="utf-8"))  # valid UTF-8 JSON
    t = Store.load(p)
    assert [(i.sku, i.name, i.quantity, i.unit_price_cents) for i in t.items()] == [
        (i.sku, i.name, i.quantity, i.unit_price_cents) for i in s.items()
    ]
    assert not t.can_undo() and not t.can_redo()
    assert t.get("Ü-1").name == "Ünïcode ✓"


def test_save_accepts_str_path(tmp_path):
    s = make()
    p = str(tmp_path / "x.json")
    s.save(p)
    assert len(Store.load(p).items()) == 2


def test_load_errors(tmp_path):
    with pytest.raises(InventoryError):
        Store.load(tmp_path / "missing.json")
    bad = tmp_path / "bad.json"
    bad.write_text("{not json", encoding="utf-8")
    with pytest.raises(InventoryError):
        Store.load(bad)
    good = tmp_path / "good.json"
    make().save(good)
    data = json.loads(good.read_text(encoding="utf-8"))

    def mutate_and_expect_error(fn):
        d = json.loads(json.dumps(data))
        fn(d)
        p = tmp_path / "m.json"
        p.write_text(json.dumps(d), encoding="utf-8")
        with pytest.raises(InventoryError):
            Store.load(p)

    def first_item(d):
        return (d["items"] if isinstance(d, dict) and "items" in d else d)[0]

    mutate_and_expect_error(lambda d: first_item(d).__setitem__("quantity", -1))
    mutate_and_expect_error(lambda d: first_item(d).__setitem__("unit_price_cents", -3))

    def dup(d):
        items = d["items"] if isinstance(d, dict) and "items" in d else d
        clone = dict(items[0])
        clone["sku"] = clone["sku"].lower() if clone["sku"] != clone["sku"].lower() else clone["sku"].upper()
        items.append(clone)

    mutate_and_expect_error(dup)
