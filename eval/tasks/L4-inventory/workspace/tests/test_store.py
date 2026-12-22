import pytest
from inventory import InventoryError, Store, format_report, low_stock, total_value_cents


def make():
    s = Store()
    s.add("B-2", "Bolt", 10, 25)
    s.add("A-1", "Anchor", 2, 1999)
    return s


def test_add_get_and_order():
    s = make()
    assert [i.sku for i in s.items()] == ["A-1", "B-2"]
    assert s.get("B-2").name == "Bolt"


def test_adjust_and_errors():
    s = make()
    s.adjust("B-2", -4)
    assert s.get("B-2").quantity == 6
    with pytest.raises(InventoryError):
        s.adjust("B-2", -7)
    with pytest.raises(InventoryError):
        s.add("A-1", "dup", 1, 1)
    with pytest.raises(InventoryError):
        s.remove("nope")


def test_reports():
    s = make()
    assert total_value_cents(s) == 10 * 25 + 2 * 1999
    assert low_stock(s, 5) == ["A-1"]
    assert format_report(s).splitlines()[-1].endswith("42.48")
