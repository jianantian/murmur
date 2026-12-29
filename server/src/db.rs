use super::*;
use sqlx::{
    Arguments, PgPool,
    postgres::{PgArguments, PgPoolOptions},
};

// PgArguments encodes values immediately, including temporary JSON and timestamps.
macro_rules! params {
    () => { sqlx_postgres::PgArguments::default() };
    ($($arg:expr),+ $(,)?) => {{
        let mut args = sqlx_postgres::PgArguments::default();
        $(sqlx::Arguments::add(&mut args, &($arg)).map_err(sqlx::Error::Encode)?;)+
        args
    }};
}
pub(crate) use params;

pub async fn open(url: &str) -> sqlx::Result<PgPool> {
    let pool = PgPoolOptions::new()
        .max_connections(16)
        .connect(url)
        .await?;
    initialize(&pool).await?;
    Ok(pool)
}

async fn initialize(pool: &PgPool) -> sqlx::Result<()> {
    let mut tx = pool.begin().await?;
    // Serialize schema creation when multiple processes start together.
    sqlx::query("SELECT pg_advisory_xact_lock(712009, 1)")
        .execute(&mut *tx)
        .await?;
    sqlx::raw_sql(include_str!("schema.sql"))
        .execute(&mut *tx)
        .await?;
    let version: i32 = sqlx::query_scalar("SELECT version FROM schema_metadata WHERE id=1")
        .fetch_one(&mut *tx)
        .await?;
    if matches!(version, 5..=7) {
        sqlx::query("UPDATE schema_metadata SET version = 8 WHERE id = 1")
            .execute(&mut *tx)
            .await?;
    } else if version != 8 {
        return Err(sqlx::Error::Protocol("Unsupported Murmur schema".into()));
    }
    sqlx::query(
        "ALTER TABLE asr_utterances ADD COLUMN IF NOT EXISTS metrics JSONB NOT NULL DEFAULT '{}'",
    )
    .execute(&mut *tx)
    .await?;
    sqlx::raw_sql(
        "LOCK TABLE threads, fragments IN SHARE ROW EXCLUSIVE MODE;
 UPDATE threads t SET fragment_count=c.n,summary=''
 FROM (SELECT account_id, thread_id, count(*) AS n FROM fragments
 WHERE thread_id IS NOT NULL GROUP BY account_id,thread_id) c
 WHERE t.account_id=c.account_id AND t.id=c.thread_id AND t.fragment_count<>c.n;
 DELETE FROM threads t WHERE NOT EXISTS
 (SELECT FROM fragments f WHERE f.account_id=t.account_id AND f.thread_id=t.id);",
    )
    .execute(&mut *tx)
    .await?;
    tx.commit().await
}
impl App {
    // Aggregate state and sources must come from the same snapshot.
    pub async fn db<T>(&self, f: impl AsyncFnOnce(&mut PgConnection) -> Result<T>) -> Result<T> {
        let mut tx = self.db.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY")
            .execute(&mut *tx)
            .await?;
        let value = f(&mut tx).await?;
        tx.commit().await?;
        Ok(value)
    }
    // READ COMMITTED gives the first query after the lock a fresh snapshot.
    // Keep provider calls outside these transactions.
    pub async fn write<T>(
        &self,
        account: &str,
        f: impl AsyncFnOnce(&mut PgConnection) -> Result<T>,
    ) -> Result<T> {
        let mut tx = self.db.begin().await?;
        sqlx::query("SET TRANSACTION ISOLATION LEVEL READ COMMITTED")
            .execute(&mut *tx)
            .await?;
        sqlx::query("SELECT pg_advisory_xact_lock(hashtextextended($1, 712009))")
            .bind(account)
            .execute(&mut *tx)
            .await?;
        let value = f(&mut tx).await?;
        tx.commit().await?;
        Ok(value)
    }
}
pub async fn execute(db: &mut PgConnection, sql: &str, args: PgArguments) -> Result<u64> {
    Ok(sqlx::query_with(sql, args)
        .execute(db)
        .await?
        .rows_affected())
}
pub async fn rows(db: &mut PgConnection, sql: &str, args: PgArguments) -> Result<Vec<V>> {
    let query = format!("SELECT row_to_json(item) FROM ({sql}) AS item");
    let mut data: Vec<V> = sqlx::query_scalar_with(&query, args).fetch_all(db).await?;
    for row in &mut data {
        let fields = row.as_object_mut().unwrap();
        for private in [
            "account_id",
            "enrichment_token",
            "enrichment_until",
            "enrichment_attempts",
        ] {
            fields.remove(private);
        }
        // Normalize timestamptz to the existing six-digit UTC cursor and evidence format.
        for field in ["created_at", "updated_at"] {
            if let Some(value) = row[field].as_str() {
                let instant = chrono::DateTime::parse_from_rfc3339(value)
                    .map_err(|e| sqlx::Error::Decode(Box::new(e)))?;
                row[field] = json!(
                    instant
                        .to_utc()
                        .to_rfc3339_opts(SecondsFormat::Micros, false)
                );
            }
        }
    }
    Ok(data)
}
pub async fn one(db: &mut PgConnection, sql: &str, args: PgArguments) -> Result<Option<V>> {
    Ok(rows(db, sql, args).await?.pop())
}
pub fn string<'a>(v: &'a V, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}
pub async fn get_item(db: &mut PgConnection, a: &str, table: &str, key: &str) -> Result<V> {
    let mut item = one(
        db,
        &format!("SELECT * FROM {table} WHERE account_id=$1 AND id=$2"),
        params![a, key],
    )
    .await?
    .ok_or_else(|| {
        detail(
            404,
            match table {
                "fragments" => "Fragment not found",
                "threads" => "Thread not found",
                _ => "Summary not found",
            },
        )
    })?;
    item.as_object_mut().unwrap().remove("source_hash");
    Ok(item)
}
pub fn limit(q: &HashMap<String, String>) -> Result<usize> {
    let Some(s) = q.get("limit") else {
        return Ok(20);
    };
    match s.trim().parse::<i64>() {
        Ok(n @ 1..=100) => Ok(n as usize),
        Ok(n) if n < 1 => Err(issue(
            "query",
            "limit",
            "greater_than_equal",
            "Input should be greater than or equal to 1",
            json!(s),
            json!({"ge":1}),
        )),
        Ok(_) => Err(issue(
            "query",
            "limit",
            "less_than_equal",
            "Input should be less than or equal to 100",
            json!(s),
            json!({"le":100}),
        )),
        Err(_) => Err(issue(
            "query",
            "limit",
            "int_parsing",
            "Input should be a valid integer, unable to parse string as an integer",
            json!(s),
            V::Null,
        )),
    }
}
pub async fn page(app: &App, a: &str, table: &str, q: &HashMap<String, String>) -> Reply {
    let n = limit(q)?;
    let sort = if table == "threads" {
        "updated_at"
    } else {
        "created_at"
    };
    let mut sql = format!("SELECT * FROM {table} WHERE account_id=$1");
    let mut p = params![a];
    if let Some(cursor) = q.get("cursor").filter(|v| !v.is_empty()) {
        let (time, key) = cursor.split_once('|').unwrap_or((cursor, ""));
        let stamp = chrono::DateTime::parse_from_rfc3339(time)
            .map_err(|_| detail(422, "Invalid cursor"))?
            .to_utc();
        p.add(stamp).map_err(sqlx::Error::Encode)?;
        if !key.is_empty() {
            sql += &format!(" AND ({sort},id)<($2,$3)");
            p.add(key).map_err(sqlx::Error::Encode)?;
        } else {
            sql += &format!(" AND {sort}<$2");
        }
    }
    let filters: &[&str] = match table {
        "fragments" => &["thread_id", "enrichment_status"],
        "summaries" => &["type"],
        _ => &[],
    };
    for &k in filters {
        if let Some(v) = q.get(k) {
            if k == "enrichment_status" && !matches!(v.as_str(), "pending" | "failed" | "done") {
                let expected = "'pending', 'done' or 'failed'";
                return Err(issue(
                    "query",
                    k,
                    "literal_error",
                    &format!("Input should be {expected}"),
                    json!(v),
                    json!({"expected":expected}),
                ));
            }
            if !v.is_empty() {
                p.add(v).map_err(sqlx::Error::Encode)?;
                sql += &format!(" AND {k}=${}", p.len())
            }
        }
    }
    sql += &format!(" ORDER BY {sort} DESC,id DESC LIMIT {}", n + 1);
    let mut items = app.db(async |db| rows(db, &sql, p).await).await?;
    let more = items.len() > n;
    items.truncate(n);
    let cursor = items
        .last()
        .filter(|_| more)
        .map(|v| format!("{}|{}", string(v, sort), string(v, "id")));
    if table == "fragments"
        && let Some(tag) = q.get("tag").filter(|v| !v.is_empty())
    {
        items.retain(|v| {
            v["tags"]
                .as_array()
                .is_some_and(|tags| tags.iter().any(|t| t == tag))
        })
    }
    for v in &mut items {
        v.as_object_mut().unwrap().remove("source_hash");
    }
    if table == "fragments" && !items.is_empty() {
        app.db(async |db| media::attach_to_fragments(app, db, a, &mut items).await)
            .await?;
    }
    Ok(response(
        json!({"items":items,"has_more":more,"next_cursor":cursor}),
    ))
}
pub async fn recount(db: &mut PgConnection, a: &str, key: &str) -> Result<()> {
    execute(
        db,
        "UPDATE threads SET summary='',updated_at=now(),fragment_count=(SELECT count(*) FROM fragments WHERE
             account_id=$1 AND thread_id=$2) WHERE account_id=$1 AND id=$2",
        params![a, key],
    )
    .await?;
    execute(
        db,
        "DELETE FROM threads WHERE account_id=$1 AND id=$2 AND fragment_count=0",
        params![a, key],
    )
    .await?;
    Ok(())
}

// UTC timestamps on typed API responses use Z. Cursors and raw spine source
// timestamps keep the original +00:00 spelling for bytewise ordering.
pub fn response(mut data: V) -> Json<V> {
    fn format_row(row: &mut V) {
        for k in ["created_at", "updated_at"] {
            if let Some(s) = row[k].as_str().and_then(|t| t.strip_suffix("+00:00")) {
                row[k] = json!(format!("{s}Z"))
            }
        }
        for key in ["items", "fragments"] {
            if let Some(items) = row.get_mut(key).and_then(V::as_array_mut) {
                for item in items {
                    format_row(item)
                }
            }
        }
    }
    format_row(&mut data);
    Json(data)
}

#[cfg(test)]
pub struct TestSchema {
    pub pool: PgPool,
    name: String,
}
#[cfg(test)]
impl TestSchema {
    pub async fn new() -> Self {
        let url = std::env::var("TEST_DATABASE_URL")
            .expect("Set TEST_DATABASE_URL to a dedicated PostgreSQL test database");
        let name = format!("test_{}", Uuid::new_v4().simple());
        let options = url
            .parse::<sqlx_postgres::PgConnectOptions>()
            .unwrap()
            .options([("search_path", name.as_str())]);
        let pool = PgPoolOptions::new()
            .max_connections(4)
            .connect_with(options)
            .await
            .unwrap();
        sqlx::query(&format!("CREATE SCHEMA {name}"))
            .execute(&pool)
            .await
            .unwrap();
        let schema = Self { pool, name };
        initialize(&schema.pool).await.unwrap();
        schema
    }
}
#[cfg(test)]
impl Drop for TestSchema {
    fn drop(&mut self) {
        // Tests use the multi-thread runtime. Finish cleanup before it shuts down.
        tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(async {
                if let Err(e) = sqlx::query(&format!("DROP SCHEMA {} CASCADE", self.name))
                    .execute(&self.pool)
                    .await
                {
                    eprintln!("Test schema cleanup failed: {e}");
                }
                self.pool.close().await;
            })
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn migrate_existing_text_and_pending_jobs_once() {
        let schema = TestSchema::new().await;
        let db = &schema.pool;
        sqlx::raw_sql(
            "UPDATE schema_metadata SET version=6;
            ALTER TABLE fragments DROP COLUMN revision, DROP COLUMN content_version, DROP COLUMN enrichment_token,
                DROP COLUMN enrichment_until, DROP COLUMN enrichment_attempts;
            INSERT INTO fragments(account_id,id,content,created_at,updated_at)
            VALUES ('a','1','offline',now(),now());",
        )
        .execute(db)
        .await
        .unwrap();
        initialize(db).await.unwrap();
        initialize(db).await.unwrap();
        let row: (i32, i64, i64, String, String, bool) = sqlx::query_as(
            "SELECT version,revision,content_version,content,enrichment_status,enrichment_until<=now()
             FROM schema_metadata CROSS JOIN fragments",
        )
        .fetch_one(db)
        .await
        .unwrap();
        assert_eq!(row, (8, 1, 1, "offline".into(), "pending".into(), true));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn restart_repairs_counts_and_rejects_unknown_version() {
        let schema = TestSchema::new().await;
        let db = &schema.pool;
        sqlx::raw_sql(
            "INSERT INTO threads(account_id,id,title,created_at,updated_at,fragment_count)
            VALUES ('a','1','title',now(),now(),15),('b','1','empty',now(),now(),0);
            INSERT INTO fragments(account_id,id,thread_id,content,created_at,updated_at)
            VALUES ('a','1','1','text',now(),now());",
        )
        .execute(db)
        .await
        .unwrap();
        initialize(db).await.unwrap();
        let mut conn = db.acquire().await.unwrap();
        assert_eq!(
            get_item(&mut conn, "a", "threads", "1").await.unwrap()["fragment_count"],
            1
        );
        assert!(get_item(&mut conn, "b", "threads", "1").await.is_err());
        sqlx::query("UPDATE schema_metadata SET version=3")
            .execute(db)
            .await
            .unwrap();
        assert!(initialize(db).await.is_err());
        assert_eq!(
            get_item(&mut conn, "a", "fragments", "1").await.unwrap()["content"],
            "text"
        );
    }
}
