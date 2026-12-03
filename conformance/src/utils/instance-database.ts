import { DatabaseSync } from "node:sqlite";

const BUSY_WAIT_MS = 10_000;

/** Never for the run's shared server, whose rows other files hold. */
export function withInstanceDatabase<T>(
  sqlitePath: string,
  use: (db: DatabaseSync) => T,
): T {
  const db = new DatabaseSync(sqlitePath);
  try {
    db.exec(`PRAGMA busy_timeout = ${String(BUSY_WAIT_MS)}`);
    return use(db);
  } finally {
    db.close();
  }
}

export function storeSettingRow(
  sqlitePath: string,
  key: string,
  value: string | null,
): void {
  withInstanceDatabase(sqlitePath, (db) => {
    if (value === null) {
      db.prepare("DELETE FROM settings WHERE key = ?").run(key);
    } else {
      db.prepare(
        "INSERT INTO settings (key, value) VALUES (?, ?) " +
          "ON CONFLICT (key) DO UPDATE SET value = excluded.value",
      ).run(key, value);
    }
  });
}
