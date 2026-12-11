//! Reading one table or view: its columns, a filter over them, how many rows
//! match, and a page of those rows.
//!
//! The grid (`get_table_data`, `get_filtered_table_data`, `get_view_data`) and
//! the export stream (`stream.rs`) all go through here, so a filter selects
//! the same rows in both, and there is one place that splices identifiers into
//! SQL. Names are never validated against a character list: they are always
//! quoted with `crate::sql`, which is what makes a table called
//! `order items-2024` or `Weird"Name` safe to read.

use std::collections::HashMap;

use sqlx::{AssertSqlSafe, Row};

use super::{PostgresDriver, decode, pg_cast_target};
use crate::sql::{qualified, quote_ident};
use crate::types::{ColumnFilter, ColumnInfo, ColumnReference, FilterOperator, PaginatedTableData};

/// Whether a relation is a table, which has a row estimate in `pg_class`, or
/// a view, which has none and must always be counted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum RelationKind {
    Table,
    View,
}

/// Below this estimated size an exact `COUNT(*)` is cheap, so it is used
/// instead of the estimate. That keeps small tables exact — including ones
/// autovacuum has never analyzed, whose estimate is `-1` and used to show as
/// "0 rows" with paging disabled — and saves the estimate for tables where
/// counting would mean a long sequential scan.
const EXACT_COUNT_BELOW: i64 = 100_000;

/// Column metadata for one table or view, fetched once per read.
pub(super) struct RelationColumns {
    /// In `ordinal_position` order, which is also the row decode order.
    pub(super) columns: Vec<ColumnInfo>,
    /// column name → `udt_name` uppercased, for picking a cast.
    type_map: HashMap<String, String>,
    /// column name → (`udt_name` in its original case, `udt_schema`). Type
    /// names are case-sensitive in `pg_type`, so casts to user-defined types
    /// need the original spelling, schema-qualified in case the type's schema
    /// is not on the search path.
    udt_map: HashMap<String, (String, String)>,
}

/// A parameterized `WHERE` clause and the values to bind to it, in order.
pub(super) struct RowFilter {
    /// Empty when no filter produced a condition; otherwise starts with
    /// `" WHERE "`.
    pub(super) where_sql: String,
    pub(super) binds: Vec<String>,
}

impl RowFilter {
    pub(super) fn is_empty(&self) -> bool {
        self.where_sql.is_empty()
    }

    /// `query` with every filter value bound, in order.
    fn bind_to<'q>(
        &'q self,
        mut query: sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments>,
    ) -> sqlx::query::Query<'q, sqlx::Postgres, sqlx::postgres::PgArguments> {
        for value in &self.binds {
            query = query.bind(value);
        }
        query
    }
}

/// Turn the grid's column filters into a parameterized `WHERE` clause.
///
/// Filters on columns the relation doesn't have are skipped. Pattern filters
/// compare the column as text; comparisons cast the *parameter* to the
/// column's type instead, so an index on the column stays usable.
pub(super) fn build_filter(filters: &[ColumnFilter], relation: &RelationColumns) -> RowFilter {
    let mut clauses: Vec<String> = Vec::new();
    let mut binds: Vec<String> = Vec::new();

    for filter in filters {
        let Some(col_type) = relation.type_map.get(&filter.column) else {
            continue;
        };
        let col = quote_ident(&filter.column);
        let next_param = binds.len() + 1;

        let pattern = |value: &str| match filter.operator {
            FilterOperator::Contains => Some(format!("%{value}%")),
            FilterOperator::StartsWith => Some(format!("{value}%")),
            FilterOperator::EndsWith => Some(format!("%{value}")),
            _ => None,
        };
        let comparison = match filter.operator {
            FilterOperator::Equals => Some("="),
            FilterOperator::NotEquals => Some("!="),
            FilterOperator::GreaterThan => Some(">"),
            FilterOperator::LessThan => Some("<"),
            FilterOperator::GreaterThanOrEqual => Some(">="),
            FilterOperator::LessThanOrEqual => Some("<="),
            _ => None,
        };

        match (&filter.operator, filter.value.as_deref()) {
            (FilterOperator::IsNull, _) => clauses.push(format!("{col} IS NULL")),
            (FilterOperator::IsNotNull, _) => clauses.push(format!("{col} IS NOT NULL")),
            (_, Some(value)) => {
                if let Some(pattern) = pattern(value) {
                    // A pattern match can't use a B-tree index anyway, and the
                    // user asked for string matching, so compare as text.
                    clauses.push(format!("{col}::text ILIKE ${next_param}"));
                    binds.push(pattern);
                } else if let Some(op) = comparison {
                    let is_text = matches!(
                        col_type.as_str(),
                        "TEXT" | "VARCHAR" | "CHAR" | "BPCHAR" | "NAME" | "CITEXT"
                    );
                    if is_text {
                        clauses.push(format!("{col} {op} ${next_param}"));
                    } else {
                        let (udt_name, udt_schema) = relation
                            .udt_map
                            .get(&filter.column)
                            .map(|(n, s)| (n.as_str(), s.as_str()))
                            .unwrap_or((col_type.as_str(), "pg_catalog"));
                        let cast = pg_cast_target(col_type, udt_name, udt_schema);
                        clauses.push(format!("{col} {op} ${next_param}::{cast}"));
                    }
                    binds.push(value.to_string());
                }
            }
            // A value-taking operator with no value yet: the user is still
            // typing, so it filters nothing.
            (_, None) => {}
        }
    }

    RowFilter {
        where_sql: if clauses.is_empty() {
            String::new()
        } else {
            format!(" WHERE {}", clauses.join(" AND "))
        },
        binds,
    }
}

impl PostgresDriver {
    /// Column metadata for `schema.name`, in ordinal order.
    pub(super) async fn relation_columns(
        &self,
        schema: &str,
        name: &str,
    ) -> Result<RelationColumns, String> {
        let rows = sqlx::query(
            r#"
            SELECT column_name, udt_name, udt_schema, ordinal_position
            FROM information_schema.columns
            WHERE table_schema = $1 AND table_name = $2
            ORDER BY ordinal_position
            "#,
        )
        .bind(schema)
        .bind(name)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| e.to_string())?;

        let mut columns = Vec::with_capacity(rows.len());
        let mut type_map = HashMap::with_capacity(rows.len());
        let mut udt_map = HashMap::with_capacity(rows.len());
        for row in &rows {
            let name: String = row.get("column_name");
            let udt_name: String = row.get("udt_name");
            let udt_schema: String = row.get("udt_schema");
            let ordinal: i32 = row.get("ordinal_position");

            type_map.insert(name.clone(), udt_name.to_uppercase());
            columns.push(ColumnInfo {
                name: name.clone(),
                data_type: udt_name.to_uppercase(),
                ordinal_position: Some(ordinal),
                references: None,
            });
            udt_map.insert(name, (udt_name, udt_schema));
        }

        Ok(RelationColumns {
            columns,
            type_map,
            udt_map,
        })
    }

    /// How many rows of `schema.name` match `filter`.
    ///
    /// An unfiltered table larger than [`EXACT_COUNT_BELOW`] gets the planner's
    /// estimate from `pg_class.reltuples`; everything else is counted exactly.
    /// `None` when the count itself fails, which a complex view can do even
    /// though selecting from it works.
    pub(super) async fn count_rows(
        &self,
        schema: &str,
        name: &str,
        kind: RelationKind,
        filter: &RowFilter,
    ) -> Option<i64> {
        if kind == RelationKind::Table && filter.is_empty() {
            let estimate: Option<i64> = sqlx::query_scalar(
                r#"
                SELECT c.reltuples::bigint
                FROM pg_class c
                JOIN pg_namespace n ON n.oid = c.relnamespace
                WHERE c.relname = $1 AND n.nspname = $2
                "#,
            )
            .bind(name)
            .bind(schema)
            .fetch_optional(&self.pool)
            .await
            .ok()
            .flatten();

            if let Some(estimate) = estimate.filter(|&e| e >= EXACT_COUNT_BELOW) {
                return Some(estimate);
            }
        }

        let sql = format!(
            "SELECT COUNT(*) FROM {}{}",
            qualified(schema, name),
            filter.where_sql
        );
        // Identifiers quoted, filter values bound — see `build_filter`.
        filter
            .bind_to(sqlx::query(AssertSqlSafe(sql)))
            .fetch_one(&self.pool)
            .await
            .ok()
            .and_then(|row| row.try_get::<i64, _>(0).ok())
    }

    /// Column name → the column its foreign key points at, for every column
    /// of `schema.name` that is the whole of a foreign key.
    ///
    /// Multi-column foreign keys are left out: following one needs every
    /// column's value, which a click on a single cell doesn't have. If a
    /// column carries more than one single-column foreign key, the first by
    /// constraint name wins. Read from `pg_catalog` rather than
    /// `information_schema`, whose constraint views join on names that are
    /// only unique per table and multiply out multi-column keys.
    pub(super) async fn column_references(
        &self,
        schema: &str,
        name: &str,
    ) -> Result<HashMap<String, ColumnReference>, String> {
        let rows = sqlx::query(
            r#"
            SELECT DISTINCT ON (a.attname)
                a.attname::text  AS column_name,
                rn.nspname::text AS ref_schema,
                rc.relname::text AS ref_table,
                ra.attname::text AS ref_column
            FROM pg_constraint con
            JOIN pg_class c      ON c.oid = con.conrelid
            JOIN pg_namespace n  ON n.oid = c.relnamespace
            JOIN pg_attribute a  ON a.attrelid = con.conrelid AND a.attnum = con.conkey[1]
            JOIN pg_class rc     ON rc.oid = con.confrelid
            JOIN pg_namespace rn ON rn.oid = rc.relnamespace
            JOIN pg_attribute ra ON ra.attrelid = con.confrelid AND ra.attnum = con.confkey[1]
            WHERE con.contype = 'f'
              AND cardinality(con.conkey) = 1
              AND n.nspname = $1
              AND c.relname = $2
            ORDER BY a.attname, con.conname
            "#,
        )
        .bind(schema)
        .bind(name)
        .fetch_all(&self.pool)
        .await
        .map_err(|e| e.to_string())?;

        Ok(rows
            .iter()
            .map(|row| {
                (
                    row.get::<String, _>("column_name"),
                    ColumnReference {
                        schema: row.get("ref_schema"),
                        table: row.get("ref_table"),
                        column: row.get("ref_column"),
                    },
                )
            })
            .collect())
    }

    /// One page of `schema.name`, filtered. `total_count` is `-1` when the
    /// rows couldn't be counted.
    pub(super) async fn read_page(
        &self,
        schema: &str,
        name: &str,
        kind: RelationKind,
        filters: &[ColumnFilter],
        limit: i64,
        offset: i64,
    ) -> Result<PaginatedTableData, String> {
        let relation = self.relation_columns(schema, name).await?;
        let filter = build_filter(filters, &relation);
        let total_count = self
            .count_rows(schema, name, kind, &filter)
            .await
            .unwrap_or(-1);

        // Identifiers quoted, filter values bound; limit and offset are i64.
        let sql = format!(
            "SELECT * FROM {}{} LIMIT {} OFFSET {}",
            qualified(schema, name),
            filter.where_sql,
            limit,
            offset
        );
        let rows = filter
            .bind_to(sqlx::query(AssertSqlSafe(sql)))
            .fetch_all(&self.pool)
            .await
            .map_err(|e| e.to_string())?;

        let mut columns = relation.columns;
        if kind == RelationKind::Table {
            // Only a convenience for the grid: a failure here must not cost
            // the user the page.
            match self.column_references(schema, name).await {
                Ok(mut references) => {
                    for column in &mut columns {
                        column.references = references.remove(&column.name);
                    }
                }
                Err(e) => eprintln!("could not read foreign keys of {schema}.{name}: {e}"),
            }
        }

        let (rows, columns) = decode::decode_rows(&rows, Some(columns));
        Ok(PaginatedTableData {
            rows,
            total_count,
            columns,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn relation(columns: &[(&str, &str)]) -> RelationColumns {
        RelationColumns {
            columns: columns
                .iter()
                .enumerate()
                .map(|(i, (name, udt))| ColumnInfo {
                    name: name.to_string(),
                    data_type: udt.to_uppercase(),
                    ordinal_position: Some(i as i32 + 1),
                    references: None,
                })
                .collect(),
            type_map: columns
                .iter()
                .map(|(name, udt)| (name.to_string(), udt.to_uppercase()))
                .collect(),
            udt_map: columns
                .iter()
                .map(|(name, udt)| {
                    let schema = if *udt == "Mood" { "app" } else { "pg_catalog" };
                    (name.to_string(), (udt.to_string(), schema.to_string()))
                })
                .collect(),
        }
    }

    fn filter(column: &str, operator: FilterOperator, value: Option<&str>) -> ColumnFilter {
        ColumnFilter {
            column: column.to_string(),
            operator,
            value: value.map(str::to_string),
        }
    }

    #[test]
    fn no_filters_means_no_where() {
        let built = build_filter(&[], &relation(&[("id", "int4")]));
        assert!(built.is_empty());
        assert!(built.binds.is_empty());
    }

    #[test]
    fn comparisons_cast_the_parameter_not_the_column() {
        let rel = relation(&[("id", "int4"), ("name", "text"), ("mood", "Mood")]);
        let built = build_filter(
            &[
                filter("id", FilterOperator::GreaterThanOrEqual, Some("10")),
                filter("name", FilterOperator::Equals, Some("bob")),
                filter("mood", FilterOperator::NotEquals, Some("sad")),
            ],
            &rel,
        );
        assert_eq!(
            built.where_sql,
            r#" WHERE "id" >= $1::integer AND "name" = $2 AND "mood" != $3::"app"."Mood""#
        );
        assert_eq!(built.binds, ["10", "bob", "sad"]);
    }

    #[test]
    fn patterns_match_as_text_and_wrap_the_value() {
        let rel = relation(&[("id", "int4"), ("Item Name", "varchar")]);
        let built = build_filter(
            &[
                filter("id", FilterOperator::Contains, Some("4")),
                filter("Item Name", FilterOperator::StartsWith, Some("ab")),
                filter("Item Name", FilterOperator::EndsWith, Some("yz")),
            ],
            &rel,
        );
        assert_eq!(
            built.where_sql,
            r#" WHERE "id"::text ILIKE $1 AND "Item Name"::text ILIKE $2 AND "Item Name"::text ILIKE $3"#
        );
        assert_eq!(built.binds, ["%4%", "ab%", "%yz"]);
    }

    #[test]
    fn null_checks_bind_nothing_and_numbering_stays_dense() {
        let rel = relation(&[("a", "int4"), ("b", "int4")]);
        let built = build_filter(
            &[
                filter("a", FilterOperator::IsNull, None),
                filter("b", FilterOperator::Equals, Some("1")),
                filter("a", FilterOperator::IsNotNull, None),
            ],
            &rel,
        );
        assert_eq!(
            built.where_sql,
            r#" WHERE "a" IS NULL AND "b" = $1::integer AND "a" IS NOT NULL"#
        );
        assert_eq!(built.binds, ["1"]);
    }

    #[test]
    fn unknown_columns_and_missing_values_are_skipped() {
        let rel = relation(&[("id", "int4")]);
        let built = build_filter(
            &[
                filter(
                    r#"id"; DROP TABLE x; --"#,
                    FilterOperator::Equals,
                    Some("1"),
                ),
                filter("id", FilterOperator::Equals, None),
                filter("id", FilterOperator::LessThan, Some("5")),
            ],
            &rel,
        );
        assert_eq!(built.where_sql, r#" WHERE "id" < $1::integer"#);
        assert_eq!(built.binds, ["5"]);
    }
}

/// Run against the seeded dev database from `dev/compose.yaml`; each skips
/// itself when it isn't reachable.
#[cfg(test)]
mod dev_database_tests {
    use super::*;
    use crate::drivers::DatabaseDriver;
    use crate::types::ConnectionConfig;
    use std::sync::Arc;
    use std::sync::atomic::AtomicBool;

    /// Every awkward thing a name can contain: spaces, dashes, a dot, mixed
    /// case and an embedded double quote.
    const SCHEMA: &str = r#"waterfowl test "odd"-names.v1"#;
    const TABLE: &str = "Order Items-2024";
    const VIEW: &str = "big orders.view";

    async fn dev_driver() -> Option<PostgresDriver> {
        let config = ConnectionConfig {
            id: None,
            name: "dev".to_string(),
            host: "localhost".to_string(),
            port: "5432".to_string(),
            user: "postgres".to_string(),
            password: Some("postgres".to_string()),
            database: "waterfowl_test".to_string(),
            driver: "postgres".to_string(),
            default_schema: "public".to_string(),
            ssl_mode: crate::types::SslMode::default(),
            ssl_root_cert: None,
            read_only: false,
            ssh: None,
            host_keys: None,
        };
        match PostgresDriver::connect(&config).await {
            Ok(driver) => Some(driver),
            Err(e) => {
                crate::test_support::dev_database_unreachable(e);
                None
            }
        }
    }

    async fn exec(driver: &PostgresDriver, sql: String) {
        sqlx::raw_sql(AssertSqlSafe(sql.clone()))
            .execute(&driver.pool)
            .await
            .unwrap_or_else(|e| panic!("{sql}: {e}"));
    }

    /// One test, so the fixture schema is created and dropped exactly once
    /// even when the test runner uses several threads.
    #[tokio::test]
    async fn awkward_names_read_filter_count_and_export() {
        let Some(driver) = dev_driver().await else {
            return;
        };
        let schema = quote_ident(SCHEMA);
        let table = qualified(SCHEMA, TABLE);
        let view = qualified(SCHEMA, VIEW);

        exec(
            &driver,
            format!(
                r#"DROP SCHEMA IF EXISTS {schema} CASCADE;
                   CREATE SCHEMA {schema};
                   CREATE TABLE {table} (id int PRIMARY KEY, "Item Name" text, qty int);
                   INSERT INTO {table} VALUES (1, 'apple', 5), (2, 'banana', 50), (3, 'cherry', 500);
                   CREATE VIEW {view} AS SELECT * FROM {table} WHERE qty > 10;"#
            ),
        )
        .await;

        // Never analyzed, so `reltuples` is -1: the page must count exactly
        // rather than report 0 rows.
        let page = driver.get_table_data(TABLE, SCHEMA, 50, 0).await;
        let filtered = driver
            .get_filtered_table_data(
                TABLE,
                SCHEMA,
                50,
                0,
                &[ColumnFilter {
                    column: "Item Name".to_string(),
                    operator: FilterOperator::Contains,
                    value: Some("an".to_string()),
                }],
            )
            .await;
        let view_page = driver.get_view_data(VIEW, SCHEMA, 1, 1).await;

        let mut exported = Vec::new();
        let streamed = driver
            .stream_table_data(
                TABLE,
                SCHEMA,
                true,
                &[ColumnFilter {
                    column: "qty".to_string(),
                    operator: FilterOperator::GreaterThanOrEqual,
                    value: Some("50".to_string()),
                }],
                Arc::new(AtomicBool::new(false)),
                |_| {},
                |values, _| {
                    exported.push(values[0].clone());
                    Ok(())
                },
            )
            .await;

        exec(&driver, format!("DROP SCHEMA IF EXISTS {schema} CASCADE;")).await;

        let page = page.expect("read table");
        assert_eq!(page.total_count, 3);
        assert_eq!(page.rows.len(), 3);
        let names: Vec<&str> = page.columns.iter().map(|c| c.name.as_str()).collect();
        assert_eq!(names, ["id", "Item Name", "qty"]);

        let filtered = filtered.expect("filter table");
        assert_eq!(filtered.total_count, 1, "only banana contains 'an'");
        assert_eq!(filtered.rows[0]["Item Name"], "banana");

        let view_page = view_page.expect("read view");
        assert_eq!(view_page.total_count, 2);
        assert_eq!(view_page.rows.len(), 1, "limit 1 offset 1");

        assert_eq!(streamed.expect("export"), 2);
        assert_eq!(exported, [serde_json::json!(2), serde_json::json!(3)]);
    }
}

#[cfg(test)]
mod foreign_key_tests {
    use super::*;
    use crate::drivers::DatabaseDriver;
    use crate::types::ConnectionConfig;

    const CHILD_SCHEMA: &str = "waterfowl fk test-orders";
    const PARENT_SCHEMA: &str = "waterfowl fk test-crm";

    async fn dev_driver() -> Option<PostgresDriver> {
        let config = ConnectionConfig {
            id: None,
            name: "dev".to_string(),
            host: "localhost".to_string(),
            port: "5432".to_string(),
            user: "postgres".to_string(),
            password: Some("postgres".to_string()),
            database: "waterfowl_test".to_string(),
            driver: "postgres".to_string(),
            default_schema: "public".to_string(),
            ssl_mode: crate::types::SslMode::default(),
            ssl_root_cert: None,
            read_only: false,
            ssh: None,
            host_keys: None,
        };
        match PostgresDriver::connect(&config).await {
            Ok(driver) => Some(driver),
            Err(e) => {
                crate::test_support::dev_database_unreachable(e);
                None
            }
        }
    }

    #[tokio::test]
    async fn single_column_foreign_keys_are_reported_and_followable() {
        let Some(driver) = dev_driver().await else {
            return;
        };
        let child = quote_ident(CHILD_SCHEMA);
        let parent = quote_ident(PARENT_SCHEMA);
        let setup = format!(
            r#"DROP SCHEMA IF EXISTS {child} CASCADE;
               DROP SCHEMA IF EXISTS {parent} CASCADE;
               CREATE SCHEMA {parent};
               CREATE SCHEMA {child};
               CREATE TABLE {parent}."Customers" (id int PRIMARY KEY, name text);
               CREATE TABLE {parent}.warehouses (
                   region text, code int, PRIMARY KEY (region, code));
               INSERT INTO {parent}."Customers" VALUES (1, 'ada'), (2, 'grace');
               INSERT INTO {parent}.warehouses VALUES ('eu', 1);
               CREATE TABLE {child}.orders (
                   id int PRIMARY KEY,
                   "Customer Id" int REFERENCES {parent}."Customers"(id),
                   region text,
                   code int,
                   FOREIGN KEY (region, code) REFERENCES {parent}.warehouses);
               INSERT INTO {child}.orders VALUES (10, 2, 'eu', 1), (11, NULL, NULL, NULL);"#
        );
        sqlx::raw_sql(AssertSqlSafe(setup))
            .execute(&driver.pool)
            .await
            .expect("fixture");

        let page = driver.get_table_data("orders", CHILD_SCHEMA, 50, 0).await;
        let filtered = driver
            .get_filtered_table_data(
                "orders",
                CHILD_SCHEMA,
                50,
                0,
                &[ColumnFilter {
                    column: "id".to_string(),
                    operator: FilterOperator::Equals,
                    value: Some("10".to_string()),
                }],
            )
            .await;
        // What following the reference on order 10 asks for.
        let followed = driver
            .get_filtered_table_data(
                "Customers",
                PARENT_SCHEMA,
                50,
                0,
                &[ColumnFilter {
                    column: "id".to_string(),
                    operator: FilterOperator::Equals,
                    value: Some("2".to_string()),
                }],
            )
            .await;

        sqlx::raw_sql(AssertSqlSafe(format!(
            "DROP SCHEMA IF EXISTS {child} CASCADE; DROP SCHEMA IF EXISTS {parent} CASCADE;"
        )))
        .execute(&driver.pool)
        .await
        .expect("cleanup");

        let page = page.expect("read orders");
        let references: HashMap<&str, Option<&ColumnReference>> = page
            .columns
            .iter()
            .map(|c| (c.name.as_str(), c.references.as_ref()))
            .collect();
        assert_eq!(
            references["Customer Id"],
            Some(&ColumnReference {
                schema: PARENT_SCHEMA.to_string(),
                table: "Customers".to_string(),
                column: "id".to_string(),
            })
        );
        assert_eq!(references["id"], None);
        assert_eq!(references["region"], None, "part of a multi-column key");
        assert_eq!(references["code"], None, "part of a multi-column key");

        // Filtered reads carry the references too.
        let filtered = filtered.expect("filter orders");
        assert!(
            filtered
                .columns
                .iter()
                .any(|c| c.name == "Customer Id" && c.references.is_some())
        );

        let followed = followed.expect("follow reference");
        assert_eq!(followed.total_count, 1);
        assert_eq!(followed.rows[0]["name"], "grace");
    }
}
