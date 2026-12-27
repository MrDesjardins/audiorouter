//! Typed refusals on the control side (configuration review, WP5).
//!
//! The engine explains what it refuses (`audiorouter_engine::refusal_reason`).
//! This module carries those reasons, unchanged, through every prepare method
//! as `ControlError::Refused`, adds the reasons only the control plane can see
//! (a card with no device chosen, a bypassed input, a feedback loop), and puts
//! them in `error.data.reasons` for REST, MCP and the window.
//!
//! The reasons are also what Setup check reports before Play: both call
//! [`route_reasons`], so they cannot disagree.

use super::*;
use audiorouter_engine::refusal_reason::{
    diagnose, explain, RefusalCode, RefusalFacts, RefusalReason, RefusalSeverity, RefusalTarget,
};

/// Node IDs the reasons name, once each, in order.
fn node_ids(reasons: &[RefusalReason]) -> Vec<String> {
    let mut ids: Vec<String> = Vec::new();
    for id in reasons.iter().flat_map(|reason| reason.node_ids.iter()) {
        if !ids.iter().any(|seen| seen == id.as_str()) {
            ids.push(id.as_str().to_owned());
        }
    }
    ids
}

/// `error.data` of a refusal: the reasons, the cards to mark and the fix.
pub(crate) fn add_to_error_data(data: &mut Value, reasons: &[RefusalReason]) {
    data["reasons"] = Value::Array(reasons.iter().map(RefusalReason::to_json).collect());
    let ids = node_ids(reasons);
    if let Some(first) = ids.first() {
        data["fieldPath"] = json!(format!("nodes/{first}"));
    }
    data["resourceIds"] = json!(ids);
    if let Some(reason) = reasons
        .iter()
        .find(|reason| reason.severity() == RefusalSeverity::Refusal)
    {
        data["remediation"] = json!(reason.fix);
    }
}

/// The sentence a script or assistant reads: the first problem and its fix.
fn sentence(reasons: &[RefusalReason]) -> String {
    let mut refusals = reasons
        .iter()
        .filter(|reason| reason.severity() == RefusalSeverity::Refusal);
    let Some(first) = refusals.next() else {
        return "This session cannot play.".into();
    };
    let more = refusals.count();
    let mut text = format!("{} {}", first.message, first.fix);
    if more > 0 {
        text.push_str(&format!(
            " ({more} more problem{} also stop it from playing.)",
            if more == 1 { "" } else { "s" }
        ));
    }
    text
}

/// A refusal carrying `reasons`. Needs at least one refusal reason.
pub(crate) fn refused(reasons: Vec<RefusalReason>) -> ControlError {
    ControlError::Refused {
        message: sentence(&reasons),
        reasons,
    }
}

/// A compile error as the user should read it. Only the two refusals about the
/// route's shape are explained; every other error keeps its own handling.
pub(crate) fn compile_refusal(
    session: &Session,
    target: RefusalTarget,
    facts: &RefusalFacts<'_>,
    error: audiorouter_engine::GraphCompileError,
    other: impl FnOnce(audiorouter_engine::GraphCompileError) -> ControlError,
) -> ControlError {
    use audiorouter_engine::GraphCompileError;
    match error {
        GraphCompileError::UnsupportedTopology | GraphCompileError::UnsupportedPath(_) => {
            refused(explain(session, target, facts, &error))
        }
        GraphCompileError::InvalidGraph(_)
        | GraphCompileError::InvalidSampleRate
        | GraphCompileError::MissingAudioMedia(_) => other(error),
    }
}

fn named(session: &Session, id: &EntityId) -> String {
    session
        .nodes
        .iter()
        .find(|node| node.id == *id)
        .map_or_else(|| "a card".to_owned(), |node| format!("\"{}\"", node.name))
}

/// An input that is bypassed (or off) while the route needs it.
pub(crate) fn input_off(session: &Session, id: &EntityId) -> RefusalReason {
    RefusalReason::new(
        RefusalCode::InputOff,
        vec![id.clone()],
        format!(
            "{} is off or bypassed, so Play cannot open it.",
            named(session, id)
        ),
        "Turn it on, or delete the card, then press Play.".into(),
    )
    .with_names(session)
}

/// An input with no device or application chosen.
pub(crate) fn device_not_chosen(session: &Session, id: &EntityId) -> RefusalReason {
    RefusalReason::new(
        RefusalCode::DeviceNotChosen,
        vec![id.clone()],
        format!(
            "No device or application is chosen for {}.",
            named(session, id)
        ),
        "Open its Properties and choose one, or turn the card off.".into(),
    )
    .with_names(session)
}

/// A source kind that cannot take part in a route yet.
pub(crate) fn unusable_source(session: &Session, id: &EntityId) -> RefusalReason {
    RefusalReason::new(
        RefusalCode::UnusableSource,
        vec![id.clone()],
        format!(
            "{} cannot be used as an input in a route with other cards yet.",
            named(session, id)
        ),
        "Use an Input device or an Application input instead, or delete the card.".into(),
    )
    .with_names(session)
}

/// Audio that would loop from an output back into an input.
pub(crate) fn feedback_loop(
    session: &Session,
    input: &EntityId,
    output: &EntityId,
) -> RefusalReason {
    RefusalReason::new(
        RefusalCode::FeedbackLoop,
        vec![input.clone(), output.clone()],
        format!(
            "{} feeds {}, whose output returns to that input, so the audio would loop.",
            named(session, input),
            named(session, output)
        ),
        "Choose a different output cable, or remove the return connection. Use separate cables for the source audio and the mixed or recording feed."
            .into(),
    )
    .with_names(session)
}

/// Every device card that is on, not bypassed and connected, with no device
/// chosen: all of them at once, in node order, so one Play names every card
/// the user must fix. The same rule Play applies when it binds the route.
pub(crate) fn missing_device_reasons(session: &Session) -> Vec<RefusalReason> {
    session
        .nodes
        .iter()
        .filter(|node| {
            matches!(
                node.kind,
                NodeKind::PhysicalInput | NodeKind::PhysicalOutput
            ) && node.enabled
                && !node.bypass
                && session.edges.iter().any(|edge| {
                    edge.enabled
                        && (edge.source_node == node.id || edge.destination_node == node.id)
                })
                && node
                    .parameters
                    .get("endpointId")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
        })
        .map(|node| device_not_chosen(session, &node.id))
        .collect()
}

/// The reasons `session` cannot play on the multi-path worker, judged from the
/// saved session alone: no device is opened, no plugin started, no file decoded.
/// Setup check shows exactly these before Play; Play adds the facts only it has.
pub(crate) fn route_reasons(session: &Session) -> Vec<RefusalReason> {
    let mut reasons = diagnose(
        session,
        RefusalTarget::NativePaths,
        &RefusalFacts::default(),
    );
    reasons.extend(missing_device_reasons(session));
    let wired = |id: &EntityId| {
        session
            .edges
            .iter()
            .any(|edge| edge.enabled && edge.source_node == *id)
    };
    // A cable input feeds a cable-to-cable route (its own worker); with
    // anything else around it, the multi-path worker refuses it.
    let cable_route = crate::cable_routes::cable_route_shape(
        &audiorouter_engine::prune_inactive_upstream(session),
    )
    .is_some();
    for node in session
        .nodes
        .iter()
        .filter(|node| audiorouter_engine::is_audio_source(node.kind) && wired(&node.id))
    {
        if node.enabled && node.bypass {
            reasons.push(input_off(session, &node.id));
        }
        if node.enabled
            && !cable_route
            && matches!(
                node.kind,
                NodeKind::EndpointLoopback | NodeKind::VirtualRenderSource
            )
        {
            reasons.push(unusable_source(session, &node.id));
        }
    }
    reasons
}
