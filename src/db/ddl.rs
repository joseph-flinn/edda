//! Migrations-table SQL templates — T202.
//!
//! One source for the schema of Tech Note 1, so the `*_init_migrator.sql` file written
//! by `edda init` and [`create_migrations_table`] produce the same table (Req 10, 11,
//! Design 1.d). Seed rows for brownfield import come from [`seed_rows_sql`] (A16).
//!
//! [`create_migrations_table`]: crate::db::Backend::create_migrations_table

use crate::db::MigrationRow;

/// A row to seed into the migrations table (A16).
pub type SeedRow = MigrationRow;

/// The columns edda writes. `applied_at` is left to its column default (A11).
const COLUMNS: &str = "name, is_transition, in_transition_state";

/// `CREATE TABLE IF NOT EXISTS` for the exact Tech Note 1 shape.
///
/// `table` is a `Config::migration_table` already matched by the T101 identifier
/// pattern (`[A-Za-z_][A-Za-z0-9_]*`), which excludes quotes, spaces and separators,
/// so embedding it cannot inject SQL. Nothing here re-validates it.
pub fn create_table_sql(table: &str) -> String {
    format!(
        "CREATE TABLE IF NOT EXISTS {table} (\n    \
         name TEXT UNIQUE PRIMARY KEY,\n    \
         is_transition BOOLEAN DEFAULT FALSE NOT NULL,\n    \
         in_transition_state BOOLEAN DEFAULT FALSE NOT NULL,\n    \
         applied_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP NOT NULL\n);\n"
    )
}

/// One `INSERT OR IGNORE` per row, in slice order, so re-running the file that carries
/// them is a no-op (A16) and `applied_at` still defaults to `CURRENT_TIMESTAMP` (A11).
///
/// `table` carries the same validated-name invariant as [`create_table_sql`]; only the
/// row values are escaped here.
pub fn seed_rows_sql(table: &str, rows: &[SeedRow]) -> String {
    rows.iter()
        .map(|row| {
            format!(
                "INSERT OR IGNORE INTO {table} ({COLUMNS}) VALUES ('{}', {}, {});\n",
                quote(&row.name),
                literal(row.is_transition),
                literal(row.in_transition_state),
            )
        })
        .collect()
}

/// Copies the migrations wrangler applied into the migrations table (A29). Wrangler
/// stores the file name with `.sql` and its original case (T700 §7), so names are only
/// lowercased (A6, A13). `applied_at` is not copied (A11).
///
/// Both tables carry the validated-name invariant of [`create_table_sql`].
pub fn import_wrangler_sql(table: &str, wrangler_table: &str) -> String {
    format!(
        "INSERT OR IGNORE INTO {table} ({COLUMNS})\n\
         SELECT lower(name), FALSE, FALSE\n\
         FROM {wrangler_table} WHERE lower(name) LIKE '%.sql';\n"
    )
}

/// `1` when the migrations table exists, `0` when it does not. Takes no bind
/// parameters: the name is embedded under the invariant documented on
/// [`create_table_sql`].
pub fn exists_sql(table: &str) -> String {
    format!("SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = '{table}';")
}

/// Every applied row, oldest name first. Takes no bind parameters.
pub fn select_applied_sql(table: &str) -> String {
    format!("SELECT {COLUMNS} FROM {table} ORDER BY name;")
}

/// Log a migration as applied; a name already present is ignored (Req 9).
///
/// Bind `?1` name, `?2` `is_transition`, `?3` `in_transition_state` — the parameter
/// order of [`Backend::insert_applied`].
///
/// [`Backend::insert_applied`]: crate::db::Backend::insert_applied
pub fn insert_applied_sql(table: &str) -> String {
    format!("INSERT OR IGNORE INTO {table} ({COLUMNS}) VALUES (?1, ?2, ?3);")
}

/// Flip `in_transition_state` on one row. Bind `?1` name, `?2` the new value; a name
/// with no row changes nothing.
pub fn update_in_transition_state_sql(table: &str) -> String {
    format!("UPDATE {table} SET in_transition_state = ?2 WHERE name = ?1;")
}

fn quote(value: &str) -> String {
    value.replace('\'', "''")
}

fn literal(flag: bool) -> &'static str {
    if flag { "TRUE" } else { "FALSE" }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::Connection;

    fn normalized(sql: &str) -> String {
        sql.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    fn count(conn: &Connection, sql: &str) -> i64 {
        conn.query_row(sql, [], |row| row.get(0)).unwrap()
    }

    fn applied(conn: &Connection) -> Vec<(String, bool, bool)> {
        let mut stmt = conn
            .prepare(&select_applied_sql("edda_migrations"))
            .unwrap();
        stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<rusqlite::Result<_>>()
            .unwrap()
    }

    #[test]
    fn import_wrangler_copies_lowercased_sql_names() {
        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(&create_table_sql("edda_migrations"))
            .unwrap();
        conn.execute_batch(
            "CREATE TABLE d1_migrations (id INTEGER PRIMARY KEY, name TEXT UNIQUE);
             INSERT INTO d1_migrations (name) VALUES ('0001_B.SQL'), ('0000_a.sql'), ('notes.txt');",
        )
        .unwrap();

        conn.execute_batch(&import_wrangler_sql("edda_migrations", "d1_migrations"))
            .unwrap();
        conn.execute_batch(&import_wrangler_sql("edda_migrations", "d1_migrations"))
            .unwrap();

        assert_eq!(
            applied(&conn),
            vec![
                ("0000_a.sql".to_string(), false, false),
                ("0001_b.sql".to_string(), false, false)
            ]
        );
    }

    #[test]
    fn create_table_sql_matches_spec() {
        let expected = "CREATE TABLE IF NOT EXISTS edda_migrations (
    name TEXT UNIQUE PRIMARY KEY,
    is_transition BOOLEAN DEFAULT FALSE NOT NULL,
    in_transition_state BOOLEAN DEFAULT FALSE NOT NULL,
    applied_at TIMESTAMP DEFAULT CURRENT_TIMESTAMP NOT NULL
);";

        let sql = create_table_sql("edda_migrations");

        assert_eq!(normalized(sql.trim_end()), normalized(expected));
        assert!(!sql.contains("INSERT"), "seed rows are not part of the DDL");
    }

    #[test]
    fn create_table_sql_honours_custom_table_name() {
        let sql = create_table_sql("my_mig_tbl");

        assert!(
            sql.contains("CREATE TABLE IF NOT EXISTS my_mig_tbl"),
            "{sql}"
        );
        assert!(!sql.contains("edda_migrations"), "{sql}");
    }

    #[test]
    fn seed_rows_escape_single_quotes() {
        let sql = seed_rows_sql("edda_migrations", &[SeedRow::new("a'b", false, false)]);

        assert_eq!(
            sql,
            "INSERT OR IGNORE INTO edda_migrations \
             (name, is_transition, in_transition_state) VALUES ('a''b', FALSE, FALSE);\n"
        );

        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(create_table_sql("edda_migrations").trim_end())
            .unwrap();
        conn.execute_batch(&sql).unwrap();

        let name: String = conn
            .query_row("SELECT name FROM edda_migrations", [], |row| row.get(0))
            .unwrap();
        assert_eq!(name, "a'b");
    }

    #[test]
    fn seed_rows_emit_one_statement_per_row() {
        let rows = [
            SeedRow::new("0001_a", false, false),
            SeedRow::new("0002_transition_0001_a", true, true),
            SeedRow::new("0003_b", false, false),
        ];

        let sql = seed_rows_sql("edda_migrations", &rows);
        let parts: Vec<&str> = sql.split(';').collect();

        assert_eq!(parts.len(), 4, "one trailing blank part per row: {parts:?}");
        assert!(parts[3].trim().is_empty(), "trailing: {:?}", parts[3]);
        for part in &parts[..3] {
            assert!(part.contains("INSERT OR IGNORE"), "{part}");
            assert!(
                part.contains("(name, is_transition, in_transition_state)"),
                "{part}"
            );
        }

        assert_eq!(seed_rows_sql("edda_migrations", &[]), "");
    }

    #[test]
    fn statements_are_valid_sql() {
        let conn = Connection::open_in_memory().unwrap();

        conn.execute_batch(&create_table_sql("edda_migrations"))
            .unwrap();
        conn.execute_batch(&create_table_sql("edda_migrations"))
            .unwrap();

        let seeds = seed_rows_sql(
            "edda_migrations",
            &[
                SeedRow::new("0001_a", false, false),
                SeedRow::new("0002_transition_0001_a", true, true),
            ],
        );
        conn.execute_batch(&seeds).unwrap();
        conn.execute_batch(&seeds).unwrap();

        assert_eq!(count(&conn, &exists_sql("edda_migrations")), 1);
        assert_eq!(count(&conn, &exists_sql("no_such_table")), 0);
        assert_eq!(
            applied(&conn),
            vec![
                ("0001_a".to_string(), false, false),
                ("0002_transition_0001_a".to_string(), true, true),
            ]
        );

        conn.execute(
            &insert_applied_sql("edda_migrations"),
            rusqlite::params!["0003_b", false, false],
        )
        .unwrap();
        conn.execute(
            &insert_applied_sql("edda_migrations"),
            rusqlite::params!["0003_b", true, true],
        )
        .unwrap();

        assert_eq!(
            conn.execute(
                &update_in_transition_state_sql("edda_migrations"),
                rusqlite::params!["0003_b", true]
            )
            .unwrap(),
            1
        );
        assert_eq!(
            conn.execute(
                &update_in_transition_state_sql("edda_migrations"),
                rusqlite::params!["missing", true]
            )
            .unwrap(),
            0
        );

        assert_eq!(
            applied(&conn),
            vec![
                ("0001_a".to_string(), false, false),
                ("0002_transition_0001_a".to_string(), true, true),
                ("0003_b".to_string(), false, true),
            ],
            "the duplicate insert kept the first row and the update set ?2 on ?1"
        );

        assert_eq!(
            count(
                &conn,
                "SELECT COUNT(*) FROM edda_migrations WHERE applied_at IS NULL"
            ),
            0,
            "applied_at is written by the column default only (A11)"
        );
    }

    #[test]
    fn helper_statements_use_the_custom_table_name() {
        let table = "my_mig_tbl";
        for sql in [
            exists_sql(table),
            select_applied_sql(table),
            insert_applied_sql(table),
            update_in_transition_state_sql(table),
        ] {
            assert!(sql.contains(table), "{sql}");
            assert!(!sql.contains("edda_migrations"), "{sql}");
        }

        let conn = Connection::open_in_memory().unwrap();
        conn.execute_batch(&create_table_sql(table)).unwrap();
        assert_eq!(count(&conn, &exists_sql(table)), 1);
        assert_eq!(count(&conn, &exists_sql("edda_migrations")), 0);
    }
}
