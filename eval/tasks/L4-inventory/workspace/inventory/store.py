from .models import Item


class InventoryError(Exception):
    pass


class Store:
    def __init__(self):
        self._items: dict[str, Item] = {}

    def add(self, sku: str, name: str, quantity: int, unit_price_cents: int) -> Item:
        if quantity < 0 or unit_price_cents < 0:
            raise InventoryError("quantity and price must be non-negative")
        if sku in self._items:
            raise InventoryError(f"duplicate sku {sku}")
        item = Item(sku, name, quantity, unit_price_cents)
        self._items[sku] = item
        return item

    def remove(self, sku: str) -> Item:
        if sku not in self._items:
            raise InventoryError(f"unknown sku {sku}")
        return self._items.pop(sku)

    def adjust(self, sku: str, delta: int) -> Item:
        item = self.get(sku)
        if item.quantity + delta < 0:
            raise InventoryError("insufficient stock")
        item.quantity += delta
        return item

    def get(self, sku: str) -> Item:
        try:
            return self._items[sku]
        except KeyError:
            raise InventoryError(f"unknown sku {sku}") from None

    def items(self) -> list[Item]:
        return sorted(self._items.values(), key=lambda i: i.sku)
