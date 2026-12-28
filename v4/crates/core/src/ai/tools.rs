pub(super) fn execute_close_connection(
    args: &serde_json::Value,
    state: &crate::watcher::SystemState,
) -> ToolResult {
    let pid = args.get("pid").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
    let dst_ip = args.get("dst_ip").and_then(|v| v.as_str()).unwrap_or("");
    let dst_port = args.get("dst_port").and_then(|v| v.as_u64()).unwrap_or(0) as u16;

    if pid == 0 || dst_ip.is_empty() || dst_port == 0 {
        return tool_result(
            "close_connection",
            false,
            "Missing required fields (pid, dst_ip, dst_port)",
        );
    }
    let Some(proc_info) = state.cached_process_info.iter().find(|p| p.pid == pid) else {
        return tool_result(
            "close_connection",
            false,
            format!("tool_process_not_found:{}", pid),
        );
    };
    if proc_info.start_time == 0 {
        return tool_result(
            "close_connection",
            false,
            format!("tool_process_missing_start_time:{}", pid),
        );
    }

    // Return a deferred instruction so the frontend can dispatch an IPC command.
    // dst_ip puede ser IPv6 (con ':'): el payload es la vía sin ambigüedad (#304).
    tool_result_with_payload(
        "close_connection",
        true,
        format!(
            "close_connection:{}:{}:{}:{}",
            pid, dst_ip, dst_port, proc_info.start_time
        ),
        serde_json::json!({
            "pid": pid,
            "dst_ip": dst_ip,
            "dst_port": dst_port,
            "start_time": proc_info.start_time,
        }),
    )
}

use super::provider::{BYTES_PER_GB, BYTES_PER_MB};
use super::validation::validate_tool_call;
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

/// Result of a tool call executed by the backend.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ToolResult {
    pub tool: String,
    pub success: bool,
    pub details: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payload: Option<serde_json::Value>,
}

pub(super) fn tool_result(tool: &str, success: bool, details: impl Into<String>) -> ToolResult {
    ToolResult {
        tool: tool.into(),
        success,
        details: details.into(),
        payload: None,
    }
}

/// Como [`tool_result`] pero con payload estructurado: los valores que
/// contienen ':' (IPv6, nombres de proceso POSIX) no sobreviven a un
/// `details` delimitado por ':'; el frontend debe leer el payload (#304).
pub(super) fn tool_result_with_payload(
    tool: &str,
    success: bool,
    details: impl Into<String>,
    payload: serde_json::Value,
) -> ToolResult {
    ToolResult {
        tool: tool.into(),
        success,
        details: details.into(),
        payload: Some(payload),
    }
}

/// Full response from the AI chat endpoint.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChatResponse {
    pub reply: String,
    pub tool_call: Option<ToolResult>,
}

/// Produce a stable 24-bit pseudonymous token for `input`. Shared by every
/// privacy-mode helper so identical strings map to the same token across all
/// redaction surfaces (name, path, URL, etc.).
pub(crate) fn pseudonym(input: &str) -> u32 {
    let mut hasher = DefaultHasher::new();
    input.hash(&mut hasher);
    (hasher.finish() & 0x00FF_FFFF) as u32
}

/// Parsed tool call from AI response.
#[derive(Debug, Clone, Deserialize)]
pub struct RawToolCall {
    pub tool: String,
    pub args: serde_json::Value,
    #[serde(default)]
    pub reason: String,
}

/// Tries to extract a JSON tool call from the AI response text.
pub(super) fn parse_tool_call(text: &str) -> Option<RawToolCall> {
    // Find the first JSON object in the response
    let start = text.find('{')?;
    let mut depth = 0;
    let mut end = start;
    for (i, ch) in text[start..].char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    end = start + i + 1;
                    break;
                }
            }
            _ => {}
        }
    }
    let json_str = &text[start..end];
    // #165 H11-core: a malformed first JSON object used to vanish
    // through `.ok()?` with no trace; log a bounded debug snippet
    // (200 chars) so a broken model reply is diagnosable, while the
    // `None` contract (no tool call) stays unchanged.
    let call: RawToolCall = match serde_json::from_str(json_str) {
        Ok(call) => call,
        Err(e) => {
            tracing::debug!(
                "parse_tool_call: first JSON object failed to parse as a tool call \
                 ({e}); snippet={:?}",
                json_str.chars().take(200).collect::<String>()
            );
            return None;
        }
    };
    validate_tool_call(call).ok()
}

/// Executes a validated tool call against the real OS.
///
/// **Important**: Destructive actions (`kill_process`, `kill_by_name`) are NOT
/// executed server-side. Instead, they return a deferred instruction so the
/// frontend can present a confirmation dialog before dispatching the actual
/// `kill_process` / `kill_processes` IPC command. This prevents silent kills
/// that bypass user consent.
pub fn execute_tool_call(
    call_tool: &str,
    args: &serde_json::Value,
    state: &crate::watcher::SystemState,
) -> ToolResult {
    match call_tool {
        "kill_process" => {
            let pid = args["pid"].as_u64().unwrap_or(0) as u32;
            if pid == 0 {
                return tool_result("kill_process", false, "tool_invalid_pid:0");
            }
            // Verify PID exists in current state — but do NOT kill it here.
            // The frontend must confirm and dispatch the IPC kill command.
            let Some(proc_info) = state.cached_process_info.iter().find(|p| p.pid == pid) else {
                return tool_result(
                    "kill_process",
                    false,
                    format!("tool_process_not_found:{}", pid),
                );
            };
            if proc_info.start_time == 0 {
                return tool_result(
                    "kill_process",
                    false,
                    format!("tool_process_missing_start_time:{}", pid),
                );
            }

            tool_result_with_payload(
                "kill_process",
                true,
                format!(
                    "kill_process:{}:{}:{}",
                    pid, proc_info.name, proc_info.start_time
                ),
                serde_json::json!({
                    "pid": pid,
                    "name": proc_info.name,
                    "start_time": proc_info.start_time,
                }),
            )
        }
        "kill_by_name" => {
            let name = args["name"].as_str().unwrap_or("");
            if name.is_empty() {
                return tool_result("kill_by_name", false, "tool_no_process_name");
            }
            let name_lower = name.to_lowercase();
            let matching: Vec<(u32, u64)> = state
                .cached_process_info
                .iter()
                .filter(|p| p.name.to_lowercase().contains(&name_lower) && p.start_time > 0)
                .map(|p| (p.pid, p.start_time))
                .collect();

            if matching.is_empty() {
                return tool_result(
                    "kill_by_name",
                    false,
                    format!("tool_no_processes_matched:{}", name),
                );
            }

            let pids_csv = matching
                .iter()
                .map(|(pid, start)| format!("{pid}@{start}"))
                .collect::<Vec<_>>()
                .join(",");

            tool_result_with_payload(
                "kill_by_name",
                true,
                format!("kill_by_name:{}:{}", name, pids_csv),
                serde_json::json!({
                    "name": name,
                    "targets": matching
                        .iter()
                        .map(|(pid, start)| serde_json::json!({ "pid": pid, "start_time": start }))
                        .collect::<Vec<_>>(),
                }),
            )
        }
        "close_tabs" => {
            let pattern = args.get("pattern").and_then(|v| v.as_str()).unwrap_or("");
            let except = args.get("except").and_then(|v| v.as_str()).unwrap_or("");

            if !except.is_empty() {
                tool_result("close_tabs", true, format!("close_tabs_except:{}", except))
            } else if !pattern.is_empty() {
                tool_result("close_tabs", true, format!("close_tabs:{}", pattern))
            } else {
                tool_result("close_tabs", false, "tool_close_tabs_missing_pattern")
            }
        }
        "add_automation_rule" => {
            let id = args["id"].as_str().unwrap_or("");
            let process_pattern = args["process_pattern"].as_str().unwrap_or("");
            if id.is_empty() || process_pattern.is_empty() {
                return tool_result(
                    "add_automation_rule",
                    false,
                    "tool_automation_rule_missing_fields",
                );
            }
            // El schema del rules_engine core no tiene kind de CPU
            // (RuleKind no lo incluye): una regla "cpu" se persistiría como
            // ProcessMemory sin umbral (que nunca dispara) reportando
            // éxito. Fallo explícito en su lugar (#331); las reglas CPU
            // viven en el AutomationRule del desktop, que intercepta esta
            // tool antes de llegar aquí.
            if args["metric"].as_str() == Some("cpu") {
                return tool_result(
                    "add_automation_rule",
                    false,
                    "tool_automation_rule_unsupported_metric",
                );
            }
            let call = RawToolCall {
                tool: "add_automation_rule".to_string(),
                args: args.clone(),
                reason: String::new(),
            };
            match validate_tool_call(call) {
                Ok(_) => {
                    let metric = args["metric"].as_str().unwrap_or("cpu");
                    let threshold = args["threshold"].as_f64().unwrap_or(0.0);
                    let duration_secs = args["duration_secs"].as_u64().unwrap_or(30);
                    let action = args["action"].as_str().unwrap_or("alert");
                    let mut rules = crate::rules_engine::active_rules();
                    rules.retain(|r| r.id != id);
                    rules.push(crate::rules_engine::AlertRule {
                        id: id.to_string(),
                        name: format!(
                            "{} {} > {} for {}s ({})",
                            process_pattern, metric, threshold, duration_secs, action
                        ),
                        enabled: true,
                        kind: crate::rules_engine::RuleKind::ProcessMemory,
                        process_contains: Some(process_pattern.to_string()),
                        country_code: None,
                        destination_ip: None,
                        destination_cidr: None,
                        destination_port: None,
                        protocol: None,
                        process_memory_mb_gt: if metric == "ram" {
                            Some(threshold.ceil().max(1.0) as u64)
                        } else {
                            None
                        },
                        mitre_technique_id: None,
                        temporal_correlation: None,
                    });
                    let rule_json = serde_json::json!({
                        "schema_version": crate::rules_engine::AI_RULES_SCHEMA_VERSION,
                        "rules": rules,
                    });
                    match crate::rules_engine::upsert_rules_from_ai_json(&rule_json.to_string()) {
                        Ok(count) => tool_result(
                            "add_automation_rule",
                            true,
                            format!(
                                "Added {} automation rule(s): {} on {} {} > {}",
                                count, id, process_pattern, metric, threshold
                            ),
                        ),
                        Err(e) => tool_result(
                            "add_automation_rule",
                            false,
                            format!("tool_automation_rule_add_failed:{}", e),
                        ),
                    }
                }
                Err(e) => tool_result(
                    "add_automation_rule",
                    false,
                    format!("tool_automation_rule_add_failed:{}", e),
                ),
            }
        }
        "remove_automation_rule" => {
            let id = args["id"].as_str().unwrap_or("");
            if id.is_empty() {
                return tool_result(
                    "remove_automation_rule",
                    false,
                    "tool_automation_rule_id_missing",
                );
            }
            match crate::rules_engine::remove_rule_by_id(id) {
                Ok(removed) => tool_result(
                    "remove_automation_rule",
                    removed,
                    if removed {
                        "automation_rule_removed"
                    } else {
                        "tool_automation_rule_not_found"
                    },
                ),
                Err(e) => tool_result(
                    "remove_automation_rule",
                    false,
                    format!("tool_automation_rule_remove_failed:{}", e),
                ),
            }
        }
        "get_process_details" => execute_get_process_details(args, state),
        "get_network_details" => execute_get_network_details(args, state),
        "run_security_scan" => execute_run_security_scan(state),
        "explain_process" => execute_explain_process(args, state),
        "get_system_summary" => execute_get_system_summary(state),
        "close_connection" => execute_close_connection(args, state),

        _ => ToolResult {
            tool: call_tool.into(),
            success: false,
            details: format!("tool_unknown:{}", call_tool),
            payload: None,
        },
    }
}

pub(super) fn execute_get_process_details(
    args: &serde_json::Value,
    state: &crate::watcher::SystemState,
) -> ToolResult {
    let pid = args
        .get("pid")
        .and_then(|value| value.as_u64())
        .map(|value| value as u32);
    let name = args
        .get("name")
        .and_then(|value| value.as_str())
        .map(|value| value.to_lowercase());

    let found = state.cached_process_info.iter().find(|proc| {
        pid.map(|candidate| proc.pid == candidate).unwrap_or(false)
            || name
                .as_ref()
                .map(|candidate| proc.name.to_lowercase().contains(candidate))
                .unwrap_or(false)
    });

    if let Some(proc) = found {
        return ToolResult {
            tool: "get_process_details".into(),
            success: true,
            details: "tool_process_details_ready".into(),
            payload: Some(json!({
                "pid": proc.pid,
                "name": proc.name,
                "cpu_pct": proc.cpu_pct,
                "ram_mb": (proc.memory_bytes as f64 / BYTES_PER_MB).round(),
                "state": proc.group_name,
                "exe_path": proc.exe_path,
                "bundle_id": proc.bundle_id,
            })),
        };
    }

    tool_result(
        "get_process_details",
        false,
        "tool_process_details_not_found",
    )
}

pub(super) fn execute_get_network_details(
    args: &serde_json::Value,
    state: &crate::watcher::SystemState,
) -> ToolResult {
    let process = args
        .get("process")
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_lowercase();
    let matches = state
        .recent_network_connections
        .iter()
        .filter(|event| {
            state
                .cached_process_info
                .iter()
                .any(|proc| proc.pid == event.pid && proc.name.to_lowercase().contains(&process))
        })
        .take(12)
        .map(|event| {
            json!({
                "pid": event.pid,
                "dst_ip": event.dst_ip,
                "dst_port": event.dst_port,
                "protocol": format!("{:?}", event.protocol),
                "bytes": event.bytes,
            })
        })
        .collect::<Vec<_>>();

    ToolResult {
        tool: "get_network_details".into(),
        success: !matches.is_empty(),
        details: if matches.is_empty() {
            "tool_network_details_none".into()
        } else {
            "tool_network_details_found".into()
        },
        payload: Some(json!({ "connections": matches })),
    }
}

pub(super) fn execute_run_security_scan(state: &crate::watcher::SystemState) -> ToolResult {
    let findings = state
        .mitre_network_alerts
        .iter()
        .map(|label| {
            json!({
                "pid": label.pid,
                "process_name": label.process_name,
                "severity": if label.confidence >= 0.85 { "high" } else { "medium" },
                "context": label.context,
            })
        })
        .collect::<Vec<_>>();

    ToolResult {
        tool: "run_security_scan".into(),
        success: true,
        details: "tool_security_scan_completed".into(),
        payload: Some(json!({ "findings": findings })),
    }
}

pub(super) fn execute_explain_process(
    args: &serde_json::Value,
    state: &crate::watcher::SystemState,
) -> ToolResult {
    let name = args
        .get("name")
        .and_then(|value| value.as_str())
        .unwrap_or("")
        .to_lowercase();

    if let Some(proc) = state
        .cached_process_info
        .iter()
        .find(|proc| proc.name.to_lowercase().contains(&name))
    {
        return ToolResult {
            tool: "explain_process".into(),
            success: true,
            details: "tool_process_explanation_ready".into(),
            payload: Some(json!({
                "name": proc.name,
                "pid": proc.pid,
                "group": proc.group_name,
                "exe_path": proc.exe_path,
                "bundle_id": proc.bundle_id,
            })),
        };
    }

    tool_result(
        "explain_process",
        false,
        "tool_process_explanation_unavailable",
    )
}

pub(super) fn execute_get_system_summary(state: &crate::watcher::SystemState) -> ToolResult {
    ToolResult {
        tool: "get_system_summary".into(),
        success: true,
        details: "tool_system_summary_ready".into(),
        payload: Some(json!({
            "cpu_pct": state.cpu_usage_percent,
            "ram_used_gb": ((state.used_memory_bytes as f64 / BYTES_PER_GB) * 10.0).round() / 10.0,
            "ram_total_gb": ((state.total_memory_bytes as f64 / BYTES_PER_GB) * 10.0).round() / 10.0,
            "swap_mb": state.swap_used_mb,
            "net_rx_bytes_per_sec": state.net_rx_bytes_per_sec,
            "net_tx_bytes_per_sec": state.net_tx_bytes_per_sec,
        })),
    }
}
