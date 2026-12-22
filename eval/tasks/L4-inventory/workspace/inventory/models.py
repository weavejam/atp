from dataclasses import dataclass


@dataclass
class Item:
    sku: str
    name: str
    quantity: int
    unit_price_cents: int

    def value_cents(self) -> int:
        return self.quantity * self.unit_price_cents
