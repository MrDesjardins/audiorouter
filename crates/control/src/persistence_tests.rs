//! Tests for `persistence.rs`.

use super::*;
use crate::test_support::*;

#[test]
fn newer_schema_is_an_update_requirement_not_corruption() {
    let error = storage_error(StorageError::NewerSchema {
        found: 99,
        supported: 4,
    });
    assert!(
        matches!(error, ControlError::Storage(message) if message.contains("update AudioRouter") && message.contains("99"))
    );
}

#[test]
fn invalid_session_and_history_are_isolated_during_backend_startup() {
    let path = std::env::temp_dir().join(format!(
        "audiorouter-quarantine-{}.sqlite",
        std::process::id()
    ));
    let storage = Storage::open(&path).unwrap();
    let healthy = session();
    storage.save_session(&healthy).unwrap();
    storage.save_privacy_mute(true).unwrap();
    let injector = rusqlite::Connection::open(&path).unwrap();
    injector
        .execute(
            "INSERT INTO sessions(id, revision, document) VALUES ('broken', 0, 'not json')",
            [],
        )
        .unwrap();
    injector.execute("INSERT INTO session_history(session_id, revision, document) VALUES (?1, 99, 'not json')", [healthy.id.as_str()]).unwrap();
    let mut invalid_domain = healthy.clone();
    invalid_domain.id = EntityId::new("invalid-domain");
    invalid_domain.name = "x".repeat(257);
    injector
        .execute(
            "INSERT INTO sessions(id, revision, document) VALUES (?1, 0, ?2)",
            rusqlite::params![
                invalid_domain.id.as_str(),
                serde_json::to_string(&invalid_domain).unwrap()
            ],
        )
        .unwrap();
    let mut plane = ControlPlane::try_with_storage("quarantine", storage)
        .expect("one invalid graph must not disable healthy sessions");
    let listed = plane
        .dispatch(JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "sessions.list".into(),
            params: None,
        })
        .result
        .unwrap();
    assert_eq!(listed["items"].as_array().unwrap().len(), 1);
    assert_eq!(listed["items"][0]["id"], healthy.id.as_str());
    let status = plane.status_snapshot().unwrap();
    assert_eq!(status["quarantinedSessions"][0]["sessionId"], "broken");
    assert_eq!(status["quarantinedSessions"].as_array().unwrap().len(), 2);
    assert_eq!(plane.get_session(&healthy.id).unwrap(), &healthy);
    assert!(status["activeSessionIds"].as_array().unwrap().is_empty());
    assert_eq!(status["privacyMute"]["muted"], true);
    let mut replacement = healthy.clone();
    replacement.id = EntityId::new("broken");
    assert!(
        plane.insert_session(replacement).is_err(),
        "a hidden quarantined row must not be overwritten by creation"
    );
    let mut fallback = healthy.clone();
    fallback.id = EntityId::new("broken");
    let fallback_id = plane.ensure_default_session(fallback.clone()).unwrap();
    assert_eq!(fallback_id.as_str(), "broken-recovery-1");
    assert_eq!(plane.ensure_default_session(fallback).unwrap(), fallback_id);
    let original: String = injector
        .query_row(
            "SELECT document FROM sessions WHERE id = 'broken'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        original, "not json",
        "startup must preserve the original bytes"
    );
    let request = |method: &str, params: Value| JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: method.into(),
        params: Some(params),
    };
    let diagnostics = plane
        .dispatch(request("system.diagnostics", json!({})))
        .result
        .unwrap();
    assert_eq!(
        diagnostics["quarantinedSessions"],
        status["quarantinedSessions"]
    );
    let exported = plane
        .dispatch(request(
            "sessions.export",
            json!({"sessionId": "broken", "raw": true}),
        ))
        .result
        .unwrap();
    assert_eq!(exported["document"], original);
    assert!(plane
        .dispatch(request(
            "sessions.start",
            json!({"sessionId": "broken", "idempotencyKey": "never-play"})
        ))
        .error
        .is_some());
    let deleted = plane
        .dispatch(request(
            "sessions.delete",
            json!({"sessionId": "broken", "idempotencyKey": "delete"}),
        ))
        .result
        .unwrap();
    assert_eq!(deleted["deleted"], true);
    let deleted = plane
        .dispatch(request(
            "sessions.delete",
            json!({"sessionId": "invalid-domain", "idempotencyKey": "delete-domain"}),
        ))
        .result
        .unwrap();
    assert_eq!(deleted["deleted"], true);
    assert!(plane.status_snapshot().unwrap()["quarantinedSessions"]
        .as_array()
        .unwrap()
        .is_empty());
    assert_eq!(plane.get_session(&healthy.id).unwrap(), &healthy);
    drop((plane, injector));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn full_quarantined_inventory_still_allows_a_recovery_workspace() {
    let path = std::env::temp_dir().join(format!(
        "audiorouter-full-quarantine-{}.sqlite",
        std::process::id()
    ));
    let storage = Storage::open(&path).unwrap();
    let injector = rusqlite::Connection::open(&path).unwrap();
    for index in 0..audiorouter_domain::MAX_SESSIONS_GLOBAL {
        injector
            .execute(
                "INSERT INTO sessions(id, revision, document) VALUES (?1, 0, 'not json')",
                [format!("broken-{index}")],
            )
            .unwrap();
    }
    let mut plane = ControlPlane::try_with_storage("quarantine-full", storage).unwrap();
    let id = plane
        .ensure_default_session(session())
        .expect("recovery must not require a free durable session slot");
    assert!(plane.get_session(&id).is_ok());
    assert_eq!(
        plane.storage.as_ref().unwrap().count_sessions().unwrap(),
        audiorouter_domain::MAX_SESSIONS_GLOBAL
    );
    assert_eq!(
        plane.quarantined_sessions.len(),
        audiorouter_domain::MAX_SESSIONS_GLOBAL
    );
    drop((plane, injector));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn timestamped_plan_id_allocator_skips_collisions_and_bounds_exhaustion() {
    for prefix in ["startup-plan", "virtual-plan"] {
        let occupied = EntityId::new(format!("{prefix}-123-1"));
        let mut counter = 1;
        let allocated = allocate_timestamped_plan_id(
            prefix,
            123,
            &mut counter,
            |id| id == &occupied,
            "plan IDs exhausted",
        )
        .unwrap();
        assert_eq!(allocated.as_str(), format!("{prefix}-123-2"));
        assert_eq!(counter, 3);

        counter = u64::MAX;
        assert!(matches!(
            allocate_timestamped_plan_id(
                prefix,
                123,
                &mut counter,
                |_| true,
                "plan IDs exhausted",
            ),
            Err(ControlError::InvalidRequest(message)) if message == "plan IDs exhausted"
        ));
        assert_eq!(counter, u64::MAX);
    }
}

#[test]
fn counter_plan_id_allocator_skips_collisions_and_bounds_exhaustion() {
    let occupied = EntityId::new("session-import-1");
    let mut counter = 1;
    let allocated = allocate_counter_plan_id(
        "session-import",
        &mut counter,
        |id| id == &occupied,
        "plan IDs exhausted",
    )
    .unwrap();
    assert_eq!(allocated.as_str(), "session-import-2");
    assert_eq!(counter, 3);

    counter = u64::MAX;
    assert!(matches!(
        allocate_counter_plan_id(
            "session-import",
            &mut counter,
            |_| true,
            "plan IDs exhausted",
        ),
        Err(ControlError::InvalidRequest(message)) if message == "plan IDs exhausted"
    ));
    assert_eq!(counter, u64::MAX);
}

#[test]
fn persisted_plan_duration_rejects_expired_and_caps_far_future_values() {
    let maximum = Duration::from_secs(300);
    assert_eq!(remaining_persisted_plan_duration(99, 100, maximum), None);
    assert_eq!(remaining_persisted_plan_duration(100, 100, maximum), None);
    assert_eq!(
        remaining_persisted_plan_duration(101, 100, maximum),
        Some(Duration::from_secs(1))
    );
    assert_eq!(
        remaining_persisted_plan_duration(i64::MAX, 0, maximum),
        Some(maximum)
    );
    assert_eq!(
        remaining_persisted_plan_duration(i64::MIN, i64::MAX, maximum),
        None
    );
}

#[test]
fn storage_startup_restores_all_bounded_sessions() {
    let storage = Storage::open_memory().unwrap();
    for index in 0..audiorouter_domain::MAX_SESSIONS_GLOBAL {
        let mut value = session();
        value.id = EntityId::new(format!("session-{index:03}"));
        value.nodes.clear();
        value.edges.clear();
        storage.save_session(&value).unwrap();
    }

    let plane = ControlPlane::try_with_storage("paged-startup", storage).unwrap();
    let result = plane.sessions_list_page(None, 500).unwrap();
    assert_eq!(
        result["items"].as_array().unwrap().len(),
        audiorouter_domain::MAX_SESSIONS_GLOBAL
    );
    assert!(result["nextCursor"].is_null());
}

#[test]
fn ephemeral_plan_maps_bound_pending_entries_and_prune_expired_entries() {
    let mut plane = ControlPlane::default();

    for index in 0..MAX_PENDING_PLAN_RECORDS {
        let response = plane.dispatch(JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(index as u64)),
            method: "startup.plan".into(),
            params: Some(json!({ "enabled": true })),
        });
        assert!(response.result.is_some(), "startup plan {index} failed");
    }
    let startup_overflow = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(MAX_PENDING_PLAN_RECORDS as u64)),
        method: "startup.plan".into(),
        params: Some(json!({ "enabled": true })),
    });
    assert!(startup_overflow
        .error
        .as_ref()
        .is_some_and(|error| error.message.contains("too many pending startup plans")));

    for index in 0..MAX_PENDING_PLAN_RECORDS {
        let response = plane.dispatch(JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!((1000 + index) as u64)),
            method: "virtualDevices.plan".into(),
            params: Some(json!({
                "operation": {
                    "action": "create",
                    "id": "bus-pending",
                    "name": "Pending"
                }
            })),
        });
        assert!(response.result.is_some(), "virtual plan {index} failed");
    }
    let virtual_overflow = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(2000)),
        method: "virtualDevices.plan".into(),
        params: Some(json!({
            "operation": {
                "action": "create",
                "id": "bus-pending",
                "name": "Pending"
            }
        })),
    });
    assert!(virtual_overflow.error.as_ref().is_some_and(|error| error
        .message
        .contains("too many pending virtual-device plans")));

    for index in 0..MAX_PENDING_PLAN_RECORDS {
        let mut imported = session();
        imported.id = EntityId::new(format!("import-{index}"));
        let response = plane.dispatch(JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!((3000 + index) as u64)),
            method: "sessions.importPlan".into(),
            params: Some(json!({ "session": imported })),
        });
        assert!(response.result.is_some(), "import plan {index} failed");
    }
    let import_overflow = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(4000)),
        method: "sessions.importPlan".into(),
        params: Some(json!({ "session": session() })),
    });
    assert!(import_overflow.error.as_ref().is_some_and(|error| error
        .message
        .contains("too many pending session import plans")));

    let existing_startup = plane.startup_plans.keys().next().cloned().unwrap();
    plane.startup_plans.remove(&existing_startup);
    plane.startup_plans.insert(
        EntityId::new("expired-startup"),
        (true, Instant::now() - Duration::from_secs(1)),
    );
    let recovered = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(4001)),
        method: "startup.plan".into(),
        params: Some(json!({ "enabled": false })),
    });
    assert!(recovered.result.is_some());
}

#[test]
fn graph_plan_persistence_failure_rolls_back_the_in_memory_plan() {
    let path = std::env::temp_dir().join(format!(
        "audiorouter-plan-rollback-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let original = session();
    let mut plane = ControlPlane::with_storage("plan-rollback", Storage::open(&path).unwrap());
    plane.insert_session(original.clone()).unwrap();
    // A full inventory now drops its oldest plan, so make the write itself
    // fail the way a full or broken disk would.
    let injector = rusqlite::Connection::open(&path).unwrap();
    injector
        .execute_batch(
            "CREATE TRIGGER reject_plan_writes BEFORE INSERT ON graph_plans
             BEGIN SELECT RAISE(ABORT, 'injected plan write failure'); END;",
        )
        .unwrap();
    let mut candidate = original.clone();
    candidate.name = "must-not-survive".into();

    let result = plane.plan_graph(&original.id, 0, candidate);
    assert!(
        matches!(result, Err(ref error) if !matches!(error, ControlError::Store(_))),
        "{result:?}"
    );
    assert!(matches!(
        plane.commit_graph(&EntityId::new("plan-1"), 0, "rollback-check"),
        Err(ControlError::Store(
            audiorouter_domain::StoreError::PlanNotFound
        ))
    ));
    drop(injector);
    drop(plane);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn graph_plan_cleanup_failure_does_not_hide_a_durable_commit() {
    let path = std::env::temp_dir().join(format!(
        "audiorouter-plan-cleanup-{}-{}.sqlite",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let mut plane = ControlPlane::with_storage("cleanup-fault", Storage::open(&path).unwrap());
    let original = session();
    plane.insert_session(original.clone()).unwrap();
    plane.session_start(&original.id).unwrap();
    let mut candidate = original.clone();
    candidate.name = "Durably saved".into();
    let plan = plane.plan_graph(&original.id, 0, candidate).unwrap();
    let injector = rusqlite::Connection::open(&path).unwrap();
    injector.execute_batch("CREATE TRIGGER reject_plan_cleanup BEFORE DELETE ON graph_plans BEGIN SELECT RAISE(ABORT, 'injected cleanup failure'); END;").unwrap();
    let request = |key: &str| JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: "graph.commit".into(),
        params: Some(json!({"planId": plan, "baseRevision": 0, "idempotencyKey": key})),
    };
    let response = plane.dispatch(request("cleanup-commit"));
    assert!(response.error.is_none(), "{response:?}");
    assert_eq!(response.result.unwrap()["revision"], 1);
    assert_eq!(
        plane.get_session(&original.id).unwrap().name,
        "Durably saved"
    );
    let events = plane.events.since(0, 100).unwrap();
    assert!(events
        .iter()
        .any(|event| event.category == "graph.committed"));
    assert!(events
        .iter()
        .any(|event| event.category == "runtime.activated"));
    let versions = plane
        .dispatch(JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(2)),
            method: "graph.versions".into(),
            params: Some(json!({"sessionId": original.id})),
        })
        .result
        .unwrap();
    assert!(versions["items"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["revision"] == 1 && item["savedAtMs"].as_u64().is_some()));
    assert!(
        injector
            .query_row(
                "SELECT COUNT(*) FROM graph_plans WHERE id = ?1",
                [plan.as_str()],
                |row| row.get::<_, i64>(0)
            )
            .unwrap()
            > 0
    );
    assert!(plane.dispatch(request("cleanup-commit")).error.is_none());
    assert!(plane.dispatch(request("cleanup-other-key")).error.is_some());
    assert_eq!(plane.get_session(&original.id).unwrap().revision, 1);
    drop(injector);
    drop(plane);
    std::fs::remove_file(path).unwrap();
}

#[test]
fn graph_commit_storage_failure_restores_plan_for_exactly_once_retry() {
    let path = std::env::temp_dir().join(format!(
        "audiorouter-graph-commit-fault-{}.sqlite",
        std::process::id()
    ));
    match std::fs::remove_file(&path) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => panic!("failed to remove stale graph commit test database: {error}"),
    }
    let storage = Storage::open(&path).unwrap();
    let original = session();
    let mut plane = ControlPlane::with_storage("graph-commit-fault", storage);
    plane.insert_session(original.clone()).unwrap();
    let mut candidate = original.clone();
    candidate.name = "retry-after-disk-recovers".into();
    let plan = plane.plan_graph(&original.id, 0, candidate).unwrap();

    // Fail the durable session update after GraphStore has accepted the plan.
    // A second connection keeps fault injection outside production APIs.
    let injector = rusqlite::Connection::open(&path).unwrap();
    injector
        .execute_batch(
            "CREATE TRIGGER reject_graph_commit BEFORE UPDATE ON sessions
             BEGIN SELECT RAISE(ABORT, 'injected graph commit write failure'); END;",
        )
        .unwrap();

    let failed = plane.commit_graph(&plan, 0, "graph-commit-retry");
    assert!(
        matches!(failed, Err(ControlError::Storage(_))),
        "injected persistence failure must be returned as storageFailure: {failed:?}"
    );
    let current = plane.get_session(&original.id).unwrap();
    assert_eq!(current.revision, 0);
    assert_eq!(current.name, original.name);
    assert_eq!(
        injector
            .query_row(
                "SELECT COUNT(*) FROM operation_journal WHERE idempotency_key = ?1",
                ["graph-commit-retry"],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
        0
    );

    injector
        .execute_batch("DROP TRIGGER reject_graph_commit;")
        .unwrap();
    let recovered = plane
        .commit_graph(&plan, 0, "graph-commit-retry")
        .expect("the restored plan and idempotency key remain retryable");
    assert_eq!(recovered["revision"], 1);
    assert_eq!(recovered["idempotentReplay"], false);
    assert_eq!(
        plane.get_session(&original.id).unwrap().name,
        "retry-after-disk-recovers"
    );
    assert_eq!(
        injector
            .query_row(
                "SELECT COUNT(*) FROM operation_journal WHERE idempotency_key = ?1",
                ["graph-commit-retry"],
                |row| row.get::<_, i64>(0),
            )
            .unwrap(),
        1
    );
    drop(injector);
    drop(plane);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn storage_backed_control_persists_session_and_commit() {
    let storage = Storage::open_memory().unwrap();
    let mut plane = ControlPlane::with_storage("persistent-test", storage);
    let original = session();
    plane.insert_session(original.clone()).unwrap();
    let mut candidate = original.clone();
    candidate.name = "persisted-change".into();
    let plan = plane.plan_graph(&original.id, 0, candidate).unwrap();
    let result = plane.commit_graph(&plan, 0, "persist-op").unwrap();
    assert_eq!(plane.get_session(&original.id).unwrap().revision, 1);
    assert!(result["revision"] == 1);
}

#[test]
fn operations_get_returns_durable_commit_outcome() {
    let storage = Storage::open_memory().unwrap();
    let mut plane = ControlPlane::with_storage("operation-test", storage);
    let original = session();
    plane.insert_session(original.clone()).unwrap();
    let mut candidate = original.clone();
    candidate.name = "operation-change".into();
    let plan = plane.plan_graph(&original.id, 0, candidate).unwrap();
    plane.commit_graph(&plan, 0, "operation-id").unwrap();
    let response = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(13)),
        method: "operations.get".into(),
        params: Some(json!({ "operationId": "operation-id" })),
    });
    let result = response.result.unwrap();
    assert_eq!(result["status"], "completed");
    assert_eq!(result["durable"], true);
    assert_eq!(result["revision"], 1);
    assert_eq!(result["result"]["revision"], 1);
}

/// `operations.get` as `client`, through the same entry point the pipe uses.
fn operation_get_as(plane: &mut ControlPlane, client: &str, operation_id: &str) -> JsonRpcResponse {
    plane.dispatch_authorized_for_client(
        JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!("get")),
            method: "operations.get".into(),
            params: Some(json!({ "operationId": operation_id })),
        },
        client,
        &ClientGrant::for_role(ClientRole::Operator),
    )
}

/// STO-6: the journal key embeds the method name, and `operations.get` had a
/// hand-kept list of 17 methods to guess it from. Every method that journals
/// a result must be found, so this walks `API_METHODS` rather than a list.
#[test]
fn operations_get_finds_a_journaled_operation_of_every_api_method() {
    let storage = Storage::open_memory().unwrap();
    let mut plane = ControlPlane::with_storage("operation-every-method", storage);
    let mut missing = Vec::new();
    for (index, spec) in API_METHODS.iter().enumerate() {
        let operation_id = format!("operation-{index}");
        let key = format!("client-a\0{}\0{operation_id}", spec.name);
        plane
            .storage
            .as_ref()
            .unwrap()
            .journal_commit_with_hash(&key, spec.name, "{\"done\":true}", 0, "hash")
            .unwrap();
        let response = operation_get_as(&mut plane, "client-a", &operation_id);
        match response.result {
            Some(result) if result["status"] == "completed" && result["operation"] == spec.name => {
            }
            _ => missing.push(spec.name),
        }
        // Another client must still never read it.
        assert!(
            operation_get_as(&mut plane, "client-b", &operation_id)
                .result
                .is_none(),
            "{} leaked to another client",
            spec.name
        );
    }
    assert!(
        missing.is_empty(),
        "operations.get cannot find these methods' operations: {missing:?}"
    );
}

/// A long operation ID that fits the journal limit under a short method name
/// must not fail because a longer method name makes its candidate key too
/// long for storage to even look up: that candidate is hashed (Q4.1), as it
/// would be if it had been stored, so the lookup is never an error.
#[test]
fn operations_get_finds_an_exact_limit_key_and_hashes_longer_candidates() {
    let mut plane = ControlPlane::with_storage("operation-long", Storage::open_memory().unwrap());
    let limit = audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES;
    let prefix = "client-a\0sessions.stop\0";
    let operation_id = "k".repeat(limit - prefix.len());
    let key = format!("{prefix}{operation_id}");
    assert_eq!(key.len(), limit);
    let longest = API_METHODS
        .iter()
        .map(|spec| spec.name.len())
        .max()
        .unwrap();
    assert!(
        "client-a\0".len() + longest + 1 + operation_id.len() > limit,
        "the longest method name must overflow for this test to mean anything"
    );
    plane
        .storage
        .as_ref()
        .unwrap()
        .journal_commit_with_hash(&key, "sessions.stop", "{}", 0, "hash")
        .unwrap();
    let response = operation_get_as(&mut plane, "client-a", &operation_id);
    assert_eq!(
        response.result.expect("found")["operation"],
        "sessions.stop"
    );
    // An ID that no method could have journaled is simply not found.
    let missing = operation_get_as(&mut plane, "client-a", &"z".repeat(limit));
    assert_eq!(missing.error.expect("not found").code, -32602);
}

/// Q4.1 hashes a scoped key whose readable form passes the journal limit, and
/// STO-6 built `operations.get`/`operations.cancel` candidates without that
/// rule and skipped the over-long ones, so a completed operation with a long
/// key was "not found". Both ends go through `ControlPlane::dispatch`.
#[test]
fn operations_get_and_cancel_find_an_operation_stored_under_a_hashed_key() {
    let mut plane = ControlPlane::with_storage("operation-hashed", Storage::open_memory().unwrap());
    let grant = ClientGrant::for_role(ClientRole::Operator);
    let send = |plane: &mut ControlPlane, client: &str, method: &str, params: Value| {
        plane.dispatch_authorized_for_client(
            JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: method.into(),
                params: Some(params),
            },
            client,
            &grant,
        )
    };
    let limit = audiorouter_storage::MAX_IDEMPOTENCY_KEY_BYTES;
    // The longest key the schemas allow: with the client and method scope in
    // front it cannot be stored readable, so it is stored as a digest.
    let long_key = "h".repeat(limit);
    assert!(
        format!("client-a\0toolPresets.save\0{long_key}").len() > limit,
        "the scoped key must exceed the journal limit for this test to mean anything"
    );
    let saved = send(
        &mut plane,
        "client-a",
        "toolPresets.save",
        json!({
            "kind": "gain",
            "name": "Quiet",
            "parameters": {"gainDb": -6.0},
            "idempotencyKey": long_key
        }),
    );
    assert!(saved.error.is_none(), "{:?}", saved.error);

    let found = send(
        &mut plane,
        "client-a",
        "operations.get",
        json!({ "operationId": long_key }),
    );
    let found = found
        .result
        .unwrap_or_else(|| panic!("operations.get said {:?}", found.error));
    assert_eq!(found["status"], "completed");
    assert_eq!(found["operation"], "toolPresets.save");
    assert_eq!(found["durable"], true);

    // Another client must still never read it, hashed or not.
    assert!(send(
        &mut plane,
        "client-b",
        "operations.get",
        json!({ "operationId": long_key })
    )
    .result
    .is_none());

    let cancel = send(
        &mut plane,
        "client-a",
        "operations.cancel",
        json!({ "operationId": long_key, "idempotencyKey": "cancel-hashed" }),
    );
    assert_eq!(
        cancel.result.expect("cancel found the operation")["reason"],
        "alreadyCompleted"
    );
    let unknown = send(
        &mut plane,
        "client-a",
        "operations.cancel",
        json!({ "operationId": "n".repeat(limit), "idempotencyKey": "cancel-unknown" }),
    );
    assert_eq!(unknown.error.expect("not found").code, -32602);
}

/// The same defect through real handlers: methods the old list omitted,
/// dispatched as a client, then looked up by the key the caller sent.
#[test]
fn operations_get_finds_what_task_and_lifecycle_methods_just_did() {
    let storage = Storage::open_memory().unwrap();
    let mut plane = ControlPlane::with_storage("operation-real-methods", storage);
    let grant = ClientGrant::for_role(ClientRole::Operator);
    let original = session();
    plane.insert_session(original.clone()).unwrap();
    let calls = [
        (
            "sessions.active.set",
            json!({ "sessionId": original.id.as_str(), "idempotencyKey": "op-active" }),
        ),
        (
            "toolPresets.save",
            json!({ "kind": "gain", "name": "Quiet", "parameters": {"gainDb": -6.0}, "idempotencyKey": "op-preset" }),
        ),
        (
            "system.osTransition",
            json!({ "transition": "sleep", "idempotencyKey": "op-sleep" }),
        ),
    ];
    for (method, params) in calls {
        let key = params["idempotencyKey"].as_str().unwrap().to_owned();
        let done = plane.dispatch_authorized_for_client(
            JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: method.into(),
                params: Some(params),
            },
            "client-a",
            &grant,
        );
        assert!(done.error.is_none(), "{method}: {:?}", done.error);
        let found = operation_get_as(&mut plane, "client-a", &key);
        let result = found
            .result
            .unwrap_or_else(|| panic!("{method}: operations.get said {:?}", found.error));
        assert_eq!(result["status"], "completed", "{method}");
        assert_eq!(result["operation"], method);
        assert_eq!(result["durable"], true, "{method}");
    }
}

#[test]
fn operations_cancel_recognises_an_operation_of_a_method_the_old_list_missed() {
    let mut plane = ControlPlane::with_storage("operation-cancel", Storage::open_memory().unwrap());
    let grant = ClientGrant::for_role(ClientRole::Operator);
    let send = |plane: &mut ControlPlane, method: &str, params: Value| {
        plane.dispatch_authorized_for_client(
            JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: method.into(),
                params: Some(params),
            },
            "client-a",
            &grant,
        )
    };
    let sleep = send(
        &mut plane,
        "system.osTransition",
        json!({ "transition": "sleep", "idempotencyKey": "sleep-key" }),
    );
    assert!(sleep.error.is_none(), "{:?}", sleep.error);
    let cancel = send(
        &mut plane,
        "operations.cancel",
        json!({ "operationId": "sleep-key", "idempotencyKey": "cancel-key" }),
    );
    assert_eq!(
        cancel.result.expect("a result")["reason"],
        "alreadyCompleted"
    );
}

#[test]
fn operations_get_returns_live_memory_outcome_without_claiming_durability() {
    let mut plane = ControlPlane::default();
    let original = session();
    plane.insert_session(original.clone()).unwrap();
    let mut candidate = original.clone();
    candidate.name = "memory-operation".into();
    let plan = plane.plan_graph(&original.id, 0, candidate).unwrap();
    plane.commit_graph(&plan, 0, "memory-operation-id").unwrap();
    let response = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(14)),
        method: "operations.get".into(),
        params: Some(json!({ "operationId": "memory-operation-id" })),
    });
    let result = response.result.unwrap();
    assert_eq!(result["status"], "completed");
    assert_eq!(result["durable"], false);
    assert_eq!(result["result"]["revision"], 1);
}

#[test]
fn memory_operation_retention_evicts_in_insertion_order() {
    let mut plane = ControlPlane::default();
    for index in 0..=MAX_MEMORY_OPERATION_OUTCOMES {
        plane.remember_operation_outcome(
            &format!("operation-{index}"),
            json!({ "index": index }),
            "test.operation",
            None,
        );
    }
    assert!(!plane.operation_outcomes.contains_key("operation-0"));
    assert!(plane.operation_outcomes.contains_key("operation-1"));
    assert!(plane
        .operation_outcomes
        .contains_key(&format!("operation-{MAX_MEMORY_OPERATION_OUTCOMES}")));
    assert_eq!(plane.operation_order.len(), MAX_MEMORY_OPERATION_OUTCOMES);
}

#[test]
fn lifetime_operation_keys_stay_bounded_by_the_journal_capacity() {
    let mut plane = ControlPlane::default();
    let limit = audiorouter_storage::TOTAL_OPERATION_JOURNAL_CAPACITY;
    for index in 0..limit {
        plane.remember_operation_outcome(&format!("key-{index}"), json!({}), "test", None);
    }
    // Entering the revoke reserve must not make a key still in the current
    // journal look like it came from an earlier backend instance.
    assert!(plane.lifetime_operations.contains("key-0"));
    for index in limit..limit + 10 {
        plane.remember_operation_outcome(&format!("key-{index}"), json!({}), "test", None);
    }
    // A repeated key must not take a second slot.
    plane.remember_operation_outcome(&format!("key-{limit}"), json!({}), "test", None);
    assert_eq!(plane.lifetime_operations.len(), limit);
    assert_eq!(plane.lifetime_operation_order.len(), limit);
    assert!(!plane.lifetime_operations.contains("key-9"));
    assert!(plane.lifetime_operations.contains("key-10"));
}

#[test]
fn operations_cancel_reports_completed_operations_without_undoing_them() {
    let mut plane = ControlPlane::default();
    let original = session();
    plane.insert_session(original.clone()).unwrap();
    let mut candidate = original.clone();
    candidate.name = "cancel-check".into();
    let plan = plane.plan_graph(&original.id, 0, candidate).unwrap();
    plane.commit_graph(&plan, 0, "cancel-check-key").unwrap();
    let missing_key = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(15)),
        method: "operations.cancel".into(),
        params: Some(json!({ "operationId": "cancel-check-key" })),
    });
    assert_eq!(missing_key.error.unwrap().code, -32602);
    let response = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(16)),
        method: "operations.cancel".into(),
        params: Some(json!({
            "operationId": "cancel-check-key",
            "idempotencyKey": "cancel-request-key"
        })),
    });
    let result = response.result.unwrap();
    assert_eq!(result["status"], "completed");
    assert_eq!(result["cancelled"], false);
    assert_eq!(result["reason"], "alreadyCompleted");
    assert_eq!(plane.get_session(&original.id).unwrap().revision, 1);
}

#[test]
fn durable_commit_replays_before_plan_lookup_after_restart() {
    let path = std::env::temp_dir().join(format!(
        "audiorouter-idempotency-restart-{}.sqlite",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let original = session();
    let mut first = ControlPlane::with_storage("first", Storage::open(&path).unwrap());
    first.insert_session(original.clone()).unwrap();
    let mut candidate = original.clone();
    candidate.name = "durable-change".into();
    let plan = first.plan_graph(&original.id, 0, candidate).unwrap();
    first.commit_graph(&plan, 0, "restart-key").unwrap();
    drop(first);

    let mut second = ControlPlane::with_storage("second", Storage::open(&path).unwrap());
    let replay = second.commit_graph(&plan, 0, "restart-key").unwrap();
    assert_eq!(replay["idempotentReplay"], true);
    assert_eq!(replay["revision"], 1);
    let _ = std::fs::remove_file(path);
}

#[test]
fn durable_uncommitted_plan_survives_control_restart() {
    let path = std::env::temp_dir().join(format!(
        "audiorouter-plan-restart-{}.sqlite",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let original = session();
    let mut first = ControlPlane::with_storage("first", Storage::open(&path).unwrap());
    first.insert_session(original.clone()).unwrap();
    let mut candidate = original.clone();
    candidate.name = "survives-restart".into();
    let plan = first.plan_graph(&original.id, 0, candidate).unwrap();
    drop(first);

    let mut second = ControlPlane::with_storage("second", Storage::open(&path).unwrap());
    let committed = second.commit_graph(&plan, 0, "restart-plan-key").unwrap();
    assert_eq!(committed["revision"], 1);
    assert_eq!(committed["idempotentReplay"], false);
    assert_eq!(
        second
            .dispatch(JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(15)),
                method: "sessions.get".into(),
                params: Some(json!({ "sessionId": "session" })),
            })
            .result
            .unwrap()["name"],
        "survives-restart"
    );
    let _ = std::fs::remove_file(path);
}

#[test]
fn durable_graph_commit_rechecks_current_plugin_scan() {
    let path = std::env::temp_dir().join(format!(
        "audiorouter-plugin-recheck-{}.sqlite",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let mut original = session();
    original.nodes.truncate(1);
    original.edges.clear();
    original.nodes[0].kind = NodeKind::Plugin;
    original.nodes[0].parameters = serde_json::from_value(json!({
        "path": "C:\\VST3\\x.vst3",
        "format": "vst3",
        "classId": "41347FD6FED64094AFBB12B7DBA1D441",
        "fingerprint": "a".repeat(64),
    }))
    .unwrap();

    let mut first = ControlPlane::with_storage("first", Storage::open(&path).unwrap());
    first.plugin_inventories.insert(
        "C:\\VST3".into(),
        json!({ "entries": [{
            "path": "C:\\VST3\\x.vst3",
            "identity": { "format": "vst3", "sha256": "a".repeat(64) },
        }] }),
    );
    first.insert_session(original.clone()).unwrap();
    let mut candidate = original.clone();
    candidate.name = "durable-plugin-change".into();
    let plan = first.plan_graph(&original.id, 0, candidate).unwrap();
    drop(first);

    // Reopening loses the in-memory scan inventory, so the durable commit
    // path must re-run the same current-scan validation as an in-memory plan.
    let mut second = ControlPlane::with_storage("second", Storage::open(&path).unwrap());
    let response = second.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: "graph.commit".into(),
        params: Some(json!({
            "planId": plan,
            "baseRevision": 0,
            "idempotencyKey": "durable-plugin-recheck",
        })),
    });
    let error = response.error.expect("the stale plugin plan is refused");
    assert!(
        error.message.contains("current explicit scan result"),
        "{}",
        error.message
    );
    assert_eq!(second.get_session(&original.id).unwrap().revision, 0);
    assert_eq!(second.get_session(&original.id).unwrap().name, "test");
    let _ = std::fs::remove_file(&path);
}

#[test]
fn restart_does_not_reuse_a_durable_graph_plan_id() {
    let path = std::env::temp_dir().join(format!(
        "audiorouter-plan-id-restart-{}.sqlite",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let original = session();
    let mut first = ControlPlane::with_storage("first", Storage::open(&path).unwrap());
    first.insert_session(original.clone()).unwrap();
    let first_plan = first.plan_graph(&original.id, 0, original.clone()).unwrap();
    assert_eq!(first_plan.as_str(), "plan-1");
    drop(first);

    let mut second = ControlPlane::with_storage("second", Storage::open(&path).unwrap());
    let mut candidate = original.clone();
    candidate.name = "second-plan".into();
    let second_plan = second.plan_graph(&original.id, 0, candidate).unwrap();
    assert_eq!(second_plan.as_str(), "plan-2");
    let storage = second.storage.as_ref().unwrap();
    assert_eq!(
        storage
            .load_graph_plan("plan-1")
            .unwrap()
            .unwrap()
            .candidate
            .name,
        "test"
    );
    assert_eq!(
        storage
            .load_graph_plan("plan-2")
            .unwrap()
            .unwrap()
            .candidate
            .name,
        "second-plan"
    );
    let _ = std::fs::remove_file(path);
}

#[test]
fn corrupt_database_error_has_non_retryable_recovery_code() {
    let response = application_error_response(
        Some(json!(1)),
        ControlError::CorruptDatabase("integrity check failed".into()),
    );
    let error = response.error.unwrap();
    let data = error.data.unwrap();
    assert_eq!(data["code"], "corruptDatabase");
    assert_eq!(data["retryable"], false);
}

#[test]
fn storage_error_mapping_does_not_leak_os_paths() {
    let mapped = storage_error(StorageError::Io(std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        r"C:\private\recordings\secret.wav",
    )));
    assert_eq!(
        mapped,
        ControlError::Storage("storage I/O operation failed".into())
    );
    let response = application_error_response(Some(json!(1)), mapped);
    let message = response.error.unwrap().message;
    assert!(!message.contains("secret.wav"));
    assert!(!message.contains("C:\\private"));
}
