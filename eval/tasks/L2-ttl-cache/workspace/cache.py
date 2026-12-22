"""In-memory LRU cache with per-entry TTL. Implement everything marked TODO.

Specification
-------------
TTLCache(maxsize: int, ttl: float | None = None, clock=time.monotonic)
  * maxsize >= 0 (ValueError otherwise). maxsize == 0 stores nothing.
  * ttl: default lifetime in seconds for entries; None = never expire. ttl <= 0 is a ValueError.
  * clock: zero-arg callable returning seconds; tests inject a fake clock.

An entry set at time t with lifetime L is alive while clock() < t + L and expired once
clock() >= t + L.

Methods
  get(key, default=None)   -> value if alive (counts a hit and makes it most recently used),
                              otherwise default (counts a miss; if the key was present but
                              expired, it is removed and counts an expiration).
  set(key, value, ttl=...) -> insert or replace. Replacing resets the lifetime and makes the key
                              most recently used. `ttl` overrides the default for this entry
                              (None = never expires for this entry; omit to use the default;
                              <= 0 is a ValueError). If inserting a new key would exceed maxsize:
                              first remove all expired entries (each counts an expiration); if still
                              full, evict the least recently used entry (counts an eviction).
  delete(key)              -> True if an alive entry was removed, else False (removing an expired
                              entry counts an expiration and returns False).
  __contains__(key)        -> True if alive. Does NOT change recency or hit/miss counters.
  __len__()                -> number of alive entries (does not mutate anything).
  items()                  -> list of (key, value) for alive entries, least to most recently used.
                              Does not change recency or counters.
  clear()                  -> remove everything; counters are kept.
  stats()                  -> dict(hits=, misses=, evictions=, expirations=)

All methods must be safe to call from multiple threads concurrently.

memoize(cache) -> decorator caching a function's results in `cache`, keyed by its positional and
keyword arguments (keyword order must not matter: f(a=1, b=2) and f(b=2, a=1) share an entry).
Calls with unhashable arguments bypass the cache and just call the function.
The wrapper exposes `.cache` (the TTLCache) and keeps the wrapped function's __name__/__doc__.
A function returning None must still be cached.
"""
import time


class TTLCache:
    def __init__(self, maxsize, ttl=None, clock=time.monotonic):
        raise NotImplementedError  # TODO


def memoize(cache):
    raise NotImplementedError  # TODO
