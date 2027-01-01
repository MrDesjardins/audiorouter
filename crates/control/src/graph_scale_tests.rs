//! Routes at the size limits through the real dispatcher and SQLite storage.
//!
//! `the_largest_allowed_routes_work_through_the_dispatcher` runs everywhere and
//! takes its sizes from the domain constants. The sweep below it is a
//! measurement, not a gate, of how request time grows with route size:
//!
//!   cargo test --release -p audiorouter-control --lib graph_scale -- --ignored --nocapture
//!
//! Set `AUDIOROUTER_SCALE_OUT` to a file to also write JSON lines.

use super::*;
use audiorouter_domain::{Edge, Node, Port};
use std::io::Write as _;
use std::time::Instant;

const ROUNDS: usize = 30;

fn port(name: &str, direction: PortDirection) -> Port {
    Port {
        name: name.into(),
        direction,
        channels: 2,
    }
}

/// Input -> `nodes - 2` Gain tools -> output.
fn chain(nodes: usize) -> Session {
    let kind_at = |index: usize| match index {
        0 => NodeKind::PhysicalInput,
        index if index == nodes - 1 => NodeKind::PhysicalOutput,
        _ => NodeKind::Gain,
    };
    let list = (0..nodes)
        .map(|index| Node {
            id: EntityId::new(format!("scale-node-{index}")),
            kind: kind_at(index),
            type_version: 1,
            name: format!("Tool {index}"),
            enabled: true,
            bypass: false,
            parameters: if kind_at(index) == NodeKind::Gain {
                serde_json::Map::from_iter([("gainDb".to_owned(), json!(0.0))])
            } else {
                serde_json::Map::new()
            },
            ports: match kind_at(index) {
                NodeKind::PhysicalInput => vec![port("out", PortDirection::Output)],
                NodeKind::PhysicalOutput => vec![port("in", PortDirection::Input)],
                _ => vec![
                    port("in", PortDirection::Input),
                    port("out", PortDirection::Output),
                ],
            },
        })
        .collect();
    let edges = (1..nodes)
        .map(|index| Edge {
            id: EntityId::new(format!("scale-edge-{index}")),
            source_node: EntityId::new(format!("scale-node-{}", index - 1)),
            source_port: "out".into(),
            destination_node: EntityId::new(format!("scale-node-{index}")),
            destination_port: "in".into(),
            matrix: vec![1.0, 0.0, 0.0, 1.0],
            enabled: true,
        })
        .collect();
    Session {
        id: EntityId::new("scale-session"),
        name: "Scale".into(),
        schema_version: 1,
        revision: 0,
        nodes: list,
        edges,
    }
}

fn call(plane: &mut ControlPlane, method: &str, params: Value) -> (f64, usize, Value) {
    let request = JsonRpcRequest {
        jsonrpc: "2.0".into(),
        id: Some(json!(1)),
        method: method.into(),
        params: Some(params),
    };
    let start = Instant::now();
    let response = plane.dispatch(request);
    let ms = start.elapsed().as_secs_f64() * 1e3;
    assert!(response.error.is_none(), "{method}: {:?}", response.error);
    let bytes = serde_json::to_vec(&response).unwrap().len();
    (ms, bytes, response.result.unwrap_or(Value::Null))
}

fn p95(mut values: Vec<f64>) -> f64 {
    values.sort_by(f64::total_cmp);
    values[(values.len() - 1) * 95 / 100]
}

#[test]
#[ignore = "measurement; run in release on a quiet machine"]
fn graph_scale_control_requests() {
    let mut out = std::env::var_os("AUDIOROUTER_SCALE_OUT")
        .map(|path| std::fs::File::create(path).expect("scale output file"));
    // Raise the domain constants for a moment to measure beyond the limits.
    for nodes in [32, 64, 128, 256, 384, 512, 768, 1024, 1536, 2048]
        .into_iter()
        .filter(|&nodes| nodes <= audiorouter_domain::MAX_NODES_PER_SESSION)
    {
        let dir = std::env::temp_dir().join(format!(
            "audiorouter-graph-scale-{}-{nodes}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("scale.sqlite");
        let mut plane =
            ControlPlane::try_with_storage("graph-scale", Storage::open(&path).unwrap()).unwrap();
        plane.insert_session(chain(nodes)).unwrap();
        let (mut plan_ms, mut commit_ms, mut set_ms, mut get_ms, mut status_ms) =
            (vec![], vec![], vec![], vec![], vec![]);
        let (mut frame_bytes, mut request_bytes) = (0, 0);
        for round in 0..ROUNDS {
            let (_, _, current) = call(
                &mut plane,
                "sessions.get",
                json!({ "sessionId": "scale-session" }),
            );
            let revision = current["revision"].as_u64().expect("revision");
            let mut candidate = chain(nodes);
            candidate.revision = revision;
            candidate.nodes[1]
                .parameters
                .insert("gainDb".into(), json!((round % 20) as f64 - 10.0));
            let params = json!({
                "sessionId": "scale-session", "baseRevision": revision, "candidate": candidate,
            });
            request_bytes = serde_json::to_vec(&params).unwrap().len();
            let (ms, bytes, plan) = call(&mut plane, "graph.plan", params);
            plan_ms.push(ms);
            frame_bytes = frame_bytes.max(bytes);
            let (ms, bytes, _) = call(
                &mut plane,
                "graph.commit",
                json!({
                    "planId": plan["planId"], "baseRevision": revision,
                    "acknowledgments": plan["warnings"],
                    "idempotencyKey": format!("scale-commit-{round}"),
                }),
            );
            commit_ms.push(ms);
            frame_bytes = frame_bytes.max(bytes);
            let (ms, bytes, _) = call(
                &mut plane,
                "nodes.set",
                json!({
                    "sessionId": "scale-session", "node": "scale-node-1",
                    "parameters": { "gainDb": (round % 7) as f64 },
                    "idempotencyKey": format!("scale-set-{round}"),
                }),
            );
            set_ms.push(ms);
            frame_bytes = frame_bytes.max(bytes);
            let (ms, bytes, _) = call(
                &mut plane,
                "sessions.get",
                json!({ "sessionId": "scale-session" }),
            );
            get_ms.push(ms);
            frame_bytes = frame_bytes.max(bytes);
            let (ms, bytes, _) = call(&mut plane, "status.get", json!({}));
            status_ms.push(ms);
            frame_bytes = frame_bytes.max(bytes);
        }
        let database_mib: f64 = std::fs::read_dir(&dir)
            .unwrap()
            .map(|entry| entry.unwrap().metadata().unwrap().len())
            .sum::<u64>() as f64
            / 1048576.0;
        drop(plane);
        let start = Instant::now();
        let plane = ControlPlane::try_with_storage("graph-scale", Storage::open(&path).unwrap());
        let reload_ms = start.elapsed().as_secs_f64() * 1e3;
        assert!(plane.is_ok());
        drop(plane);
        let line = format!(
            "{{\"layer\":\"control\",\"nodes\":{nodes},\"planP95Ms\":{:.2},\"commitP95Ms\":{:.2},\"setP95Ms\":{:.2},\"getP95Ms\":{:.2},\"statusP95Ms\":{:.2},\"reloadMs\":{reload_ms:.1},\"responseBytes\":{frame_bytes},\"requestBytes\":{request_bytes},\"databaseMiB\":{database_mib:.1}}}",
            p95(plan_ms),
            p95(commit_ms),
            p95(set_ms),
            p95(get_ms),
            p95(status_ms),
        );
        println!("{line}");
        if let Some(file) = &mut out {
            writeln!(file, "{line}").unwrap();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// The most demanding saved route: every tool an 8-band EQ, about two
/// connections per tool (stages of 7 tools rejoining in a Mixer).
fn dense_eq_route(id: &str) -> Session {
    let max = audiorouter_domain::MAX_NODES_PER_SESSION;
    let mut session = chain(2);
    session.id = EntityId::new(id);
    session.name = id.to_owned();
    let output = session.nodes.pop().unwrap();
    session.edges.clear();
    let tool = |name: String, kind: NodeKind| {
        let mut node = chain(3).nodes.swap_remove(1);
        node.id = EntityId::new(&name);
        node.name = name;
        node.kind = kind;
        node.parameters = serde_json::Map::new();
        if kind == NodeKind::ParametricEq {
            for band in 0..8 {
                for (name, value) in [
                    ("Enabled", json!(true)),
                    ("Type", json!("peaking")),
                    ("FrequencyHz", json!(100.0 * (band + 1) as f64)),
                    ("Q", json!(1.0)),
                    ("GainDb", json!(1.5)),
                ] {
                    node.parameters.insert(format!("band{band}{name}"), value);
                }
            }
        }
        node
    };
    let edge = |from: &EntityId, to: &EntityId| Edge {
        id: EntityId::new(format!("{}>{}", from.as_str(), to.as_str())),
        source_node: from.clone(),
        source_port: "out".into(),
        destination_node: to.clone(),
        destination_port: "in".into(),
        matrix: vec![1.0, 0.0, 0.0, 1.0],
        enabled: true,
    };
    let mut last = session.nodes[0].id.clone();
    for stage in 0..(max - 2) / 8 {
        let mixer = tool(format!("mix-{stage}"), NodeKind::Mixer);
        for branch in 0..7 {
            let eq = tool(format!("eq-{stage}-{branch}"), NodeKind::ParametricEq);
            session.edges.push(edge(&last, &eq.id));
            session.edges.push(edge(&eq.id, &mixer.id));
            session.nodes.push(eq);
        }
        last = mixer.id.clone();
        session.nodes.push(mixer);
    }
    // Fill the rest of the node budget with a short tail.
    while session.nodes.len() < max - 1 {
        let eq = tool(
            format!("tail-{}", session.nodes.len()),
            NodeKind::ParametricEq,
        );
        session.edges.push(edge(&last, &eq.id));
        last = eq.id.clone();
        session.nodes.push(eq);
    }
    session.edges.push(edge(&last, &output.id));
    session.nodes.push(output);
    session
}

#[test]
fn the_largest_allowed_routes_work_through_the_dispatcher() {
    use audiorouter_domain::{
        MAX_EDGES_PER_SESSION, MAX_NODES_GLOBAL, MAX_NODES_PER_SESSION, MAX_SESSIONS_GLOBAL,
    };
    let dir = std::env::temp_dir().join(format!("audiorouter-max-route-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("max.sqlite");
    let mut plane =
        ControlPlane::try_with_storage("max-route", Storage::open(&path).unwrap()).unwrap();
    let first = dense_eq_route("route-0");
    assert_eq!(first.nodes.len(), MAX_NODES_PER_SESSION);
    assert!(first.edges.len() <= MAX_EDGES_PER_SESSION);
    let fits = |bytes: usize| assert!(bytes < audiorouter_protocol::MAX_FRAME_BYTES, "{bytes}");

    // As many full routes as the global budget and the session count allow.
    let routes = (MAX_NODES_GLOBAL / MAX_NODES_PER_SESSION).min(MAX_SESSIONS_GLOBAL);
    for index in 0..routes {
        let (_, bytes, _) = call(
            &mut plane,
            "sessions.create",
            json!({
                "session": dense_eq_route(&format!("route-{index}")),
                "idempotencyKey": format!("create-{index}"),
            }),
        );
        fits(bytes);
    }
    let mut candidate = first.clone();
    let (_, _, current) = call(
        &mut plane,
        "sessions.get",
        json!({ "sessionId": "route-0" }),
    );
    candidate.revision = current["revision"].as_u64().unwrap();
    candidate.nodes[1]
        .parameters
        .insert("band0GainDb".into(), json!(-3.0));
    let (_, bytes, plan) = call(
        &mut plane,
        "graph.plan",
        json!({ "sessionId": "route-0", "baseRevision": candidate.revision, "candidate": candidate }),
    );
    fits(bytes);
    let (_, bytes, _) = call(
        &mut plane,
        "graph.commit",
        json!({
            "planId": plan["planId"], "baseRevision": candidate.revision,
            "acknowledgments": plan["warnings"], "idempotencyKey": "commit",
        }),
    );
    fits(bytes);
    for (method, params) in [
        (
            "nodes.set",
            json!({ "sessionId": "route-0", "node": "eq-0-0",
                "parameters": { "band1GainDb": 2.0 }, "idempotencyKey": "set" }),
        ),
        ("sessions.get", json!({ "sessionId": "route-0" })),
        ("sessions.list", json!({})),
        ("status.get", json!({})),
    ] {
        fits(call(&mut plane, method, params).1);
    }

    // The saved routes all come back after a restart.
    drop(plane);
    let mut plane =
        ControlPlane::try_with_storage("max-route", Storage::open(&path).unwrap()).unwrap();
    let (_, bytes, reloaded) = call(
        &mut plane,
        "sessions.get",
        json!({ "sessionId": "route-0" }),
    );
    fits(bytes);
    assert_eq!(
        reloaded["nodes"].as_array().unwrap().len(),
        MAX_NODES_PER_SESSION
    );
    drop(plane);
    let _ = std::fs::remove_dir_all(&dir);
}
