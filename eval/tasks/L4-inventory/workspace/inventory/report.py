from .store import Store


def total_value_cents(store: Store) -> int:
    return sum(i.value_cents() for i in store.items())


def low_stock(store: Store, threshold: int) -> list[str]:
    return [i.sku for i in store.items() if i.quantity < threshold]


def format_report(store: Store) -> str:
    lines = [f"{'SKU':<10}{'NAME':<20}{'QTY':>6}{'VALUE':>12}"]
    for i in store.items():
        lines.append(f"{i.sku:<10}{i.name:<20}{i.quantity:>6}{i.value_cents() / 100:>12.2f}")
    lines.append(f"{'TOTAL':<36}{total_value_cents(store) / 100:>12.2f}")
    return "\n".join(lines)
