"""Small in-memory sliding-window limits. Per process; a restart resets them, which is fine:
they exist to stop a script from hammering the providers through us, not as accounting."""

import threading
import time
from collections import deque


class Limiter:
    def __init__(self, limit: int, window: float):
        self.limit = limit
        self.window = window
        self._hits = {}
        self._lock = threading.Lock()
        self._last_sweep = time.monotonic()

    def allow(self, key) -> bool:
        now = time.monotonic()
        with self._lock:
            if now - self._last_sweep > self.window:
                self._sweep(now)
            q = self._hits.get(key)
            if q is None:
                q = self._hits[key] = deque()
            while q and q[0] <= now - self.window:
                q.popleft()
            if len(q) >= self.limit:
                return False
            q.append(now)
            return True

    def _sweep(self, now):
        cutoff = now - self.window
        self._hits = {k: q for k, q in self._hits.items() if q and q[-1] > cutoff}
        self._last_sweep = now
