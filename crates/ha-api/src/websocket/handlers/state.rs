//! State handlers: get_states, get_config, get_services

use std::sync::Arc;

use ha_config::ConfigApiSurface;
use tokio::sync::mpsc;

use crate::error::WsResult;
use crate::websocket::connection::ActiveConnection;
use crate::websocket::types::OutgoingMessage;

use super::send_result;

/// Handle get_states command
pub async fn handle_get_states(
    conn: &Arc<ActiveConnection>,
    id: u64,
    tx: &mpsc::Sender<OutgoingMessage>,
) -> WsResult<()> {
    let states = conn.state.state_machine.all();
    let state_list: Vec<serde_json::Value> = states
        .iter()
        .map(|s| {
            serde_json::json!({
                "entity_id": s.entity_id.to_string(),
                "state": s.state,
                "attributes": s.attributes,
                "last_changed": s.last_changed.to_rfc3339(),
                "last_updated": s.last_updated.to_rfc3339(),
                "last_reported": s.last_reported.to_rfc3339(),
                "context": {
                    "id": s.context.id.to_string(),
                    "parent_id": s.context.parent_id,
                    "user_id": s.context.user_id,
                }
            })
        })
        .collect();

    send_result(id, serde_json::Value::Array(state_list), tx).await
}

/// Handle get_config command
pub async fn handle_get_config(
    conn: &Arc<ActiveConnection>,
    id: u64,
    tx: &mpsc::Sender<OutgoingMessage>,
) -> WsResult<()> {
    let response = conn.state.config.public_api_response(
        env!("CARGO_PKG_VERSION"),
        &conn.state.components,
        ConfigApiSurface::WebSocket,
    );
    send_result(id, serde_json::to_value(response)?, tx).await
}

/// Handle get_services command
pub async fn handle_get_services(
    conn: &Arc<ActiveConnection>,
    id: u64,
    tx: &mpsc::Sender<OutgoingMessage>,
) -> WsResult<()> {
    let all_services = conn.state.service_registry.all_services();

    let mut services_map = serde_json::Map::new();
    for (domain, service_list) in all_services {
        let mut domain_services = serde_json::Map::new();
        for service_desc in service_list {
            domain_services.insert(
                service_desc.service.clone(),
                serde_json::json!({
                    "name": service_desc.name,
                    "description": service_desc.description,
                    "fields": {},
                    "target": service_desc.target,
                }),
            );
        }
        services_map.insert(domain, serde_json::Value::Object(domain_services));
    }

    send_result(id, serde_json::Value::Object(services_map), tx).await
}
