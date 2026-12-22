import threading

import pytest
from cache import TTLCache, memoize


class Clock:
    def __init__(self):
        self.t = 1000.0

    def __call__(self):
        return self.t

    def advance(self, dt):
        self.t += dt


@pytest.fixture
def clock():
    return Clock()


def test_basic_get_set(clock):
    c = TTLCache(3, clock=clock)
    c.set("a", 1)
    assert c.get("a") == 1
    assert c.get("missing") is None
    assert c.get("missing", 5) == 5
    assert c.stats() == {"hits": 1, "misses": 2, "evictions": 0, "expirations": 0}


def test_validation(clock):
    with pytest.raises(ValueError):
        TTLCache(-1, clock=clock)
    with pytest.raises(ValueError):
        TTLCache(2, ttl=0, clock=clock)
    with pytest.raises(ValueError):
        TTLCache(2, ttl=-5, clock=clock)
    c = TTLCache(2, clock=clock)
    with pytest.raises(ValueError):
        c.set("a", 1, ttl=0)


def test_maxsize_zero(clock):
    c = TTLCache(0, clock=clock)
    c.set("a", 1)
    assert len(c) == 0 and c.get("a") is None and "a" not in c


def test_lru_eviction_order(clock):
    c = TTLCache(2, clock=clock)
    c.set("a", 1)
    c.set("b", 2)
    c.get("a")  # a becomes MRU
    c.set("c", 3)  # evicts b
    assert "b" not in c and c.items() == [("a", 1), ("c", 3)]
    assert c.stats()["evictions"] == 1


def test_replace_updates_recency_and_value(clock):
    c = TTLCache(2, clock=clock)
    c.set("a", 1)
    c.set("b", 2)
    c.set("a", 10)  # replace: no eviction, a MRU
    assert c.stats()["evictions"] == 0
    c.set("c", 3)  # evicts b
    assert c.items() == [("a", 10), ("c", 3)]


def test_contains_and_items_do_not_touch_recency_or_stats(clock):
    c = TTLCache(2, clock=clock)
    c.set("a", 1)
    c.set("b", 2)
    assert "a" in c
    c.items()
    len(c)
    c.set("c", 3)  # a is still LRU -> evicted
    assert "a" not in c
    assert c.stats() == {"hits": 0, "misses": 0, "evictions": 1, "expirations": 0}


def test_expiry_boundary(clock):
    c = TTLCache(5, ttl=10, clock=clock)
    c.set("a", 1)
    clock.advance(9.999)
    assert c.get("a") == 1
    clock.advance(0.001)  # exactly t + ttl -> expired
    assert "a" not in c
    assert c.get("a") is None
    s = c.stats()
    assert s["hits"] == 1 and s["misses"] == 1 and s["expirations"] == 1


def test_expired_counted_once(clock):
    c = TTLCache(5, ttl=1, clock=clock)
    c.set("a", 1)
    clock.advance(2)
    assert c.get("a") is None
    assert c.get("a") is None
    assert c.stats()["expirations"] == 1
    assert c.stats()["misses"] == 2


def test_per_entry_ttl_and_none(clock):
    c = TTLCache(5, ttl=10, clock=clock)
    c.set("short", 1, ttl=1)
    c.set("forever", 2, ttl=None)
    c.set("default", 3)
    clock.advance(5)
    assert "short" not in c and "default" in c and "forever" in c
    clock.advance(1000)
    assert c.items() == [("forever", 2)]
    assert len(c) == 1


def test_replace_resets_lifetime(clock):
    c = TTLCache(5, ttl=10, clock=clock)
    c.set("a", 1)
    clock.advance(8)
    c.set("a", 2)
    clock.advance(8)
    assert c.get("a") == 2


def test_expired_purged_before_eviction(clock):
    c = TTLCache(2, ttl=10, clock=clock)
    c.set("old", 1, ttl=1)
    c.set("keep", 2)
    clock.advance(5)
    c.set("new", 3)  # old expired: purge it instead of evicting keep
    assert c.items() == [("keep", 2), ("new", 3)]
    assert c.stats()["evictions"] == 0 and c.stats()["expirations"] == 1


def test_len_ignores_expired_without_mutation(clock):
    c = TTLCache(3, ttl=5, clock=clock)
    c.set("a", 1)
    c.set("b", 2, ttl=100)
    clock.advance(6)
    assert len(c) == 1
    assert c.stats()["expirations"] == 0  # len must not purge/count


def test_delete(clock):
    c = TTLCache(3, ttl=5, clock=clock)
    c.set("a", 1)
    assert c.delete("a") is True
    assert c.delete("a") is False
    c.set("b", 2)
    clock.advance(10)
    assert c.delete("b") is False
    assert c.stats()["expirations"] == 1


def test_clear_keeps_stats(clock):
    c = TTLCache(3, clock=clock)
    c.set("a", 1)
    c.get("a")
    c.clear()
    assert len(c) == 0 and c.items() == []
    assert c.stats()["hits"] == 1


def test_none_values_are_hits(clock):
    c = TTLCache(3, clock=clock)
    c.set("a", None)
    assert c.get("a", "dflt") is None
    assert "a" in c
    assert c.stats()["hits"] == 1


def test_memoize_basic(clock):
    calls = []
    cache = TTLCache(10, clock=clock)

    @memoize(cache)
    def f(a, b=0):
        """doc"""
        calls.append((a, b))
        return a + b

    assert f(1, b=2) == 3 and f(1, b=2) == 3
    assert calls == [(1, 2)]
    assert f.__name__ == "f" and f.__doc__ == "doc" and f.cache is cache


def test_memoize_kwarg_order_and_none(clock):
    calls = []

    @memoize(TTLCache(10, clock=clock))
    def g(**kw):
        calls.append(kw)
        return None

    assert g(a=1, b=2) is None
    assert g(b=2, a=1) is None
    assert len(calls) == 1


def test_memoize_unhashable_bypasses(clock):
    calls = []

    @memoize(TTLCache(10, clock=clock))
    def h(x):
        calls.append(x)
        return len(x)

    assert h([1, 2]) == 2 and h([1, 2]) == 2
    assert len(calls) == 2


def test_memoize_respects_ttl(clock):
    calls = []

    @memoize(TTLCache(10, ttl=5, clock=clock))
    def k(x):
        calls.append(x)
        return x * 2

    k(1)
    clock.advance(6)
    k(1)
    assert calls == [1, 1]


def test_thread_safety():
    c = TTLCache(50, ttl=None)
    errors = []

    def worker(i):
        try:
            for j in range(2000):
                k = (i * 7 + j) % 80
                c.set(k, j)
                c.get(k)
                if j % 10 == 0:
                    c.delete((k + 1) % 80)
                len(c)
                c.items()
        except Exception as e:  # noqa: BLE001
            errors.append(e)

    threads = [threading.Thread(target=worker, args=(i,)) for i in range(8)]
    for t in threads:
        t.start()
    for t in threads:
        t.join()
    assert not errors
    assert len(c) <= 50
    assert len(c.items()) == len(c)
