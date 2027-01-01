use super::*;
use std::{
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

#[test]
#[ignore = "synthetic SQLite storage and latency benchmark"]
fn synthetic_history_cost() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("history.db");
    let wal = dir.path().join("history.db-wal");
    let size = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
    if let Some(seed) = std::env::var_os("NATSU_BENCH_SEED") {
        std::fs::copy(seed, &path).unwrap();
    } else {
        let store = Store::open_natsu(&path).unwrap();
        let tx = store.conn.unchecked_transaction().unwrap();
        for i in 0..1000 {
            let mut blocks = vec![];
            for t in 0..20 {
                let mut body = String::new();
                for j in 0..24 {
                    let n = (i * 480 + t * 24 + j) as u64;
                    let key = n.wrapping_mul(0x9e3779b97f4a7c15);
                    body.push_str(&format!("Run task {n} in src/module_{}.rs, checking branch {key:016x}. 测试第{}项，检查日志输出和工作区状态。\n",key%931,n%1777));
                }
                if i == 777 && t == 4 {
                    body.push_str(" rare_blob_needle_991 数据库迁移方案 漢字 桜");
                }
                blocks.push(json!({"id":format!("{i}-{t}"),"role":if t%2==0 {"user"} else {"assistant"},"text":body}));
            }
            tx.execute("INSERT INTO sessions(id,cwd,harness,model,runtime_mode,title,blocks_json,created_at,updated_at,has_user_message)
            VALUES(?1,'/project','codex','gpt-5','default',?2,?3,?4,?4,1)",params![format!("bench-{i}"),format!("Bench {i}"),encode(&blocks).unwrap(),1700000000000i64+i]).unwrap();
        }
        tx.commit().unwrap();
        drop(store);
        if std::env::var_os("NATSU_KEEP_SEED").is_some() {
            let export = tempfile::tempdir().unwrap().keep().join("seed.db");
            std::fs::copy(&path, &export).unwrap();
            eprintln!("seed={export:?}");
        }
    }
    let start = Instant::now();
    let mut store = Store::open_natsu(&path).unwrap();
    let c = &store.conn;
    let scalar = |q: &str| c.query_row(q, [], |r| r.get::<_, i64>(0)).unwrap();
    let mut peak = size(&path) + size(&wal);
    let mut peak_wal = 0;
    if has_table(c, "session_search_text").unwrap() {
        loop {
            peak = peak.max(size(&path) + size(&wal));
            peak_wal = peak_wal.max(size(&wal));
            if scalar("SELECT count(*) FROM session_search_text") == 1000 {
                break;
            }
            assert!(start.elapsed() < Duration::from_secs(180));
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    eprintln!(
        "open+fill={:?} peak={peak} peak_wal={peak_wal} pre_checkpoint={} wal={}",
        start.elapsed(),
        size(&path),
        size(&wal)
    );
    // Wait for the last auto-checkpoint before measuring allocated pages.
    for _ in 0..100 {
        if scalar("PRAGMA wal_checkpoint(TRUNCATE)") == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(size(&wal), 0);
    eprintln!(
        "db={} free={} wal={}",
        size(&path),
        scalar("PRAGMA page_size") * scalar("PRAGMA freelist_count"),
        size(&wal)
    );
    let indexes = scalar(
        "SELECT sum(pgsize) FROM dbstat WHERE name IN
        (SELECT name FROM sqlite_schema WHERE type='index')",
    );
    eprintln!("all indexes={indexes} bytes");
    let mut stats = c
        .prepare(
            "SELECT name,sum(pgsize) FROM dbstat GROUP BY name
        HAVING sum(pgsize)>65536 OR name LIKE '%session_search%'",
        )
        .unwrap();
    for row in stats
        .query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?)))
        .unwrap()
    {
        eprintln!("{:?}", row.unwrap());
    }
    drop(stats);
    let reader = store.search_reader().unwrap().unwrap();
    for q in [
        "rare_blob_needle_991",
        "数据库迁移方案",
        "漢字",
        "桜",
        "工作区",
    ] {
        let mut samples = vec![];
        for _ in 0..5 {
            let t = Instant::now();
            let (hits, _) = reader
                .search_sessions(q, Arc::new(AtomicBool::new(false)))
                .unwrap();
            samples.push(t.elapsed());
            assert_eq!(hits.len(), if q == "工作区" { 400 } else { 1 });
        }
        samples.sort();
        eprintln!("{q} {:?}", samples[2]);
    }
    let id = store.resolve_existing_session_id("bench-1").unwrap();
    let mut chat = store.load(id).unwrap();
    let last = chat.rows.len() - 1;
    for phase in 0..3 {
        store
            .conn
            .execute_batch("PRAGMA wal_autocheckpoint=0; PRAGMA wal_checkpoint(TRUNCATE)")
            .unwrap();
        let t = Instant::now();
        for _ in 0..50 {
            chat.rows[last].text.push_str(" token");
            store.write_rows(id, last, &chat.rows[last..]).unwrap();
        }
        eprintln!(
            "stream {phase} {:?} wal={} db={}",
            t.elapsed(),
            size(&wal),
            size(&path)
        );
    }
}
