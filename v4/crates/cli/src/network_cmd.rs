//! `omnimon network` rendering helpers and command handler.

use super::args::{Format, NetworkProtocolArg, NetworkView, EXIT_ERR, EXIT_USAGE};
use super::cli_startup_wait;
use super::system_cmds::truncate_display;
use core::metrics::format_bytes;
use core::network_analysis::NetworkFilter;
use core::watcher;

pub(super) fn build_network_filter(
    protocol: Option<NetworkProtocolArg>,
    port: Option<u16>,
) -> NetworkFilter {
    NetworkFilter {
        protocols: protocol.map(|value| vec![value.to_protocol()]),
        ports: port.map(|value| vec![value]),
        ..Default::default()
    }
}

pub(super) fn top_network_processes(
    state: &watcher::SystemState,
    limit: usize,
) -> Vec<core::network::ProcessNetworkThroughput> {
    state
        .top_network_processes
        .iter()
        .take(limit)
        .cloned()
        .collect()
}

pub(super) fn determine_network_view(
    connections: bool,
    alerts: bool,
    _top: bool,
    protocol: Option<NetworkProtocolArg>,
    port: Option<u16>,
) -> NetworkView {
    if connections || protocol.is_some() || port.is_some() {
        NetworkView::Connections
    } else if alerts {
        NetworkView::Alerts
    } else {
        NetworkView::Top
    }
}

pub(super) fn print_network_text(
    state: &watcher::SystemState,
    view: NetworkView,
    filter: &NetworkFilter,
) {
    println!("OmniMon Network Telemetry");
    println!();
    println!(
        "  Backend:   {} (DPI: {})",
        state.net_capture_backend,
        if state.net_dpi_active {
            "active"
        } else {
            "inactive"
        }
    );
    println!(
        "  Global:    rx {} /s   tx {} /s",
        format_bytes(state.net_rx_bytes_per_sec),
        format_bytes(state.net_tx_bytes_per_sec)
    );

    match view {
        NetworkView::Connections => {
            let connections = watcher::get_filtered_connections(filter);
            println!();
            println!("  Filtered connections:");
            println!(
                "  {:>6}  {:<18}  {:>5}  {:<18}  {:>5}  {:<5}  {:<12}",
                "PID", "LOCAL", "PORT", "REMOTE", "PORT", "PROTO", "STATE"
            );
            println!("  {}", "-".repeat(88));
            for conn in &connections {
                let remote_label = conn
                    .remote_hostname
                    .as_deref()
                    .map(str::to_string)
                    .unwrap_or_else(|| conn.remote_addr.to_string());
                println!(
                    "  {:>6}  {:<18}  {:>5}  {:<18}  {:>5}  {:<5}  {:<12}",
                    conn.pid,
                    conn.local_addr,
                    conn.local_port,
                    truncate_display(&remote_label, 18),
                    conn.remote_port,
                    conn.protocol,
                    format!("{:?}", conn.state)
                );
            }
            if connections.is_empty() {
                println!("  (no matching connections captured yet)");
            }
        }
        NetworkView::Alerts => {
            println!();
            println!("  Network alerts:");
            println!(
                "  {:<10}  {:<12}  {:<18}  MESSAGE",
                "SEVERITY", "RULE", "DESTINATION"
            );
            println!("  {}", "-".repeat(90));
            for alert in &state.network_alerts {
                println!(
                    "  {:<10}  {:<12}  {:<18}  {}",
                    format!("{:?}", alert.severity),
                    truncate_display(&alert.rule_id, 12),
                    truncate_display(alert.destination.as_deref().unwrap_or("-"), 18),
                    alert.message
                );
            }
            if state.network_alerts.is_empty() {
                println!("  (no network alerts fired yet)");
            }
        }
        NetworkView::Top => {
            let top_processes = top_network_processes(state, 10);
            println!();
            println!("  Top 10 processes by throughput:");
            println!(
                "  {:>6}  {:<18}  {:>12}  {:>12}  {:>8}  {:>8}",
                "PID", "NAME", "RX/s", "TX/s", "TCP/s", "UDP/s"
            );
            println!("  {}", "-".repeat(78));
            for process in &top_processes {
                println!(
                    "  {:>6}  {:<18}  {:>12}  {:>12}  {:>8}  {:>8}",
                    process.pid,
                    truncate_display(process.process_name.as_deref().unwrap_or("unknown"), 18),
                    format_bytes(process.rx_bytes_per_sec),
                    format_bytes(process.tx_bytes_per_sec),
                    process.tcp_packets_per_sec,
                    process.udp_packets_per_sec
                );
            }
            if top_processes.is_empty() {
                println!("  (no network activity captured yet)");
            }
        }
    }
}

pub(super) fn build_network_json_value(
    state: &watcher::SystemState,
    view: NetworkView,
    filter: &NetworkFilter,
) -> serde_json::Value {
    match view {
        NetworkView::Connections => serde_json::json!({
            "view": "connections",
            "net_rx_bytes_per_sec": state.net_rx_bytes_per_sec,
            "net_tx_bytes_per_sec": state.net_tx_bytes_per_sec,
            "capture_backend": state.net_capture_backend,
            "dpi_active": state.net_dpi_active,
            "filters": filter,
            "connections": watcher::get_filtered_connections(filter),
        }),
        NetworkView::Alerts => serde_json::json!({
            "view": "alerts",
            "net_rx_bytes_per_sec": state.net_rx_bytes_per_sec,
            "net_tx_bytes_per_sec": state.net_tx_bytes_per_sec,
            "capture_backend": state.net_capture_backend,
            "dpi_active": state.net_dpi_active,
            "alerts": state.network_alerts,
        }),
        NetworkView::Top => serde_json::json!({
            "view": "top",
            "net_rx_bytes_per_sec": state.net_rx_bytes_per_sec,
            "net_tx_bytes_per_sec": state.net_tx_bytes_per_sec,
            "capture_backend": state.net_capture_backend,
            "dpi_active": state.net_dpi_active,
            "top_processes": top_network_processes(state, 10),
        }),
    }
}

pub(super) fn format_network_json(
    state: &watcher::SystemState,
    view: NetworkView,
    filter: &NetworkFilter,
    compact: bool,
) -> Result<String, i32> {
    let output = build_network_json_value(state, view, filter);
    let serialized = if compact {
        serde_json::to_string(&output)
    } else {
        serde_json::to_string_pretty(&output)
    };
    serialized.map_err(|e| {
        eprintln!("Error serializing network JSON: {e}");
        EXIT_ERR
    })
}

pub(super) fn print_network_json(
    state: &watcher::SystemState,
    view: NetworkView,
    filter: &NetworkFilter,
    compact: bool,
) -> Result<(), i32> {
    println!("{}", format_network_json(state, view, filter, compact)?);
    Ok(())
}

pub(super) fn render_network_view(
    format: &Format,
    view: NetworkView,
    filter: &NetworkFilter,
    compact: bool,
) -> Result<(), i32> {
    let state = watcher::get_cached_state();
    match format {
        Format::Json => print_network_json(&state, view, filter, compact),
        Format::Text => {
            print_network_text(&state, view, filter);
            Ok(())
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn handle_network(
    format: &Format,
    connections: bool,
    filter: Option<NetworkProtocolArg>,
    port: Option<u16>,
    alerts: bool,
    top: bool,
    watch: bool,
    watch_interval_ms: u64,
    watch_iterations: Option<u32>,
) -> Result<(), i32> {
    if watch && (watch_interval_ms == 0 || watch_iterations == Some(0)) {
        eprintln!("Error: --watch-interval-ms and --watch-iterations must be greater than 0");
        return Err(EXIT_USAGE);
    }
    watcher::start_watcher();
    cli_startup_wait();

    let view = determine_network_view(connections, alerts, top, filter, port);
    let connection_filter = build_network_filter(filter, port);

    if watch {
        if matches!(format, Format::Text) {
            println!(
                "Watching network telemetry every {} ms (Ctrl+C para salir)...",
                watch_interval_ms
            );
        }

        let mut remaining = watch_iterations;
        loop {
            render_network_view(format, view, &connection_filter, true)?;
            if let Some(ref mut iterations) = remaining {
                if *iterations == 1 {
                    break;
                }
                *iterations -= 1;
            }
            if matches!(format, Format::Text) {
                println!();
            }
            std::thread::sleep(std::time::Duration::from_millis(watch_interval_ms));
        }
    } else {
        render_network_view(format, view, &connection_filter, false)?;
    }
    Ok(())
}
