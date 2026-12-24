//! Event loop: polls crossterm for keyboard input and refreshes the UI at 2 Hz.

use crate::app::{ActivePanel, App, ChatMessage, ChatRole};
use crate::ui;
use crossterm::event::{self, Event, KeyCode, KeyEvent, KeyModifiers, MouseEventKind};
use ratatui::prelude::*;
use std::io;
use std::path::PathBuf;
use std::time::{Duration, Instant};

/// Tick rate (500 ms → 2 refreshes/sec, matching watcher cadence).
const TICK_RATE: Duration = Duration::from_millis(500);

pub fn run_loop<B: Backend>(terminal: &mut Terminal<B>, app: &mut App) -> io::Result<()>
where
    io::Error: From<B::Error>,
{
    // Wait briefly for the watcher to produce its first snapshot.
    std::thread::sleep(Duration::from_millis(600));
    app.refresh();

    let mut last_tick = Instant::now();

    loop {
        terminal
            .draw(|f| ui::draw(f, app))
            .map_err(|e| io::Error::other(format!("{e:?}")))?;

        let timeout = TICK_RATE.saturating_sub(last_tick.elapsed());
        if event::poll(timeout)? {
            match event::read()? {
                Event::Key(key) => handle_key(app, key),
                Event::Mouse(mouse) => match mouse.kind {
                    MouseEventKind::ScrollUp if app.active_panel == ActivePanel::Processes => {
                        app.select_up();
                    }
                    MouseEventKind::ScrollDown if app.active_panel == ActivePanel::Processes => {
                        app.select_down();
                    }
                    _ => {}
                },
                Event::Resize(_, _) => {
                    // Redraw immediately at new terminal dimensions.
                }
                _ => {}
            }
        }

        if last_tick.elapsed() >= TICK_RATE {
            app.refresh();
            last_tick = Instant::now();
        }

        if app.should_quit {
            return Ok(());
        }
    }
}

fn handle_key(app: &mut App, key: KeyEvent) {
    // Global shortcuts.
    match key.code {
        KeyCode::Char('c') if key.modifiers.contains(KeyModifiers::CONTROL) => {
            app.should_quit = true;
            return;
        }
        KeyCode::Tab => {
            app.active_panel = match app.active_panel {
                ActivePanel::Processes => ActivePanel::Chat,
                ActivePanel::Chat => ActivePanel::Processes,
            };
            return;
        }
        _ => {}
    }

    match app.active_panel {
        ActivePanel::Processes => handle_process_key(app, key),
        ActivePanel::Chat => handle_chat_key(app, key),
    }
}

fn handle_process_key(app: &mut App, key: KeyEvent) {
    if let Some(pending) = app.pending_kill.clone() {
        match key.code {
            KeyCode::Char('y') | KeyCode::Char('Y') | KeyCode::Enter => {
                app.cancel_pending_kill();
                let expected = core::killer::KillIdentity {
                    pid: pending.pid,
                    start_time: Some(pending.start_time),
                    name: Some(pending.name.clone()),
                    exe_path: pending.exe_path.as_ref().map(PathBuf::from),
                };
                match core::killer::kill_process_identified(expected, &[]) {
                    Ok(_) => {
                        app.status_message =
                            Some(format!("Killed {} (PID {})", pending.name, pending.pid));
                    }
                    Err(e) => {
                        app.status_message = Some(format!(
                            "Failed to kill {} (PID {}): {}",
                            pending.name, pending.pid, e
                        ));
                    }
                }
            }
            KeyCode::Char('n') | KeyCode::Char('N') | KeyCode::Esc => {
                app.cancel_pending_kill();
                app.status_message = Some("Kill cancelled".to_string());
            }
            _ => {
                app.cancel_pending_kill();
            }
        }
        return;
    }

    match key.code {
        KeyCode::Char('q') | KeyCode::Esc => app.should_quit = true,
        KeyCode::Up | KeyCode::Char('k') => app.select_up(),
        KeyCode::Down | KeyCode::Char('j') => app.select_down(),
        KeyCode::PageUp => app.select_page_up(20),
        KeyCode::PageDown => app.select_page_down(20),
        KeyCode::Home => app.selected = 0,
        KeyCode::End => {
            app.selected = app.sorted_processes.len().saturating_sub(1);
        }
        KeyCode::Char('s') => app.next_sort(),
        KeyCode::Char('r') => app.toggle_sort_dir(),
        KeyCode::Char('K') => app.request_kill_selected(),
        _ => {}
    }
}

fn handle_chat_key(app: &mut App, key: KeyEvent) {
    match key.code {
        KeyCode::Esc => app.active_panel = ActivePanel::Processes,
        KeyCode::Char(c) if !app.chat_loading => {
            app.chat_input.push(c);
        }
        KeyCode::Backspace if !app.chat_loading => {
            app.chat_input.pop();
        }
        KeyCode::Enter => {
            if app.chat_loading || app.chat_input.trim().is_empty() {
                return;
            }
            let user_msg = app.chat_input.drain(..).collect::<String>();
            app.chat_messages.push(ChatMessage {
                role: ChatRole::User,
                text: user_msg.clone(),
            });

            // Dispatch AI request on a background thread.
            app.chat_loading = true;
            let messages_for_ai: Vec<(String, String)> = app
                .chat_messages
                .iter()
                .filter(|m| m.role == ChatRole::User || m.role == ChatRole::Ai)
                .map(|m| {
                    let role = match m.role {
                        ChatRole::User => "user",
                        ChatRole::Ai => "assistant",
                        ChatRole::System => "system",
                    };
                    (role.to_string(), m.text.clone())
                })
                .collect();

            let system_prompt = core::ai::build_chat_system_prompt_with_privacy(
                &core::watcher::get_cached_state(),
                core::settings::read_settings()
                    .ai_privacy_mode
                    .unwrap_or(false),
            );

            // Try to get an Ollama key (local model — no API key needed).
            // Fall back to trying other providers.
            let (provider, model, api_key) = resolve_ai_config();

            // We use a simple blocking approach in a spawned thread, then
            // push the result directly. The event loop will pick it up
            // on the next tick since App is not Send (single-threaded TUI).
            // We use a channel to safely transfer the response.
            let (tx, rx) = std::sync::mpsc::channel::<String>();

            std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build();
                let response = match rt {
                    Ok(rt) => rt
                        .block_on(core::ai::chat_with_tools(
                            provider,
                            &model,
                            &api_key,
                            &messages_for_ai,
                            &system_prompt,
                        ))
                        .map(|(text, _tool)| text)
                        .unwrap_or_else(|e| format!("Error: {}", e)),
                    Err(e) => format!("Runtime error: {}", e),
                };
                let _ = tx.send(response);
            });

            // Store the receiver so we can poll it on future ticks.
            // We stash it via a small trick: push a placeholder and keep
            // the rx in a thread-local. Since our TUI is single-threaded
            // this is safe.
            app.chat_messages.push(ChatMessage {
                role: ChatRole::Ai,
                text: "Pensando...".into(),
            });

            // Spin-free poll: we'll check the channel each render tick.
            PENDING_AI_RX.with(|cell| {
                *cell.borrow_mut() = Some(rx);
            });
        }
        _ => {}
    }
}

thread_local! {
    static PENDING_AI_RX: std::cell::RefCell<Option<std::sync::mpsc::Receiver<String>>> =
        const { std::cell::RefCell::new(None) };
}

/// Called from the event loop each tick to check if the AI has responded.
pub fn poll_ai_response(app: &mut App) {
    PENDING_AI_RX.with(|cell| {
        let mut slot = cell.borrow_mut();
        if let Some(rx) = slot.as_ref() {
            if let Ok(response) = rx.try_recv() {
                // Replace the placeholder "Pensando..." message.
                if let Some(last) = app.chat_messages.last_mut() {
                    if last.role == ChatRole::Ai && last.text == "Pensando..." {
                        last.text = response;
                    }
                }
                app.chat_loading = false;
                *slot = None;
            }
        }
    });
}

/// Resolve the best available AI provider + model + API key.
fn resolve_ai_config() -> (core::ai::AiProvider, String, String) {
    // Prefer Ollama (local, no key required).
    if let Ok(key) = core::ai::get_api_key(core::ai::AiProvider::Ollama) {
        return (
            core::ai::AiProvider::Ollama,
            core::ai::AiProvider::Ollama.default_model().into(),
            key,
        );
    }
    // Then Anthropic.
    if let Ok(key) = core::ai::get_api_key(core::ai::AiProvider::Anthropic) {
        return (
            core::ai::AiProvider::Anthropic,
            core::ai::AiProvider::Anthropic.default_model().into(),
            key,
        );
    }
    // Then OpenRouter (free tier).
    if let Ok(key) = core::ai::get_api_key(core::ai::AiProvider::OpenRouter) {
        return (
            core::ai::AiProvider::OpenRouter,
            core::ai::AiProvider::OpenRouter.default_model().into(),
            key,
        );
    }
    // Fallback: Ollama with empty key (works for local deployments).
    // (No OpenAI step: fleet rule forbids direct OpenAI API usage. OpenAI
    // models are reached through OpenRouter above.)
    (
        core::ai::AiProvider::Ollama,
        core::ai::AiProvider::Ollama.default_model().into(),
        String::new(),
    )
}

#[cfg(test)]
#[allow(clippy::items_after_test_module)]
mod tests {
    use super::*;
    use crate::app::SortColumn;

    /// Hermetic AI environment: replace the live OS keyring (which can block
    /// awaiting an unlock prompt in a non-interactive session) with keyring's
    /// in-memory mock, and point the spawned chat request at a closed
    /// loopback port so it fails instantly instead of reaching a real local
    /// Ollama or any network. Mock entries start empty, so every provider
    /// lookup misses and `resolve_ai_config` falls back to Ollama/no-key.
    fn hermetic_ai_env() {
        static ONCE: std::sync::Once = std::sync::Once::new();
        ONCE.call_once(|| {
            keyring_core::set_default_store(
                keyring_core::mock::Store::new().expect("mock credential store"),
            );
            std::env::set_var(
                "OMNIMON_OLLAMA_API_URL",
                "http://127.0.0.1:1/v1/chat/completions",
            );
        });
    }

    #[test]
    fn ctrl_c_sets_should_quit() {
        let mut app = App::new();
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL),
        );
        assert!(app.should_quit);
    }

    #[test]
    fn tab_toggles_active_panel() {
        let mut app = App::new();
        assert_eq!(app.active_panel, ActivePanel::Processes);
        handle_key(&mut app, KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.active_panel, ActivePanel::Chat);
        handle_key(&mut app, KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.active_panel, ActivePanel::Processes);
    }

    #[test]
    fn process_panel_q_quits() {
        let mut app = App::new();
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('q'), KeyModifiers::NONE),
        );
        assert!(app.should_quit);
    }

    #[test]
    fn process_panel_esc_quits() {
        let mut app = App::new();
        handle_key(&mut app, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert!(app.should_quit);
    }

    #[test]
    fn process_panel_sort_cycles() {
        let mut app = App::new();
        assert_eq!(app.sort_col, SortColumn::Memory);
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('s'), KeyModifiers::NONE),
        );
        assert_eq!(app.sort_col, SortColumn::Name);
    }

    #[test]
    fn chat_panel_esc_returns_to_processes() {
        let mut app = App::new();
        handle_key(&mut app, KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        assert_eq!(app.active_panel, ActivePanel::Chat);
        handle_key(&mut app, KeyEvent::new(KeyCode::Esc, KeyModifiers::NONE));
        assert_eq!(app.active_panel, ActivePanel::Processes);
    }

    fn sample_processes(n: u32) -> Vec<core::watcher::CachedProcessInfo> {
        (0..n)
            .map(|i| core::watcher::CachedProcessInfo {
                pid: i,
                name: format!("p{i}"),
                group_name: format!("g{i}"),
                memory_bytes: i as u64 * 1024,
                virtual_memory_bytes: i as u64 * 2048,
                cpu_pct: i as f32,
                exec_name: format!("p{i}"),
                exe_path: None,
                bundle_id: None,
                disk_read_bytes: 0,
                disk_write_bytes: 0,
                net_rx_bytes_per_sec: i as u64,
                net_tx_bytes_per_sec: 0,
                energy_impact_score: Some(i as f32),
                start_time: 0,
            })
            .collect()
    }

    #[test]
    fn process_panel_navigation_keys() {
        let mut app = App::new();
        app.sorted_processes = sample_processes(50);
        app.selected = 10;
        handle_key(&mut app, KeyEvent::new(KeyCode::Up, KeyModifiers::NONE));
        assert_eq!(app.selected, 9);
        handle_key(&mut app, KeyEvent::new(KeyCode::Down, KeyModifiers::NONE));
        assert_eq!(app.selected, 10);
        handle_key(&mut app, KeyEvent::new(KeyCode::Home, KeyModifiers::NONE));
        assert_eq!(app.selected, 0);
        handle_key(&mut app, KeyEvent::new(KeyCode::End, KeyModifiers::NONE));
        assert_eq!(app.selected, 49);
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::PageDown, KeyModifiers::NONE),
        );
        assert_eq!(app.selected, 49);
        handle_key(&mut app, KeyEvent::new(KeyCode::PageUp, KeyModifiers::NONE));
        assert_eq!(app.selected, 29);
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('r'), KeyModifiers::NONE),
        );
        assert!(app.sort_asc);
    }

    #[test]
    fn chat_panel_typing_and_backspace() {
        let mut app = App::new();
        handle_key(&mut app, KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE),
        );
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE),
        );
        assert_eq!(app.chat_input, "hi");
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
        );
        assert_eq!(app.chat_input, "h");
    }

    #[test]
    fn chat_enter_with_empty_input_is_noop() {
        let mut app = App::new();
        handle_key(&mut app, KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        let before = app.chat_messages.len();
        handle_key(&mut app, KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert_eq!(app.chat_messages.len(), before);
        assert!(!app.chat_loading);
    }

    #[test]
    fn resolve_ai_config_returns_provider() {
        hermetic_ai_env();
        let (provider, model, key) = resolve_ai_config();
        // Empty mock keychain: all providers miss, fallback is Ollama/no-key.
        assert_eq!(provider, core::ai::AiProvider::Ollama);
        assert_eq!(model, "llama3.2");
        assert!(key.is_empty());
    }

    #[test]
    fn poll_ai_response_without_pending_is_noop() {
        let mut app = App::new();
        poll_ai_response(&mut app);
        assert!(!app.chat_loading);
    }

    #[test]
    fn chat_enter_with_message_records_user_and_sets_loading() {
        hermetic_ai_env();
        let mut app = App::new();
        handle_key(&mut app, KeyEvent::new(KeyCode::Tab, KeyModifiers::NONE));
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('h'), KeyModifiers::NONE),
        );
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('i'), KeyModifiers::NONE),
        );
        let before = app.chat_messages.len();
        handle_key(&mut app, KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE));
        assert!(app.chat_loading);
        assert!(app.chat_input.is_empty());
        assert!(app.chat_messages.len() >= before + 2);
        assert!(app
            .chat_messages
            .iter()
            .any(|m| m.role == ChatRole::User && m.text == "hi"));
        assert!(app
            .chat_messages
            .iter()
            .any(|m| m.role == ChatRole::Ai && m.text == "Pensando..."));
    }

    #[test]
    fn poll_ai_response_replaces_pensando_placeholder() {
        let (tx, rx) = std::sync::mpsc::channel();
        tx.send("respuesta de prueba".into()).unwrap();
        PENDING_AI_RX.with(|cell| {
            *cell.borrow_mut() = Some(rx);
        });

        let mut app = App::new();
        app.chat_loading = true;
        app.chat_messages.push(ChatMessage {
            role: ChatRole::Ai,
            text: "Pensando...".into(),
        });

        poll_ai_response(&mut app);
        assert!(!app.chat_loading);
        assert_eq!(
            app.chat_messages.last().unwrap().text,
            "respuesta de prueba"
        );
    }

    #[test]
    fn chat_input_ignored_while_loading() {
        let mut app = App::new();
        app.active_panel = ActivePanel::Chat;
        app.chat_loading = true;
        app.chat_input.clear();
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('x'), KeyModifiers::NONE),
        );
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Backspace, KeyModifiers::NONE),
        );
        assert!(app.chat_input.is_empty());
    }

    #[test]
    fn process_panel_vim_keys_and_kill_do_not_panic() {
        let mut app = App::new();
        app.sorted_processes = sample_processes(3);
        app.selected = 1;
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('k'), KeyModifiers::NONE),
        );
        assert_eq!(app.selected, 0);
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('j'), KeyModifiers::NONE),
        );
        assert_eq!(app.selected, 1);
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('K'), KeyModifiers::NONE),
        );
        assert!(!app.should_quit);
    }

    #[test]
    fn kill_key_refuses_start_time_zero_without_panic() {
        let mut app = App::new();
        app.sorted_processes = sample_processes(3);
        app.sorted_processes[1].pid = 4242;
        app.sorted_processes[1].start_time = 0;
        app.selected = 1;
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('K'), KeyModifiers::NONE),
        );
        assert!(app.pending_kill.is_none());
        assert_eq!(app.sorted_processes[1].pid, 4242);
        assert!(!app.should_quit);
    }

    #[test]
    fn kill_key_requires_confirmation_and_supports_cancel() {
        let mut app = App::new();
        app.sorted_processes = sample_processes(3);
        app.sorted_processes[1].pid = 4242;
        app.sorted_processes[1].start_time = 12345;
        app.selected = 1;

        // First 'K' arms pending_kill without terminating.
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('K'), KeyModifiers::NONE),
        );
        assert_eq!(app.pending_kill.as_ref().map(|p| p.pid), Some(4242));

        // Pressing 'n' cancels cleanly.
        handle_key(
            &mut app,
            KeyEvent::new(KeyCode::Char('n'), KeyModifiers::NONE),
        );
        assert!(app.pending_kill.is_none());
        assert_eq!(app.status_message.as_deref(), Some("Kill cancelled"));
    }
}
