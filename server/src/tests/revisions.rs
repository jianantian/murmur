use super::*;
use std::time::{Duration, Instant};

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "manual local HTTP benchmark with a two-second model"]
async fn create_latency() {
    let s = server(|p, u| {
        tokio::task::block_in_place(|| std::thread::sleep(Duration::from_secs(2)));
        model(p, u)
    })
    .await;
    s.get("fragments").await;
    let mut requests = tokio::task::JoinSet::new();
    for i in 0..20 {
        let text = format!("note {i}");
        let req = s.req("POST", "fragments").json(&json!({"content":text}));
        requests.spawn(async move {
            let start = Instant::now();
            let result = check(req, 201).await;
            let elapsed = start.elapsed().as_micros();
            assert_eq!(result["content"], text);
            elapsed
        });
    }
    let mut times = requests.join_all().await;
    times.sort_unstable();
    let page = s.get("fragments?limit=20").await;
    assert_eq!(page["items"].as_array().unwrap().len(), 20);
    // Verify the deferred work outside the response timer.
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            let page = s.get("fragments?limit=20&enrichment_status=done").await;
            let done = page["items"].as_array().unwrap();
            if done.len() == 20 {
                assert!(done.iter().all(|item| item["tags"] == json!(["工作"])));
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    })
    .await
    .expect("background analysis failed to complete");
    println!("p95_us {}", times[18]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn conditional_edit() {
    let s = server(model).await;
    let note = s.create("first").await;
    let path = format!("fragments/{}", string(&note, "id"));
    let edit = |text: &str| {
        s.req("PATCH", &path)
            .json(&json!({"content":text,"expected_version":1}))
    };
    let saved = check(edit("second"), 200).await;
    assert_eq!(saved["title"], "");
    assert_eq!(saved["tags"], json!([]));
    assert!(saved["thread_id"].is_null());
    let stale = check(edit("stale"), 409).await;
    assert_eq!(saved["content_version"], 2);
    assert_eq!(stale["current"]["content"], "second");
    assert_eq!(stale["current"]["content_version"], 2);
    check(
        s.req("PATCH", &path)
            .json(&json!({"content":"unversioned"})),
        428,
    )
    .await;
    let replay = check(edit("second"), 200).await;
    assert_eq!(replay["content_version"], 2);
    assert_eq!(s.get(&path).await["content"], "second");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn late_analysis_cannot_modify_a_newer_version_or_leave_orphan_threads() {
    for original in ["slow success", "slow failure", "deleted"] {
        let entered = Arc::new(tokio::sync::Notify::new());
        let signal = entered.clone();
        let (release, wait) = std::sync::mpsc::channel();
        let wait = std::sync::Mutex::new(wait);
        let mut mock = Model::new();
        mock.mock = Some(Box::new(move |_, user| {
            if user.contains(original) {
                signal.notify_one();
                tokio::task::block_in_place(|| {
                    wait.lock().unwrap().recv_timeout(Duration::from_secs(10))
                })
                .unwrap();
                if original == "slow failure" {
                    return Err(ai("obsolete failure"));
                }
                return Ok(
                    json!({"title":"obsolete","tags":["old"],"thread_suggestion":{"action":"create","title":"obsolete topic"}}),
                );
            }
            Ok(
                json!({"title":"current","tags":["new"],"thread_suggestion":{"action":"create","title":"current topic"}}),
            )
        }));
        let s = idle_server(mock, 65536, None).await;
        let key = id();
        let create = || {
            s.req("POST", "fragments")
                .header("Idempotency-Key", &key)
                .json(&json!({"content":original}))
        };
        let note = check(create(), 201).await;
        assert_eq!(note["content_version"], 1);
        assert_eq!(note["enrichment_status"], "pending");
        let app = s.app.clone();
        let old = tokio::spawn(async move { fragments::run_one(&app).await });
        tokio::time::timeout(Duration::from_secs(5), entered.notified())
            .await
            .unwrap();
        let replay = check(create(), 201).await;
        assert_eq!(note["id"], replay["id"]);
        assert_eq!(
            s.get("fragments").await["items"].as_array().unwrap().len(),
            1
        );
        let path = format!("fragments/{}", string(&note, "id"));
        if original == "deleted" {
            check(
                s.req("DELETE", &path).query(&[("expected_version", 1)]),
                204,
            )
            .await;
        } else {
            let pending = check(
                s.req("PATCH", &path)
                    .json(&json!({"content":"updated note","expected_version":1})),
                200,
            )
            .await;
            assert_eq!(pending["content_version"], 2);
            assert!(fragments::run_one(&s.app).await.unwrap());
            assert_eq!(s.get(&path).await["title"], "current");
        }
        release.send(()).unwrap();
        assert!(old.await.unwrap().unwrap());
        let threads = s.get("threads").await;
        if original == "deleted" {
            check(s.req("GET", &path), 404).await;
            assert_eq!(threads["items"], json!([]));
        } else {
            let saved = s.get(&path).await;
            assert_eq!(saved["content"], "updated note");
            assert_eq!(saved["title"], "current");
            assert_eq!(saved["tags"], json!(["new"]));
            assert_eq!(saved["enrichment_status"], "done");
            assert_eq!(saved["enrichment_error"], "");
            assert_eq!(threads["items"].as_array().unwrap().len(), 1);
            let thread = &threads["items"][0];
            assert_eq!(thread["id"], saved["thread_id"]);
            assert_eq!(thread["title"], "current topic");
            assert_eq!(thread["fragment_count"], 1);
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn conditional_delete_preserves_newer_edit_and_thread() {
    let s = server(model).await;
    let first = s.create("first").await;
    let path = format!("fragments/{}", string(&first, "id"));
    let edited = check(
        s.req("PATCH", &path)
            .json(&json!({"content":"second","expected_version":1})),
        200,
    )
    .await;
    let current = s.wait_for_analysis(&edited, &s.token).await;
    let threads = s.get("threads").await;
    assert_eq!(threads["items"][0]["fragment_count"], 1);
    let delete = |version: &str| {
        s.req("DELETE", &path)
            .query(&[("expected_version", version)])
    };
    let conflict = check(delete("1"), 409).await;
    assert_eq!(conflict["code"], "content_version_conflict");
    assert_eq!(conflict["current"], current);
    check(s.req("DELETE", &path), 428).await;
    for invalid in ["0", "-1", "bad", ""] {
        check(delete(invalid), 422).await;
    }
    assert_eq!(s.get(&path).await, current);
    assert_eq!(s.get("threads").await, threads);
    check(delete("2"), 204).await;
    check(delete("2"), 404).await;
    assert_eq!(s.get("threads").await["items"], json!([]));
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn metadata_advances_snapshot_without_invalidating_the_editor() {
    let s = server(model).await;
    let note = s.create("original").await;
    let path = format!("fragments/{}", string(&note, "id"));
    let changed = check(
        s.req("PUT", &format!("{path}/spine-participation"))
            .json(&json!({"enabled":false})),
        200,
    )
    .await;
    assert_eq!(changed["content_version"], 1);
    assert!(changed["revision"].as_i64().unwrap() > note["revision"].as_i64().unwrap());
    assert_eq!(s.get(&path).await["revision"], changed["revision"]);
    assert_eq!(
        s.get("fragments").await["items"][0]["revision"],
        changed["revision"]
    );
    let saved = check(
        s.req("PATCH", &path)
            .json(&json!({"content":"next","expected_version":1})),
        200,
    )
    .await;
    assert_eq!(saved["content_version"], 2);
    assert!(saved["revision"].as_i64().unwrap() > changed["revision"].as_i64().unwrap());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn replay_keeps_legacy_ids_and_never_claims_an_existing_record() {
    let s = server(model).await;
    let key = id();
    let req = |k: &str| {
        s.req("POST", "fragments")
            .header("Idempotency-Key", k)
            .json(&json!({"content":"original"}))
    };
    let original = check(req(&key), 201).await;
    // Simulate a v7 mapping where the creation key and the record ID differ.
    let old_key = id();
    sqlx::query("UPDATE idempotency_keys SET key=$1 WHERE account_id=$2 AND key=$3")
        .bind(&old_key)
        .bind(A)
        .bind(&key)
        .execute(&s.app.db)
        .await
        .unwrap();
    let replay = check(req(&old_key), 201).await;
    assert_eq!(replay["id"], original["id"]);
    check(req(&key), 409).await;
    assert_eq!(
        s.get("fragments").await["items"].as_array().unwrap().len(),
        1
    );
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn late_thread_summary_cannot_replace_current_sources_or_newer_results() {
    for scenario in ["edit", "delete", "merge", "refresh", "failure", "remove"] {
        let entered = Arc::new(tokio::sync::Notify::new());
        let gate = entered.clone();
        let (release, wait) = std::sync::mpsc::channel();
        let wait = std::sync::Mutex::new(wait);
        let calls = AtomicUsize::new(0);
        let s = server(move |p, u| {
            if p != include_str!("../prompts/thread_summary_system.txt") {
                return model(p, u);
            }
            match calls.fetch_add(1, Ordering::SeqCst) {
                0 => Ok(json!({"summary":"initial"})),
                1 => {
                    gate.notify_one();
                    tokio::task::block_in_place(|| {
                        wait.lock().unwrap().recv_timeout(Duration::from_secs(10))
                    })
                    .unwrap();
                    if scenario == "failure" {
                        return Err(ai("late failure"));
                    }
                    Ok(json!({"summary":"obsolete"}))
                }
                _ => Ok(json!({"summary":"fresh"})),
            }
        })
        .await;
        let first = s.create("first").await;
        let second = s.create("second").await;
        let thread = &first["thread_id"];
        let path = format!("threads/{}", thread.as_str().unwrap());
        let refresh = format!("{path}/refresh");
        let combine = |other: &V| json!({"keep_id":thread,"remove_id":other["thread_id"]});
        assert_eq!(
            s.post("threads/merge", combine(&second)).await["summary"],
            "initial"
        );
        let pending = tokio::spawn(check(
            s.req("POST", &refresh),
            if scenario == "remove" { 404 } else { 200 },
        ));
        tokio::time::timeout(Duration::from_secs(5), entered.notified())
            .await
            .unwrap();
        let source = format!("fragments/{}", string(&second, "id"));
        let expected = match scenario {
            "delete" | "remove" => {
                check(
                    s.req("DELETE", &source).query(&[("expected_version", 1)]),
                    204,
                )
                .await;
                if scenario == "remove" {
                    check(
                        s.req("DELETE", &format!("fragments/{}", string(&first, "id")))
                            .query(&[("expected_version", 1)]),
                        204,
                    )
                    .await;
                }
                ""
            }
            "edit" => {
                check(
                    s.req("PATCH", &source)
                        .json(&json!({"expected_version":1,"content":"changed"})),
                    200,
                )
                .await;
                ""
            }
            "merge" => {
                let third = s.create("third").await;
                s.post("threads/merge", combine(&third)).await;
                "fresh"
            }
            _ => {
                s.post(&refresh, json!({})).await;
                "fresh"
            }
        };
        release.send(()).unwrap();
        let returned = pending.await.unwrap();
        if scenario != "remove" {
            assert_eq!(returned["summary"], expected, "{scenario}");
            assert_eq!(s.get(&path).await["summary"], expected, "{scenario}");
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn forced_review_ignores_late_success_and_failure() {
    for kind in ["daily", "weekly"] {
        let entered = Arc::new(tokio::sync::Notify::new());
        let gate = entered.clone();
        let (release, wait) = std::sync::mpsc::channel();
        let wait = std::sync::Mutex::new(wait);
        let calls = AtomicUsize::new(0);
        let s = server(move |p, u| {
            if p != include_str!("../prompts/daily_summary_system.txt")
                && p != include_str!("../prompts/weekly_summary_system.txt")
            {
                return model(p, u);
            }
            match calls.fetch_add(1, Ordering::SeqCst) {
                0 => Ok(json!({"summary":"initial"})),
                1 => {
                    gate.notify_one();
                    tokio::task::block_in_place(|| {
                        wait.lock().unwrap().recv_timeout(Duration::from_secs(10))
                    })
                    .unwrap();
                    if kind == "weekly" {
                        return Err(ai("late failure"));
                    }
                    Ok(json!({"summary":"obsolete"}))
                }
                _ => Ok(json!({"summary":"fresh"})),
            }
        })
        .await;
        s.create("source").await;
        let generate = || {
            s.req("POST", "summaries/generate")
                .json(&json!({"type":kind,"force":true}))
        };
        assert_eq!(check(generate(), 200).await["content"], "initial");
        let pending = tokio::spawn(check(generate(), 200));
        tokio::time::timeout(Duration::from_secs(5), entered.notified())
            .await
            .unwrap();
        let fresh = check(generate(), 200).await;
        release.send(()).unwrap();
        assert_eq!(fresh["content"], "fresh");
        assert_eq!(pending.await.unwrap(), fresh);
        assert_eq!(s.get("summaries").await["items"][0], fresh);
    }
}
