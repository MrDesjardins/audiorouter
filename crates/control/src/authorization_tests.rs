//! Tests for `authorization.rs`.

use super::*;
use crate::test_support::*;

#[test]
fn mutation_rate_limiter_enforces_burst_and_refill_rate() {
    let mut limiter = MutationRateLimiter::default();
    let start = Instant::now();
    for _ in 0..40 {
        assert!(limiter.allow_at("client", start).is_ok());
    }
    assert_eq!(limiter.allow_at("client", start), Err(50));
    assert!(limiter
        .allow_at("client", start + std::time::Duration::from_millis(50))
        .is_ok());
}

#[test]
fn mutation_rate_limiter_bounds_distinct_client_retention() {
    let mut limiter = MutationRateLimiter::default();
    let start = Instant::now();
    for index in 0..MAX_MUTATION_BUCKETS {
        assert!(limiter.allow_at(&format!("client-{index}"), start).is_ok());
    }
    assert_eq!(limiter.buckets.len(), MAX_MUTATION_BUCKETS);
    assert_eq!(limiter.allow_at("new-client", start), Err(1_000));

    let after_retention = start + MUTATION_BUCKET_RETENTION + Duration::from_millis(1);
    assert!(limiter.allow_at("new-client", after_retention).is_ok());
    assert!(limiter.buckets.len() <= MAX_MUTATION_BUCKETS);
}

#[test]
fn authenticated_dispatch_returns_rate_limit_metadata() {
    let mut plane = ControlPlane::default();
    let original = session_without_devices();
    plane.insert_session(original).unwrap();
    let grant = ClientGrant::for_role(ClientRole::Operator);
    let request = || JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: "session.start".into(),
        params: Some(json!({
            "sessionId": "session",
            "idempotencyKey": "rate-limit-start"
        })),
    };
    for _ in 0..40 {
        assert!(plane
            .dispatch_authorized_for_client(request(), "client", &grant)
            .result
            .is_some());
    }
    let response = plane.dispatch_authorized_for_client(request(), "client", &grant);
    assert_eq!(response.error.as_ref().unwrap().code, -32000);
    let data = response.error.as_ref().unwrap().data.as_ref().unwrap();
    assert_eq!(data["code"], "rateLimited");
    let retry_after_ms = data["retryAfterMs"].as_u64().unwrap();
    assert!((1..=50).contains(&retry_after_ms));
    assert_eq!(data["retryable"], true);
}

#[test]
fn dispatch_rejects_parameters_outside_discovered_schema() {
    let mut plane = ControlPlane::default();
    let response = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: "sessions.list".into(),
        params: Some(json!({ "unexpected": true })),
    });
    assert_eq!(response.error.unwrap().code, -32602);

    let response = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(8)),
        method: "events.subscribe".into(),
        params: Some(json!({ "categories": ["not-a-real-event"] })),
    });
    assert_eq!(response.error.unwrap().code, -32602);

    let response = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(2)),
        method: "devices.list".into(),
        params: Some(json!([])),
    });
    assert_eq!(response.error.unwrap().code, -32602);
}

#[test]
fn dispatch_rejects_overdeep_and_oversized_parameter_values() {
    let mut nested = json!("leaf");
    for _ in 0..=MAX_CONTROL_VALUE_DEPTH {
        nested = json!({ "nested": nested });
    }
    let mut plane = ControlPlane::default();
    let response = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: "sessions.list".into(),
        params: Some(nested),
    });
    assert_eq!(response.error.unwrap().code, -32602);

    let response = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(2)),
        method: "sessions.list".into(),
        params: Some(json!({ "cursor": "x".repeat(MAX_CONTROL_STRING_BYTES + 1) })),
    });
    assert_eq!(response.error.unwrap().code, -32602);

    let response = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(3)),
        method: "sessions.list".into(),
        params: Some(json!({ "values": vec![json!(null); MAX_CONTROL_VALUE_COUNT] })),
    });
    assert_eq!(response.error.unwrap().code, -32602);
}

#[test]
fn nullable_optional_parameters_are_treated_as_omitted() {
    let mut plane = ControlPlane::default();
    let mut source = session();
    source.id = EntityId::new("source");
    plane.insert_session(source).unwrap();
    let response = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(7)),
        method: "sessions.duplicate".into(),
        params: Some(json!({
            "sourceSessionId": "source",
            "sessionId": "copy",
            "name": null,
            "idempotencyKey": "duplicate-null-name"
        })),
    });
    assert!(response.result.is_some());
    let response = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(8)),
        method: "sessions.list".into(),
        params: Some(json!({ "cursor": null })),
    });
    assert!(response.result.is_some());
}

#[test]
fn client_enrollment_api_lists_authorizes_and_revokes() {
    let mut plane = ControlPlane::default();
    let grant = ClientGrant::with_scopes([PermissionScope::DeviceAdministration]);
    let authorize = plane.dispatch_authorized(
        JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(10)),
            method: "clients.authorize".into(),
            params: Some(json!({
                "clientId": "desktop",
                "role": "editor",
                "idempotencyKey": "authorize-desktop-1"
            })),
        },
        &grant,
    );
    assert_eq!(authorize.result.unwrap()["revoked"], false);
    let listed = plane.dispatch(JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(11)),
        method: "clients.list".into(),
        params: None,
    });
    assert_eq!(
        listed.result.unwrap(),
        json!([{
            "clientId": "desktop", "role": "editor", "revoked": false, "allowRecording": false
        }])
    );
    let revoked = plane.dispatch_authorized(
        JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(12)),
            method: "clients.revoke".into(),
            params: Some(json!({
                "clientId": "desktop",
                "idempotencyKey": "revoke-desktop-1"
            })),
        },
        &grant,
    );
    assert_eq!(revoked.result.unwrap()["changed"], true);
    let oversized = "x".repeat(audiorouter_domain::MAX_ENTITY_ID_BYTES + 1);
    assert!(plane
        .enroll_client(oversized.clone(), ClientRole::Observer)
        .is_err());
    assert!(plane.revoke_client(&oversized).is_err());
}

#[test]
fn stale_enrollment_submissions_and_replayed_permissions_never_restore_grants() {
    let path = std::env::temp_dir().join(format!(
        "audiorouter-stale-enrollment-{}.sqlite",
        std::process::id()
    ));
    let owner =
        ClientGrant::with_scopes([PermissionScope::Read, PermissionScope::DeviceAdministration]);
    let call = |plane: &mut ControlPlane, method: &str, params: Value| {
        plane.dispatch_authorized(
            JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: method.into(),
                params: Some(params),
            },
            &owner,
        )
    };
    let list = |plane: &mut ControlPlane| {
        call(
            plane,
            "clients.list",
            json!({"includeEnrollmentVersion": true}),
        )
        .result
        .unwrap()[0]
            .clone()
    };
    let error = |response: JsonRpcResponse| response.error.unwrap().data.unwrap()["code"].clone();
    for durable in [false, true] {
        let mut first = if durable {
            ControlPlane::with_storage("first-owner", Storage::open(&path).unwrap())
        } else {
            ControlPlane::default()
        };
        let mut second = durable
            .then(|| ControlPlane::with_storage("second-owner", Storage::open(&path).unwrap()));
        let mut create = json!({ "clientId": "assistant", "role": "operator", "allowRecording": true,
                            "expectedEnrollmentVersion": null, "idempotencyKey": "create" });
        let granted = call(&mut first, "clients.authorize", create.clone())
            .result
            .unwrap();
        let active = list(&mut first);
        let version = &active["enrollmentVersion"];
        assert!(version.is_string());
        let legacy_row = json!({"clientId": "assistant", "role": "operator", "revoked": false, "allowRecording": true});
        for params in [json!({}), json!({"includeEnrollmentVersion": false})] {
            assert_eq!(
                call(&mut first, "clients.list", params).result,
                Some(json!([legacy_row]))
            );
        }
        assert_eq!(
            call(
                &mut first,
                "clients.list",
                json!({"includeEnrollmentVersion": "true"})
            )
            .error
            .unwrap()
            .code,
            -32602
        );

        let mut unguarded = create.clone();
        unguarded
            .as_object_mut()
            .unwrap()
            .remove("expectedEnrollmentVersion");
        assert_eq!(
            error(call(
                second.as_mut().unwrap_or(&mut first),
                "clients.authorize",
                unguarded
            )),
            "idempotencyConflict"
        );
        let revoke = json!({ "clientId": "assistant", "idempotencyKey": "revoke" });
        let revoked = call(
            second.as_mut().unwrap_or(&mut first),
            "clients.revoke",
            revoke.clone(),
        )
        .result
        .unwrap();
        let current = list(&mut first);
        assert_eq!(current["revoked"], true);
        assert_eq!(current["allowRecording"], false);
        assert!(current["enrollmentVersion"].is_string());
        assert_ne!(&current["enrollmentVersion"], version);

        // A replay of the old success returns its historical result; it may
        // neither write a grant nor replace the new enrollment version.
        assert_eq!(
            call(
                second.as_mut().unwrap_or(&mut first),
                "clients.authorize",
                create.clone()
            )
            .result,
            Some(granted)
        );
        create["idempotencyKey"] = json!("stale-form");
        assert_eq!(
            error(call(&mut first, "clients.authorize", create.clone())),
            "revisionConflict"
        );
        create["expectedEnrollmentVersion"] = version.clone();
        assert_eq!(
            error(call(&mut first, "clients.authorize", create.clone())),
            "revisionConflict"
        );
        assert!(first.grant_for_client("assistant").unwrap().is_none());
        assert_eq!(list(&mut first), current);

        // A fresh version allows deliberate renewal, including to the same
        // role, and the rejected requests did not reserve the key.
        create["expectedEnrollmentVersion"] = current["enrollmentVersion"].clone();
        create["allowRecording"] = json!(false);
        assert!(call(&mut first, "clients.authorize", create)
            .result
            .is_some());
        assert_eq!(
            call(
                second.as_mut().unwrap_or(&mut first),
                "clients.revoke",
                revoke
            )
            .result,
            Some(revoked)
        );
        let renewed = list(&mut first);
        assert_eq!(renewed["revoked"], false);
        assert_eq!(renewed["allowRecording"], false);
        assert_ne!(&renewed["enrollmentVersion"], version);
        assert_ne!(renewed["enrollmentVersion"], current["enrollmentVersion"]);
    }
    std::fs::remove_file(path).unwrap();
}

/// Owner decision 2026-11-22 (option b): data AudioRouter already stored is
/// readable by every enrolled role; changing recordings and running plugin
/// code still need the scopes no MCP role holds.
#[test]
fn stored_recording_and_plugin_reads_need_only_read_and_writes_keep_their_scope() {
    let scope = |method: &str| {
        audiorouter_domain::API_METHODS
            .iter()
            .find(|spec| spec.name == method)
            .unwrap_or_else(|| panic!("{method} is a public method"))
            .permission
    };
    for method in [
        "recordings.list",
        "recordings.get",
        "recorders.list",
        "plugins.list",
        "plugins.inventory",
    ] {
        assert_eq!(scope(method), PermissionScope::Read, "{method}");
    }
    for role in [
        ClientRole::Observer,
        ClientRole::Editor,
        ClientRole::Operator,
    ] {
        let grant = ClientGrant::for_role(role);
        for method in ["recordings.list", "recorders.list", "plugins.inventory"] {
            assert!(grant.allows(scope(method)), "{role:?} reads {method}");
        }
    }
    for method in [
        "recorders.startRecording",
        "recorders.stopRecording",
        "recordings.setMetadata",
        "recordings.rename",
    ] {
        assert_eq!(scope(method), PermissionScope::Record, "{method}");
    }
    for method in ["plugins.buses", "plugins.programs", "plugins.prepareUpdate"] {
        assert_eq!(scope(method), PermissionScope::PluginScan, "{method}");
    }
    // Through the dispatcher, an Observer gets a real answer, not a refusal.
    let mut plane = ControlPlane::default();
    for method in ["recordings.list", "recorders.list", "plugins.inventory"] {
        let response = plane.dispatch_authorized(
            JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: method.into(),
                params: Some(json!({})),
            },
            &ClientGrant::for_role(ClientRole::Observer),
        );
        let refused = response
            .error
            .as_ref()
            .and_then(|error| error.data.as_ref())
            .is_some_and(|data| data["code"] == "permissionDenied");
        assert!(!refused, "{method}: {:?}", response.error);
    }
}

#[test]
fn a_permission_refusal_reports_the_scope_it_required() {
    let mut plane = ControlPlane::default();
    let response = plane.dispatch_authorized(
        JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "nativeEndpoints.prepare".into(),
            params: Some(json!({})),
        },
        &ClientGrant::for_role(ClientRole::Observer),
    );
    let data = response.error.expect("refused").data.expect("error data");
    assert_eq!(data["code"], "permissionDenied");
    assert_eq!(data["permissionScope"], "deviceAdministration");
}

#[test]
fn a_client_cannot_revoke_its_own_access_but_can_revoke_another() {
    let mut plane = ControlPlane::default();
    let grant = ClientGrant::with_scopes([PermissionScope::DeviceAdministration]);
    plane.enroll_client("window", ClientRole::Operator).unwrap();
    plane.enroll_client("helper", ClientRole::Observer).unwrap();
    let revoke = |plane: &mut ControlPlane, target: &str, key: &str| {
        plane.dispatch_authorized_for_client(
            JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: "clients.revoke".into(),
                params: Some(json!({ "clientId": target, "idempotencyKey": key })),
            },
            "window",
            &grant,
        )
    };
    let own = revoke(&mut plane, "window", "revoke-own");
    assert_eq!(own.error.unwrap().data.unwrap()["code"], "permissionDenied");
    assert!(plane.grant_for_client("window").unwrap().is_some());
    let other = revoke(&mut plane, "helper", "revoke-helper");
    assert_eq!(other.result.unwrap()["changed"], true);
}

#[test]
fn authorized_idempotency_keys_are_scoped_to_client_and_method() {
    let mut plane =
        ControlPlane::with_storage("scoped-idempotency", Storage::open_memory().unwrap());
    let original = session();
    plane.insert_session(original.clone()).unwrap();
    let grant = ClientGrant::for_role(ClientRole::Editor);
    let same_key = "shared-client-key";

    let mut first_candidate = original.clone();
    first_candidate.name = "first-client-change".into();
    let first_plan = plane.plan_graph(&original.id, 0, first_candidate).unwrap();
    let first = plane.dispatch_authorized_for_client(
        JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "graph.commit".into(),
            params: Some(json!({
                "planId": first_plan,
                "baseRevision": 0,
                "idempotencyKey": same_key
            })),
        },
        "client-a",
        &grant,
    );
    assert_eq!(first.result.unwrap()["revision"], 1);

    let committed = plane.get_session(&original.id).unwrap().clone();
    let mut second_candidate = committed.clone();
    second_candidate.name = "second-client-change".into();
    let second_plan = plane.plan_graph(&original.id, 1, second_candidate).unwrap();
    let second = plane.dispatch_authorized_for_client(
        JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(2)),
            method: "graph.commit".into(),
            params: Some(json!({
                "planId": second_plan,
                "baseRevision": 1,
                "idempotencyKey": same_key
            })),
        },
        "client-b",
        &grant,
    );
    assert_eq!(second.result.unwrap()["revision"], 2);
    assert_eq!(
        plane.get_session(&original.id).unwrap().name,
        "second-client-change"
    );

    let mut operation_lookup = |id: i32, client_id: &str| {
        plane
            .dispatch_authorized_for_client(
                JsonRpcRequest {
                    jsonrpc: "2.0".into(),
                    id: Some(json!(id)),
                    method: "operations.get".into(),
                    params: Some(json!({ "operationId": same_key })),
                },
                client_id,
                &grant,
            )
            .result
            .unwrap()
    };
    assert_eq!(operation_lookup(3, "client-a")["revision"], 1);
    assert_eq!(operation_lookup(4, "client-b")["revision"], 2);
}

#[test]
fn dispatch_rejects_mutating_notifications_and_unknown_methods() {
    let mut plane = ControlPlane::default();
    let notification = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: None,
        method: "graph.commit".into(),
        params: None,
    };
    assert_eq!(plane.dispatch(notification).error.unwrap().code, -32600);
    let privacy_notification = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: None,
        method: "safety.setPrivacyMute".into(),
        params: Some(json!({ "muted": true })),
    };
    assert_eq!(
        plane.dispatch(privacy_notification).error.unwrap().code,
        -32600
    );
    for method in ["operations.cancel", "recordings.rename"] {
        let notification = JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: None,
            method: method.into(),
            params: None,
        };
        assert_eq!(plane.dispatch(notification).error.unwrap().code, -32600);
    }
    let unknown = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: "no.such.method".into(),
        params: None,
    };
    assert_eq!(plane.dispatch(unknown).error.unwrap().code, -32601);
}

#[test]
fn mutation_classifier_matches_authoritative_method_metadata() {
    for method in API_METHODS {
        assert_eq!(
            is_mutating_method(method.name),
            method.side_effect != audiorouter_domain::SideEffectClass::ReadOnly,
            "mutation classification drifted for {}",
            method.name
        );
    }
}

#[test]
fn native_pump_is_not_counted_as_a_user_mutation() {
    assert!(!rate_limit_method("nativeEndpoints.pump"));
    assert!(!rate_limit_method("nativeDuplex.pump"));
    assert!(rate_limit_method("graph.commit"));
    assert!(is_mutating_method("nativeEndpoints.pump"));
    assert!(is_mutating_method("nativeDuplex.pump"));
}

#[test]
fn scoped_authorization_denies_mutation_before_dispatch() {
    let mut plane = ControlPlane::default();
    let request = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(4)),
        method: "graph.commit".into(),
        params: None,
    };
    let response = plane.dispatch_authorized(request, &ClientGrant::read_only());
    assert_eq!(response.error.unwrap().code, -32001);
}

#[test]
fn authorized_dispatch_validates_known_methods_before_authorization() {
    let mut plane = ControlPlane::default();
    let request = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!({ "nested": "x".repeat(MAX_REQUEST_ID_BYTES) })),
        method: "graph.commit".into(),
        params: None,
    };
    let response = plane.dispatch_authorized(request, &ClientGrant::read_only());
    assert_eq!(response.error.unwrap().code, -32600);
}

#[test]
fn scoped_authorization_allows_discovery_read() {
    let mut plane = ControlPlane::default();
    let request = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(5)),
        method: "system.describe".into(),
        params: None,
    };
    let response = plane.dispatch_authorized(request, &ClientGrant::read_only());
    assert!(response.result.unwrap()["methods"].is_array());
}

#[test]
fn authorized_framed_dispatch_denies_mutation_before_parameter_parsing() {
    let mut plane = ControlPlane::default();
    let request = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(6)),
        method: "graph.commit".into(),
        params: None,
    };
    let frame = audiorouter_protocol::encode_frame(&request).unwrap();
    let responses = plane
        .dispatch_frame_authorized(&frame, &ClientGrant::read_only())
        .unwrap();
    let response: JsonRpcResponse = audiorouter_protocol::decode_frame(&responses[0]).unwrap();
    assert_eq!(response.error.unwrap().code, -32001);
}

#[test]
fn authorized_batch_preserves_allowed_and_denied_responses_in_order() {
    let mut plane = ControlPlane::default();
    let message = RpcMessage::Batch(vec![
        JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(1)),
            method: "system.describe".into(),
            params: None,
        },
        JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(2)),
            method: "graph.commit".into(),
            params: None,
        },
    ]);
    let responses = plane.dispatch_message_authorized(message, &ClientGrant::read_only());
    assert_eq!(responses.len(), 2);
    assert_eq!(responses[0].id, Some(json!(1)));
    assert!(responses[0].result.is_some());
    assert_eq!(responses[1].id, Some(json!(2)));
    assert_eq!(responses[1].error.as_ref().unwrap().code, -32001);
}

#[test]
fn built_in_roles_are_deny_by_default_for_sensitive_scopes() {
    assert!(ClientGrant::for_role(ClientRole::Observer).allows(PermissionScope::Read));
    assert!(!ClientGrant::for_role(ClientRole::Observer).allows(PermissionScope::GraphWrite));
    assert!(ClientGrant::for_role(ClientRole::Editor).allows(PermissionScope::GraphWrite));
    assert!(!ClientGrant::for_role(ClientRole::Editor).allows(PermissionScope::SessionControl));
    assert!(ClientGrant::for_role(ClientRole::Operator).allows(PermissionScope::SessionControl));
    assert!(!ClientGrant::for_role(ClientRole::Operator).allows(PermissionScope::Capture));
    assert!(!ClientGrant::for_role(ClientRole::Operator).allows(PermissionScope::StartupWrite));
    assert!(ClientGrant::for_desktop_shell().allows(PermissionScope::StartupWrite));
    assert!(ClientGrant::for_desktop_shell().allows(PermissionScope::Record));
    assert!(ClientGrant::for_desktop_shell().allows(PermissionScope::PluginScan));
    assert!(!ClientGrant::for_desktop_shell().allows(PermissionScope::Capture));
    assert!(!ClientGrant::for_desktop_shell().allows(PermissionScope::DeviceAdministration));
    assert!(
        !ClientGrant::for_role(ClientRole::Operator).allows(PermissionScope::DeviceAdministration)
    );
    assert!(!ClientGrant::read_only().allows(PermissionScope::PluginScan));
    assert!(
        ClientGrant::with_scopes([PermissionScope::PluginScan]).allows(PermissionScope::PluginScan)
    );
    // Changing OBS is for the person at the desktop, never an enrolled
    // client (MCP, CLI, Stream Deck).
    assert!(ClientGrant::for_desktop_shell().allows(PermissionScope::IntegrationWrite));
    assert!(ClientGrant::for_desktop_shell().allows(PermissionScope::FileExport));
    for role in [
        ClientRole::Observer,
        ClientRole::Editor,
        ClientRole::Operator,
    ] {
        assert!(!ClientGrant::for_role(role).allows(PermissionScope::IntegrationWrite));
        assert!(!ClientGrant::for_role(role).allows(PermissionScope::FileExport));
    }
}

#[test]
fn obs_methods_read_freely_but_change_obs_only_with_integration_write() {
    let mut plane = ControlPlane::new("obs-grant-test");
    let operator = ClientGrant::for_role(ClientRole::Operator);
    let request = |method: &str, params: Value| JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: method.into(),
        params: Some(params),
    };
    for (method, params) in [
        ("obs.connect", json!({ "idempotencyKey": "obs-1" })),
        ("obs.disconnect", json!({ "idempotencyKey": "obs-2" })),
        ("obs.preview", json!({ "changes": [] })),
        (
            "obs.apply",
            json!({ "previewId": "obs-preview-1", "idempotencyKey": "obs-3" }),
        ),
        ("obs.restore", json!({ "idempotencyKey": "obs-4" })),
    ] {
        let response = plane.dispatch_authorized(request(method, params), &operator);
        let error = response
            .error
            .unwrap_or_else(|| panic!("{method} was allowed"));
        assert_eq!(error.code, -32001, "{method}");
    }
    let shell = ClientGrant::for_desktop_shell();
    let status = plane.dispatch_authorized(request("obs.status", json!({})), &operator);
    assert!(status.error.is_none(), "{:?}", status.error);
    let status = status.result.unwrap();
    assert!(status["connection"].is_string());
    assert!(status["inputs"].is_array());
    // A password parameter is bounded and never echoed.
    let refused = plane.dispatch_authorized(
        request(
            "obs.connect",
            json!({ "idempotencyKey": "obs-5", "password": "x".repeat(300) }),
        ),
        &shell,
    );
    assert!(refused.error.is_some());
    assert!(!serde_json::to_string(&refused)
        .unwrap()
        .contains(&"x".repeat(300)));
    let unknown = plane.dispatch_authorized(request("obs.status", json!({ "x": 1 })), &shell);
    assert!(unknown.error.is_some(), "unknown parameters are refused");
}

#[test]
fn enrollment_lookup_denies_unknown_and_revoked_clients() {
    let mut plane = ControlPlane::new("enrollment-test");
    assert!(plane.grant_for_client("unknown").unwrap().is_none());
    plane.enroll_client("client", ClientRole::Editor).unwrap();
    let grant = plane.grant_for_client("client").unwrap().unwrap();
    assert!(grant.allows(PermissionScope::GraphWrite));
    assert!(!grant.allows(PermissionScope::SessionControl));
    assert!(plane.revoke_client("client").unwrap());
    assert!(plane.grant_for_client("client").unwrap().is_none());
    assert!(!plane.revoke_client("client").unwrap());
}

#[test]
fn in_memory_client_enrollments_are_bounded() {
    let mut plane = ControlPlane::new("enrollment-limit");
    for index in 0..audiorouter_storage::MAX_CLIENT_ENROLLMENTS {
        plane
            .enroll_client(format!("client-{index}"), ClientRole::Observer)
            .unwrap();
    }
    assert!(matches!(
        plane.enroll_client("client-overflow", ClientRole::Observer),
        Err(ControlError::InvalidRequest(message))
            if message == "client enrollment limit reached"
    ));
    assert_eq!(
        plane.client_records(false).unwrap().len(),
        audiorouter_storage::MAX_CLIENT_ENROLLMENTS
    );
}

#[test]
fn storage_backed_enrollment_persists_and_revokes() {
    let storage = Storage::open_memory().unwrap();
    let mut first = ControlPlane::with_storage("enrollment-persist", storage);
    first
        .enroll_client("operator", ClientRole::Operator)
        .unwrap();
    assert!(first.grant_for_client("operator").unwrap().is_some());
    assert!(first.revoke_client("operator").unwrap());
    assert!(first.grant_for_client("operator").unwrap().is_none());
}

/// Owner decision A1 (2026-11-27): the window can let one enrolled assistant
/// control recordings. Off by default; every authorization restates it; a
/// revocation clears it; it survives a backend restart; and the dispatcher
/// enforces it on the recording methods.
#[test]
fn recording_opt_in_is_per_client_off_by_default_and_cleared_by_revocation() {
    let path = std::env::temp_dir().join(format!(
        "audiorouter-recording-opt-in-{}.sqlite",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    // Enrolling is the window's decision after device consent.
    let window =
        ClientGrant::with_scopes([PermissionScope::Read, PermissionScope::DeviceAdministration]);
    let call = |plane: &mut ControlPlane,
                method: &str,
                params: Value,
                grant: &ClientGrant,
                client: &str| {
        plane.dispatch_authorized_for_client(
            JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: method.into(),
                params: Some(params),
            },
            client,
            grant,
        )
    };
    let denied = |response: &audiorouter_protocol::JsonRpcResponse| {
        response
            .error
            .as_ref()
            .and_then(|error| error.data.as_ref())
            .is_some_and(|data| data["code"] == "permissionDenied")
    };
    let stop = json!({ "nodeId": "missing-recorder", "idempotencyKey": "stop-1" });
    {
        let mut plane = ControlPlane::with_storage("opt-in-first", Storage::open(&path).unwrap());
        let plain = call(
            &mut plane,
            "clients.authorize",
            json!({ "clientId": "assistant", "role": "operator", "idempotencyKey": "a1" }),
            &window,
            "window",
        );
        assert_eq!(
            plain.result.as_ref().unwrap()["allowRecording"],
            false,
            "{plain:?}"
        );
        let grant = plane.grant_for_client("assistant").unwrap().unwrap();
        assert!(!grant.allows(PermissionScope::Record));
        assert!(denied(&call(
            &mut plane,
            "recorders.stopRecording",
            stop.clone(),
            &grant,
            "assistant"
        )));

        let allowed = call(
            &mut plane,
            "clients.authorize",
            json!({ "clientId": "assistant", "role": "editor", "allowRecording": true, "idempotencyKey": "a2" }),
            &window,
            "window",
        );
        assert_eq!(
            allowed.result.as_ref().unwrap()["allowRecording"],
            true,
            "{allowed:?}"
        );
        let listed = call(&mut plane, "clients.list", json!({}), &window, "window");
        assert_eq!(listed.result.unwrap()[0]["allowRecording"], true);
        // A wrong type is refused rather than read as "off".
        let wrong = call(
            &mut plane,
            "clients.authorize",
            json!({ "clientId": "assistant", "role": "editor", "allowRecording": "yes", "idempotencyKey": "a3" }),
            &window,
            "window",
        );
        assert!(wrong.error.is_some());
        // An assistant can never grant itself the opt-in.
        let grant = plane.grant_for_client("assistant").unwrap().unwrap();
        assert!(grant.allows(PermissionScope::Record));
        assert!(denied(&call(
            &mut plane,
            "clients.authorize",
            json!({ "clientId": "other", "role": "observer", "allowRecording": true, "idempotencyKey": "a4" }),
            &grant,
            "assistant"
        )));
        // Authorized, the recording method is no longer refused for scope.
        let reached = call(
            &mut plane,
            "recorders.stopRecording",
            stop.clone(),
            &grant,
            "assistant",
        );
        assert!(!denied(&reached), "{reached:?}");
    }
    {
        // After a restart the choice is still there.
        let mut plane = ControlPlane::with_storage("opt-in-second", Storage::open(&path).unwrap());
        assert!(plane
            .grant_for_client("assistant")
            .unwrap()
            .unwrap()
            .allows(PermissionScope::Record));
        // Changing the role without the box turns recording off again.
        call(
            &mut plane,
            "clients.authorize",
            json!({ "clientId": "assistant", "role": "operator", "idempotencyKey": "a5" }),
            &window,
            "window",
        );
        assert!(!plane
            .grant_for_client("assistant")
            .unwrap()
            .unwrap()
            .allows(PermissionScope::Record));
        call(
            &mut plane,
            "clients.authorize",
            json!({ "clientId": "assistant", "role": "operator", "allowRecording": true, "idempotencyKey": "a6" }),
            &window,
            "window",
        );
        let revoked = call(
            &mut plane,
            "clients.revoke",
            json!({ "clientId": "assistant", "idempotencyKey": "r1" }),
            &window,
            "window",
        );
        assert!(revoked.error.is_none(), "{revoked:?}");
        assert!(plane.grant_for_client("assistant").unwrap().is_none());
        assert!(!plane.client_recording_allowed("assistant").unwrap());
        // Authorized again, it starts without recording.
        call(
            &mut plane,
            "clients.authorize",
            json!({ "clientId": "assistant", "role": "operator", "idempotencyKey": "a7" }),
            &window,
            "window",
        );
        assert!(!plane
            .grant_for_client("assistant")
            .unwrap()
            .unwrap()
            .allows(PermissionScope::Record));
    }
    let _ = std::fs::remove_file(&path);
}

#[test]
fn file_backed_enrollment_authorizes_after_control_restart() {
    let path = std::env::temp_dir().join(format!(
        "audiorouter-enrollment-restart-{}.sqlite",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    {
        let mut first =
            ControlPlane::with_storage("enrollment-first", Storage::open(&path).unwrap());
        first
            .enroll_client("operator", ClientRole::Operator)
            .unwrap();
    }
    let mut second = ControlPlane::with_storage("enrollment-second", Storage::open(&path).unwrap());
    let grant = second.grant_for_client("operator").unwrap().unwrap();
    assert!(grant.allows(PermissionScope::SessionControl));
    let response = second.dispatch_authorized_for_client(
        JsonRpcRequest {
            jsonrpc: "2.0".into(),
            id: Some(json!(22)),
            method: "recovery.clearSafeMode".into(),
            params: Some(json!({ "idempotencyKey": "recovery-clear-3" })),
        },
        "operator",
        &grant,
    );
    assert_eq!(response.result.unwrap()["safeMode"], false);
    let _ = std::fs::remove_file(path);
}

#[test]
fn read_only_notifications_produce_no_response() {
    let mut plane = ControlPlane::default();
    let notification = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: None,
        method: "system.describe".into(),
        params: None,
    };
    assert!(plane
        .dispatch_message(RpcMessage::Single(notification))
        .is_empty());
}

/// Every parameter a method's published schema lists must pass the parameter
/// allowlist. A new optional parameter added to the schema and the handler but
/// not here was rejected as "unknown parameter" (Soundboard `mode`, 2026-10-29).
#[test]
fn every_schema_property_is_accepted_by_the_parameter_allowlist() {
    let mut rejected = Vec::new();
    for method in audiorouter_domain::API_METHODS {
        let schema = crate::api_schema::method_input_schema(method.name);
        let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
            continue;
        };
        for property in properties.keys() {
            let params = serde_json::json!({ property.as_str(): null });
            if let Err(ControlError::InvalidRequest(message)) =
                validate_method_params(method.name, Some(&params))
            {
                if message.starts_with("unknown parameter") {
                    rejected.push(format!("{}.{property}", method.name));
                }
            }
        }
    }
    assert!(
        rejected.is_empty(),
        "schema properties the allowlist rejects: {rejected:?}"
    );
}

/// The Soundboard calls reach their handlers with every documented parameter:
/// without a running session they fail on the missing session, never on the
/// parameter allowlist, and a bad `mode` is named.
#[test]
fn soundboard_calls_pass_the_dispatcher_with_every_documented_parameter() {
    let mut plane = ControlPlane::default();
    // A saved, stopped Soundboard: the backend resolves the session and node
    // first (`resolve_node_target`), then refuses because nothing plays.
    plane
        .insert_session(Session {
            id: EntityId::new("s"),
            name: "Board".into(),
            schema_version: 1,
            revision: 0,
            nodes: vec![Node {
                id: EntityId::new("n"),
                kind: NodeKind::Soundboard,
                type_version: 1,
                name: "Board".into(),
                enabled: true,
                bypass: false,
                parameters: Default::default(),
                ports: vec![Port {
                    name: "out".into(),
                    direction: PortDirection::Output,
                    channels: 2,
                }],
            }],
            edges: vec![],
        })
        .unwrap();
    let mut call = |method: &str, params: Value| {
        plane
            .dispatch(JsonRpcRequest {
                jsonrpc: "2.0".into(),
                id: Some(json!(1)),
                method: method.into(),
                params: Some(params),
            })
            .error
            .map(|error| error.message)
            .unwrap_or_default()
    };
    for mode in ["once", "loop", "toggle", "hold"] {
        let message = call(
            "soundboard.trigger",
            json!({ "sessionId": "s", "nodeId": "n", "slot": 1, "action": "press", "mode": mode }),
        );
        assert!(
            message.contains("start the prepared session"),
            "{mode}: {message}"
        );
    }
    let message = call(
        "soundboard.trigger",
        json!({ "sessionId": "s", "nodeId": "n", "slot": 1, "mode": "sideways" }),
    );
    assert!(message.contains("mode must be"), "{message}");
    let message = call(
        "soundboard.stop",
        json!({ "sessionId": "s", "nodeId": "n", "slot": 2 }),
    );
    assert!(message.contains("start the prepared session"), "{message}");
    let message = call(
        "soundboard.status",
        json!({ "sessionId": "s", "nodeId": "n" }),
    );
    assert!(message.contains("start the prepared session"), "{message}");
    let message = call(
        "soundboard.trigger",
        json!({ "sessionId": "s", "nodeId": "n", "slot": 1, "volume": 3 }),
    );
    assert!(message.contains("unknown parameter"), "{message}");
}
