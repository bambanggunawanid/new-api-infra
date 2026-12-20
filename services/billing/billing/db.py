"""SQLite storage: schema, migrations and the one-writer discipline.

Every thread opens its own connection (sqlite3 connections are not shared across threads).
All writes go through Database.tx(), which takes one process-wide lock and then
BEGIN IMMEDIATE, so two threads can never interleave read-modify-write sequences on an
order. Network calls are never made inside a transaction.
"""

import contextlib
import os
import sqlite3
import threading
import time

SCHEMA_VERSION = 1

MIGRATIONS = {
    1: [
        """CREATE TABLE IF NOT EXISTS meta (
            key TEXT PRIMARY KEY,
            value TEXT NOT NULL
        )""",
        """CREATE TABLE IF NOT EXISTS orders (
            id TEXT PRIMARY KEY,
            user_id INTEGER NOT NULL,
            username TEXT NOT NULL,
            provider TEXT NOT NULL,
            provider_mode TEXT NOT NULL,
            method TEXT NOT NULL,
            channel TEXT,
            amount_idr INTEGER NOT NULL CHECK (amount_idr > 0),
            rate INTEGER NOT NULL CHECK (rate > 0),
            units INTEGER NOT NULL CHECK (units > 0),
            status TEXT NOT NULL,
            provider_ref TEXT,
            checkout_url TEXT,
            signature_version INTEGER,
            provider_status TEXT,
            created_at INTEGER NOT NULL,
            updated_at INTEGER NOT NULL,
            expires_at INTEGER,
            paid_at INTEGER,
            credit_started_at INTEGER,
            credited_at INTEGER,
            credit_attempts INTEGER NOT NULL DEFAULT 0,
            next_credit_at INTEGER,
            credit_log_id INTEGER,
            credit_response TEXT,
            last_check_at INTEGER,
            check_count INTEGER NOT NULL DEFAULT 0,
            last_error TEXT,
            review_reason TEXT,
            review_checks INTEGER NOT NULL DEFAULT 0,
            alert TEXT,
            received TEXT,
            country TEXT,
            notice_version TEXT,
            notice_accepted_at INTEGER,
            reversed_units INTEGER,
            reversed_at INTEGER
        )""",
        "CREATE UNIQUE INDEX IF NOT EXISTS orders_provider_ref ON orders(provider, provider_ref) "
        "WHERE provider_ref IS NOT NULL",
        "CREATE UNIQUE INDEX IF NOT EXISTS orders_credit_log ON orders(credit_log_id) "
        "WHERE credit_log_id IS NOT NULL",
        "CREATE INDEX IF NOT EXISTS orders_user ON orders(user_id, created_at)",
        "CREATE INDEX IF NOT EXISTS orders_status ON orders(status, updated_at)",
        """CREATE TABLE IF NOT EXISTS order_events (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            order_id TEXT NOT NULL REFERENCES orders(id),
            at INTEGER NOT NULL,
            from_status TEXT,
            to_status TEXT,
            actor TEXT NOT NULL,
            note TEXT
        )""",
        "CREATE INDEX IF NOT EXISTS order_events_order ON order_events(order_id, id)",
        """CREATE TABLE IF NOT EXISTS provider_payloads (
            id INTEGER PRIMARY KEY AUTOINCREMENT,
            order_id TEXT NOT NULL,
            at INTEGER NOT NULL,
            kind TEXT NOT NULL,
            body TEXT NOT NULL
        )""",
        "CREATE INDEX IF NOT EXISTS provider_payloads_order ON provider_payloads(order_id, id)",
        """CREATE TABLE IF NOT EXISTS customer_contacts (
            user_id INTEGER PRIMARY KEY,
            email TEXT,
            phone TEXT,
            updated_at INTEGER NOT NULL
        )""",
    ],
}


class Database:
    def __init__(self, path: str):
        self.path = path
        self._write_lock = threading.Lock()
        self._local = threading.local()

    def connect(self) -> sqlite3.Connection:
        conn = sqlite3.connect(self.path, timeout=10, isolation_level=None, check_same_thread=True)
        conn.row_factory = sqlite3.Row
        conn.execute("PRAGMA busy_timeout = 10000")
        conn.execute("PRAGMA foreign_keys = ON")
        conn.execute("PRAGMA synchronous = FULL")
        return conn

    def conn(self) -> sqlite3.Connection:
        """The calling thread's connection, opened on first use."""
        c = getattr(self._local, "conn", None)
        if c is None:
            c = self.connect()
            self._local.conn = c
        return c

    def close_thread(self) -> None:
        c = getattr(self._local, "conn", None)
        if c is not None:
            with contextlib.suppress(sqlite3.Error):
                c.close()
            self._local.conn = None

    @contextlib.contextmanager
    def tx(self):
        conn = self.conn()
        with self._write_lock:
            conn.execute("BEGIN IMMEDIATE")
            try:
                yield conn
            except BaseException:
                with contextlib.suppress(sqlite3.Error):
                    conn.execute("ROLLBACK")
                raise
            else:
                conn.execute("COMMIT")

    def query(self, sql, params=()):
        return self.conn().execute(sql, params).fetchall()

    def one(self, sql, params=()):
        return self.conn().execute(sql, params).fetchone()

    def migrate(self) -> int:
        directory = os.path.dirname(os.path.abspath(self.path))
        if not os.path.isdir(directory):
            raise RuntimeError(f"database directory {directory} does not exist")
        conn = self.conn()
        mode = conn.execute("PRAGMA journal_mode = WAL").fetchone()[0]
        if str(mode).lower() != "wal":
            raise RuntimeError("SQLite refused WAL mode")
        with self.tx() as c:
            c.execute("CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)")
            row = c.execute("SELECT value FROM meta WHERE key = 'schema_version'").fetchone()
            current = int(row[0]) if row else 0
            if current > SCHEMA_VERSION:
                raise RuntimeError(f"database schema {current} is newer than this code ({SCHEMA_VERSION})")
            for version in range(current + 1, SCHEMA_VERSION + 1):
                for statement in MIGRATIONS[version]:
                    c.execute(statement)
                c.execute("INSERT INTO meta(key, value) VALUES('schema_version', ?) "
                          "ON CONFLICT(key) DO UPDATE SET value = excluded.value", (str(version),))
            c.execute("INSERT INTO meta(key, value) VALUES('migrated_at', ?) "
                      "ON CONFLICT(key) DO UPDATE SET value = excluded.value", (str(int(time.time())),))
        return SCHEMA_VERSION

    def ping(self) -> bool:
        try:
            conn = self.connect()
            try:
                conn.execute("SELECT 1 FROM orders LIMIT 1").fetchall()
            finally:
                conn.close()
            return True
        except sqlite3.Error:
            return False

    def get_meta(self, key, default=None):
        row = self.one("SELECT value FROM meta WHERE key = ?", (key,))
        return row[0] if row else default

    def set_meta(self, key, value) -> None:
        with self.tx() as c:
            c.execute("INSERT INTO meta(key, value) VALUES(?, ?) "
                      "ON CONFLICT(key) DO UPDATE SET value = excluded.value", (key, str(value)))
