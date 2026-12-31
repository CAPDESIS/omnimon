use super::manifest::*;
use super::sandbox::*;
use std::collections::BTreeMap;
use std::path::Path;
use std::time::{Duration, Instant};

use super::*;

// --- sanitize_file_stem ---

#[test]
fn sanitize_valid_lua_file() {
    assert_eq!(sanitize_file_stem("my-plugin.lua").unwrap(), "my-plugin");
}

#[test]
fn sanitize_uppercase_extension() {
    assert_eq!(sanitize_file_stem("Hello.LUA").unwrap(), "hello");
}

#[test]
fn sanitize_special_chars_replaced() {
    assert_eq!(
        sanitize_file_stem("my cool_plugin!@#.lua").unwrap(),
        "my-cool-plugin"
    );
}

#[test]
fn sanitize_consecutive_dashes_collapsed() {
    assert_eq!(sanitize_file_stem("a---b___c   d.lua").unwrap(), "a-b-c-d");
}

#[test]
fn sanitize_leading_trailing_dashes_trimmed() {
    assert_eq!(sanitize_file_stem("--name--.lua").unwrap(), "name");
}

#[test]
fn sanitize_rejects_non_lua_extension() {
    let err = sanitize_file_stem("script.py").unwrap_err();
    assert!(err.contains(".lua"));
}

#[test]
fn sanitize_rejects_no_extension() {
    let err = sanitize_file_stem("noext").unwrap_err();
    assert!(err.contains(".lua"));
}

#[test]
fn sanitize_rejects_empty_stem() {
    let err = sanitize_file_stem("!@#.lua").unwrap_err();
    assert!(err.contains("ASCII"));
}

// --- humanize_plugin_id ---

#[test]
fn humanize_simple_id() {
    assert_eq!(humanize_plugin_id("my-plugin"), "My Plugin");
}

#[test]
fn humanize_single_word() {
    assert_eq!(humanize_plugin_id("monitor"), "Monitor");
}

#[test]
fn humanize_empty_string() {
    assert_eq!(humanize_plugin_id(""), "");
}

#[test]
fn humanize_skips_empty_segments() {
    assert_eq!(humanize_plugin_id("a--b"), "A B");
}

#[test]
fn humanize_lowercases_rest() {
    assert_eq!(humanize_plugin_id("CPU-MONITOR"), "Cpu Monitor");
}

// --- truncate_string ---

#[test]
fn truncate_none_returns_none() {
    assert_eq!(truncate_string(None), None);
}

#[test]
fn truncate_empty_returns_none() {
    assert_eq!(truncate_string(Some("".to_string())), None);
}

#[test]
fn truncate_whitespace_only_returns_none() {
    assert_eq!(truncate_string(Some("   ".to_string())), None);
}

#[test]
fn truncate_normal_string() {
    assert_eq!(
        truncate_string(Some("hello world".to_string())),
        Some("hello world".to_string())
    );
}

#[test]
fn truncate_strips_non_printable() {
    assert_eq!(
        truncate_string(Some("abc\x00def\x01ghi".to_string())),
        Some("abcdefghi".to_string())
    );
}

#[test]
fn truncate_respects_max_length() {
    let long = "a".repeat(200);
    let result = truncate_string(Some(long)).unwrap();
    assert!(result.len() <= MAX_TEXT_FIELD_BYTES);
}

// --- validate_metrics ---

fn make_metric_input(name: &str, value: f64) -> PluginMetricInput {
    PluginMetricInput {
        name: name.to_string(),
        label: None,
        kind: None,
        value,
        unit: None,
        tags: BTreeMap::new(),
    }
}

#[test]
fn validate_empty_metrics() {
    let result = validate_metrics(vec![]);
    assert!(result.is_ok());
    assert!(result.unwrap().is_empty());
}

#[test]
fn validate_valid_metric() {
    let metrics = validate_metrics(vec![make_metric_input("cpu_load", 42.5)]).unwrap();
    assert_eq!(metrics.len(), 1);
    assert_eq!(metrics[0].name, "cpu_load");
    assert_eq!(metrics[0].value, 42.5);
    assert_eq!(metrics[0].kind, "gauge"); // default kind
}

#[test]
fn validate_rejects_nan() {
    let result = validate_metrics(vec![make_metric_input("bad", f64::NAN)]);
    assert!(result.is_err());
    assert!(result.unwrap_err().contains("finite"));
}

#[test]
fn validate_rejects_infinity() {
    let result = validate_metrics(vec![make_metric_input("bad", f64::INFINITY)]);
    assert!(result.is_err());
    assert!(result.unwrap_err().contains("finite"));
}

#[test]
fn validate_rejects_too_many_metrics() {
    let metrics: Vec<_> = (0..MAX_METRICS_PER_PLUGIN + 1)
        .map(|i| make_metric_input(&format!("m{i}"), i as f64))
        .collect();
    let result = validate_metrics(metrics);
    assert!(result.is_err());
    assert!(result.unwrap_err().contains("too many"));
}

#[test]
fn validate_rejects_too_many_tags() {
    let mut tags = BTreeMap::new();
    for i in 0..MAX_TAGS_PER_METRIC + 1 {
        tags.insert(format!("k{i}"), format!("v{i}"));
    }
    let input = PluginMetricInput {
        name: "tagged".to_string(),
        label: None,
        kind: None,
        value: 1.0,
        unit: None,
        tags,
    };
    let result = validate_metrics(vec![input]);
    assert!(result.is_err());
    assert!(result.unwrap_err().contains("too many tags"));
}

#[test]
fn validate_rejects_unsupported_kind() {
    let input = PluginMetricInput {
        name: "test".to_string(),
        label: None,
        kind: Some("histogram".to_string()),
        value: 1.0,
        unit: None,
        tags: BTreeMap::new(),
    };
    let result = validate_metrics(vec![input]);
    assert!(result.is_err());
    assert!(result.unwrap_err().contains("unsupported kind"));
}

#[test]
fn validate_accepts_counter_kind() {
    let input = PluginMetricInput {
        name: "requests".to_string(),
        label: None,
        kind: Some("counter".to_string()),
        value: 100.0,
        unit: None,
        tags: BTreeMap::new(),
    };
    let metrics = validate_metrics(vec![input]).unwrap();
    assert_eq!(metrics[0].kind, "counter");
}

#[test]
fn validate_rounds_value_to_two_decimals() {
    let metrics = validate_metrics(vec![make_metric_input("precise", 4.56789)]).unwrap();
    assert!((metrics[0].value - 4.57).abs() < 0.01);
}

#[test]
fn validate_rejects_empty_metric_name() {
    let input = PluginMetricInput {
        name: "   ".to_string(),
        label: None,
        kind: None,
        value: 1.0,
        unit: None,
        tags: BTreeMap::new(),
    };
    let result = validate_metrics(vec![input]);
    assert!(result.is_err());
    assert!(result.unwrap_err().contains("empty"));
}

// --- descriptor_from ---

fn make_stored_plugin(id: &str) -> StoredPlugin {
    StoredPlugin {
        id: id.to_string(),
        name: format!("Plugin {id}"),
        file_name: format!("{id}.lua"),
        script_path: format!("/tmp/{id}.lua"),
        enabled: true,
        description: Some("A test plugin".to_string()),
        version: Some("1.0.0".to_string()),
    }
}

#[test]
fn descriptor_from_with_runtime() {
    let plugin = make_stored_plugin("cpu-monitor");
    let runtime = PluginRunState {
        status: "ok".to_string(),
        last_error: None,
        last_run_ms: Some(12345),
        last_duration_ms: Some(50),
        metrics: vec![],
    };
    let desc = descriptor_from(&plugin, Some(&runtime));
    assert_eq!(desc.id, "cpu-monitor");
    assert_eq!(desc.status, "ok");
    assert!(desc.enabled);
    assert_eq!(desc.last_run_ms, Some(12345));
}

#[test]
fn descriptor_from_without_runtime_enabled() {
    let plugin = make_stored_plugin("test");
    let desc = descriptor_from(&plugin, None);
    assert_eq!(desc.status, "idle");
    assert!(desc.last_error.is_none());
}

#[test]
fn descriptor_from_without_runtime_disabled() {
    let mut plugin = make_stored_plugin("test");
    plugin.enabled = false;
    let desc = descriptor_from(&plugin, None);
    assert_eq!(desc.status, "disabled");
}

// --- manifest persistence ---

#[test]
fn manifest_roundtrip() {
    let dir = std::env::temp_dir().join("omnimon_test_manifest");
    let _ = fs::create_dir_all(&dir);
    let path = dir.join("test_index.json");

    let plugins = vec![make_stored_plugin("alpha"), make_stored_plugin("beta")];
    save_manifest(&path, &plugins).unwrap();

    let loaded = load_manifest(&path).manifest;
    assert_eq!(loaded.plugins.len(), 2);
    assert_eq!(loaded.plugins[0].id, "alpha");
    assert_eq!(loaded.plugins[1].id, "beta");
    assert_eq!(loaded.schema_version, 1);

    let _ = fs::remove_file(&path);
    let _ = fs::remove_dir(&dir);
}

#[test]
fn load_missing_manifest_returns_default() {
    let manifest = load_manifest(Path::new("/tmp/nonexistent_manifest_xyz.json")).manifest;
    assert!(manifest.plugins.is_empty());
    // default_manifest_schema() returns 1 but PluginManifest::default() uses
    // serde's Default for u32 which is 0
    assert_eq!(manifest.schema_version, 0);
}

#[test]
fn future_schema_manifest_is_left_intact_and_engine_is_read_only() {
    let root = std::env::temp_dir().join(format!("omnimon_future_manifest_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let path = root.join(MANIFEST_FILENAME);
    let original = r#"{"schema_version":2,"plugins":[{"id":"alpha","name":"A","file_name":"alpha.lua","script_path":"x","enabled":true,"new_field":7}]}"#;
    fs::write(&path, original).unwrap();

    let loaded = load_manifest(&path);
    assert!(loaded.manifest.plugins.is_empty());
    assert!(loaded.read_only_reason.is_some());

    let engine = PluginEngine::from_root(root.clone()).unwrap();
    assert!(engine.list_plugins().is_empty());
    let err = engine
        .install_plugin("beta.lua".into(), OK_SCRIPT.into())
        .unwrap_err();
    assert!(err.contains("newer than supported"), "{err}");
    assert!(engine.set_enabled("alpha", false).is_err());
    assert!(engine.remove_plugin("alpha").is_err());

    // Same file, same bytes, no backup sibling and no new script: an
    // upgrade back to the newer schema finds the inventory unchanged.
    assert_eq!(fs::read_to_string(&path).unwrap(), original);
    let names: Vec<String> = fs::read_dir(&root)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(!names.iter().any(|n| n.contains(".corrupt-")), "{names:?}");
    assert!(!root.join("scripts").join("beta.lua").exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn failed_install_leaves_no_plugin_and_no_script() {
    let root = std::env::temp_dir().join(format!("omnimon_failed_install_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("scripts")).unwrap();
    let engine = PluginEngine::from_root(root.clone()).unwrap();
    // A directory in the manifest's place makes the atomic rename fail.
    fs::create_dir_all(root.join(MANIFEST_FILENAME).join("blocker")).unwrap();

    assert!(engine
        .install_plugin("beta.lua".into(), OK_SCRIPT.into())
        .is_err());
    assert!(engine.list_plugins().is_empty());
    assert!(!root.join("scripts").join("beta.lua").exists());
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn load_manifest_caps_dedupes_and_drops_unsafe_ids() {
    let dir = std::env::temp_dir().join(format!("omnimon_hostile_manifest_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join("index.json");
    let mut plugins: Vec<StoredPlugin> = (0..100)
        .map(|i| make_stored_plugin(&format!("p{i}")))
        .collect();
    // A duplicate inside the cap, so truncation alone cannot hide it.
    let mut dup = make_stored_plugin("p0");
    dup.enabled = false;
    plugins.insert(2, dup);
    plugins.insert(0, make_stored_plugin("../evil"));
    let manifest = PluginManifest {
        schema_version: 1,
        plugins,
    };
    fs::write(&path, serde_json::to_string(&manifest).unwrap()).unwrap();
    let loaded = load_manifest(&path).manifest;
    assert_eq!(loaded.plugins.len(), MAX_PLUGINS);
    assert_eq!(
        loaded.plugins[0].id, "p0",
        "unsafe entry dropped, order kept"
    );
    assert!(
        loaded.plugins[0].enabled,
        "first occurrence of a duplicate wins"
    );
    assert_eq!(loaded.plugins[1].id, "p1");
    assert_eq!(loaded.plugins[2].id, "p2");
    assert!(loaded.plugins.iter().all(|p| is_safe_plugin_id(&p.id)));
    let ids: std::collections::HashSet<_> = loaded.plugins.iter().map(|p| &p.id).collect();
    assert_eq!(ids.len(), loaded.plugins.len());
    let _ = fs::remove_dir_all(&dir);
}

// --- now_unix_ms ---

#[test]
fn now_unix_ms_returns_reasonable_value() {
    let ms = now_unix_ms();
    // Should be after 2020-01-01 and before 2100-01-01
    assert!(ms > 1_577_836_800_000);
    assert!(ms < 4_102_444_800_000);
}

#[test]
fn build_context_process_count_is_total_not_top_n() {
    let mut state = macmon_core::watcher::SystemState::default();
    for pid in 0..100u32 {
        state
            .cached_process_info
            .push(macmon_core::watcher::CachedProcessInfo {
                pid,
                memory_bytes: pid as u64,
                ..Default::default()
            });
    }
    let ctx = build_context_from(&state);
    assert_eq!(ctx.process_count, 100);
    assert_eq!(ctx.top_processes.len(), 24);
    assert_eq!(ctx.top_processes[0].pid, 99);
}

#[test]
fn build_context_returns_snapshot_fields() {
    let ctx = build_context();
    assert!(ctx.timestamp_ms > 0);
    assert!(ctx.cpu_usage_percent >= 0.0);
    assert!(ctx.process_count <= 24);
}

#[test]
fn run_plugin_source_collects_metrics() {
    let source = r#"
        function manifest()
          return { name = "Coverage Plugin", version = "1.2.3", description = "test" }
        end
        function collect(ctx)
          return {
            metrics = {
              { name = "cpu_sample", value = ctx.cpu_usage_percent or 0, kind = "gauge", unit = "%" }
            }
          }
        end
    "#;
    let result = run_plugin_source("coverage-plugin.lua", source).expect("lua plugin");
    assert_eq!(result.name, "Coverage Plugin");
    assert_eq!(result.version.as_deref(), Some("1.2.3"));
    assert_eq!(result.metrics.len(), 1);
    assert_eq!(result.metrics[0].name, "cpu_sample");
}

#[test]
fn run_plugin_source_rejects_missing_collect() {
    let err = run_plugin_source("bad.lua", "function manifest() return {} end").unwrap_err();
    assert!(err.contains("collect"));
}

// --- execution timeout (#301) ---
// Each case must terminate with the budget error well under 500 ms;
// before the fix the coroutine and pcall cases never terminated.

#[test]
fn run_plugin_source_direct_infinite_loop_times_out() {
    let start = Instant::now();
    let err =
        run_plugin_source("loop.lua", "function collect(ctx) while true do end end").unwrap_err();
    assert!(
        start.elapsed() < Duration::from_millis(500),
        "took {:?}",
        start.elapsed()
    );
    assert!(
        err.contains("plugin execution exceeded the time budget"),
        "err={err}"
    );
}

#[test]
fn run_plugin_source_coroutine_infinite_loop_times_out() {
    let start = Instant::now();
    let err = run_plugin_source(
        "loop.lua",
        "function collect(ctx) local f = coroutine.wrap(function() while true do end end); f(); return { metrics = {} } end",
    )
    .unwrap_err();
    assert!(
        start.elapsed() < Duration::from_millis(500),
        "took {:?}",
        start.elapsed()
    );
    assert!(
        err.contains("plugin execution exceeded the time budget"),
        "err={err}"
    );
}

#[test]
fn run_plugin_source_pcall_loop_cannot_swallow_timeout() {
    let start = Instant::now();
    let err = run_plugin_source(
        "loop.lua",
        "function collect(ctx) while true do pcall(function() while true do end end) end end",
    )
    .unwrap_err();
    assert!(
        start.elapsed() < Duration::from_millis(500),
        "took {:?}",
        start.elapsed()
    );
    assert!(
        err.contains("plugin execution exceeded the time budget"),
        "err={err}"
    );
}

#[test]
fn run_plugin_source_pcall_still_catches_ordinary_errors() {
    let source = r#"
        function collect(ctx)
          local ok, err = pcall(function() error("boom") end)
          if ok then error("pcall must report failure") end
          if not string.find(tostring(err), "boom", 1, true) then
            error("pcall must surface the original error")
          end
          local ok2, val = pcall(function() return 41 + 1 end)
          if not ok2 or val ~= 42 then error("pcall success path broken") end
          return { metrics = { { name = "pcall_ok", value = 1, kind = "gauge" } } }
        end
    "#;
    let result = run_plugin_source("pcall-ok.lua", source).expect("lua plugin");
    assert_eq!(result.metrics.len(), 1);
    assert_eq!(result.metrics[0].name, "pcall_ok");
}

#[test]
fn run_plugin_source_rejects_syntax_error() {
    let err = run_plugin_source("bad.lua", "this is not lua !!!").unwrap_err();
    assert!(!err.is_empty());
}

#[test]
fn run_plugin_source_does_not_expose_os_io_package_or_loadfile() {
    let source = r#"
        function collect(ctx)
          local banned = {}
          if os ~= nil then table.insert(banned, "os") end
          if io ~= nil then table.insert(banned, "io") end
          if package ~= nil then table.insert(banned, "package") end
          if debug ~= nil then table.insert(banned, "debug") end
          if loadfile ~= nil then table.insert(banned, "loadfile") end
          if dofile ~= nil then table.insert(banned, "dofile") end
          if load ~= nil then table.insert(banned, "load") end
          if require ~= nil then table.insert(banned, "require") end
          if #banned > 0 then
            error("restricted libraries present: " .. table.concat(banned, ","))
          end
          return { metrics = { { name = "restricted", value = 1, kind = "gauge" } } }
        end
    "#;
    let result = run_plugin_source("restricted-stdlib.lua", source)
        .expect("restricted Lua stdlib must still run collect()");
    assert_eq!(result.metrics.len(), 1);
    assert_eq!(result.metrics[0].name, "restricted");
}

#[test]
fn run_plugin_source_allows_math_string_and_table() {
    let source = r#"
        function collect(ctx)
          local name = string.lower("CPU")
          local value = math.floor(math.pi)
          local tags = { source = table.concat({"lua", "math"}, "-") }
          return {
            metrics = {
              { name = name, value = value, kind = "gauge", tags = tags }
            }
          }
        end
    "#;
    let result = run_plugin_source("math-ok.lua", source).expect("safe libs");
    assert_eq!(result.metrics[0].name, "cpu");
    assert_eq!(result.metrics[0].value, 3.0);
    assert_eq!(
        result.metrics[0].tags.get("source").map(String::as_str),
        Some("lua-math")
    );
}

#[test]
fn default_manifest_schema_is_one() {
    assert_eq!(default_manifest_schema(), 1);
}

// --- poll_once TOCTOU (#309) ---
// poll_once snapshots plugins, drops the lock while Lua runs, then used
// to write runtime unconditionally, resurrecting removed plugins and
// overwriting "disabled". These tests race poll_once against
// remove_plugin / set_enabled and require the stale write to be dropped.

fn slow_plugin_engine(tag: &str) -> (PluginEngine, PathBuf) {
    let root = std::env::temp_dir().join(format!("omnimon-plugin-{}-{}", tag, std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let engine = PluginEngine::from_root(root.clone()).expect("engine");
    // Install with a fast collect (install validates by running it), then
    // swap the script body on disk for the slow one poll_once will run.
    let fast = r#"
        function collect(ctx)
          return { metrics = {} }
        end
    "#;
    engine
        .install_plugin("slow-plugin.lua".into(), fast.into())
        .expect("install plugin");
    let slow = r#"
        function collect(ctx)
          local s = 0
          for i = 1, 60000000 do s = s + i end
          return { metrics = { { name = "slow", value = s, kind = "gauge" } } }
        end
    "#;
    let script_path = resolve_script_path(&engine.scripts_dir, "slow-plugin").expect("script path");
    fs::write(&script_path, slow).expect("write slow script");
    (engine, root)
}

#[test]
fn poll_once_does_not_resurrect_removed_plugin() {
    let (engine, root) = slow_plugin_engine("race-remove");
    let engine = Arc::new(engine);
    let poll_engine = Arc::clone(&engine);
    let poller = std::thread::spawn(move || poll_engine.poll_once());
    std::thread::sleep(Duration::from_millis(25));
    engine.remove_plugin("slow-plugin").expect("remove");
    poller.join().expect("poll thread");
    let state = read_lock_or_recover(&engine.state);
    assert!(
        state.plugins.iter().all(|p| p.id != "slow-plugin"),
        "plugin must stay removed"
    );
    assert!(
        !state.runtime.contains_key("slow-plugin"),
        "poll_once resurrected a runtime entry for a removed plugin"
    );
    drop(state);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn poll_once_preserves_disabled_status_set_during_run() {
    let (engine, root) = slow_plugin_engine("race-disable");
    let engine = Arc::new(engine);
    let poll_engine = Arc::clone(&engine);
    let poller = std::thread::spawn(move || poll_engine.poll_once());
    std::thread::sleep(Duration::from_millis(25));
    engine
        .set_enabled("slow-plugin", false)
        .expect("disable during run");
    poller.join().expect("poll thread");
    let state = read_lock_or_recover(&engine.state);
    let runtime = state
        .runtime
        .get("slow-plugin")
        .expect("runtime entry for disabled plugin");
    assert_eq!(
        runtime.status, "disabled",
        "stale poll result overwrote the disabled status"
    );
    drop(state);
    let _ = fs::remove_dir_all(&root);
}

fn stored_plugin(id: &str, file_name: &str, enabled: bool) -> StoredPlugin {
    StoredPlugin {
        id: id.to_string(),
        name: id.to_string(),
        file_name: file_name.to_string(),
        script_path: format!("/tmp/{file_name}"),
        enabled,
        description: None,
        version: None,
    }
}

fn metric(name: &str) -> PluginMetric {
    PluginMetric {
        name: name.to_string(),
        label: name.to_string(),
        kind: "gauge".to_string(),
        value: 1.0,
        unit: None,
        tags: BTreeMap::new(),
    }
}

#[test]
fn record_poll_outcome_drops_result_for_removed_plugin() {
    let snapshot = stored_plugin("gone", "gone.lua", true);
    let mut state = EngineState::default();
    record_poll_outcome(
        &mut state,
        &snapshot,
        PollOutcome::Ran(Ok(vec![metric("m")]), 3),
    );
    assert!(
        state.runtime.is_empty(),
        "removed plugin must not regain a runtime entry"
    );
}

#[test]
fn record_poll_outcome_preserves_disabled_set_during_run() {
    let snapshot = stored_plugin("p1", "p1.lua", true);
    let mut state = EngineState {
        plugins: vec![stored_plugin("p1", "p1.lua", false)],
        runtime: HashMap::from([(
            "p1".to_string(),
            PluginRunState {
                status: "disabled".to_string(),
                metrics: vec![metric("kept")],
                ..Default::default()
            },
        )]),
    };
    record_poll_outcome(&mut state, &snapshot, PollOutcome::Ran(Ok(vec![]), 7));
    let runtime = &state.runtime["p1"];
    assert_eq!(runtime.status, "disabled");
    assert_eq!(runtime.metrics.len(), 1);
    assert!(
        runtime.last_run_ms.is_none(),
        "stale run must not stamp timings"
    );
}

#[test]
fn record_poll_outcome_drops_result_after_reinstall() {
    let snapshot = stored_plugin("p1", "old.lua", true);
    let mut state = EngineState {
        plugins: vec![stored_plugin("p1", "new.lua", true)],
        runtime: HashMap::from([(
            "p1".to_string(),
            PluginRunState {
                status: "idle".to_string(),
                ..Default::default()
            },
        )]),
    };
    record_poll_outcome(
        &mut state,
        &snapshot,
        PollOutcome::Ran(Ok(vec![metric("m")]), 5),
    );
    let runtime = &state.runtime["p1"];
    assert_eq!(runtime.status, "idle");
    assert!(runtime.last_run_ms.is_none());
    assert!(runtime.metrics.is_empty());
}

#[test]
fn record_poll_outcome_writes_current_snapshot_results() {
    let snapshot = stored_plugin("p1", "p1.lua", true);
    let mut state = EngineState {
        plugins: vec![snapshot.clone()],
        runtime: HashMap::new(),
    };
    record_poll_outcome(
        &mut state,
        &snapshot,
        PollOutcome::Ran(Ok(vec![metric("m")]), 9),
    );
    let runtime = &state.runtime["p1"];
    assert_eq!(runtime.status, "ok");
    assert_eq!(runtime.metrics.len(), 1);
    assert_eq!(runtime.last_duration_ms, Some(9));

    record_poll_outcome(
        &mut state,
        &snapshot,
        PollOutcome::Ran(Err("boom".to_string()), 4),
    );
    let runtime = &state.runtime["p1"];
    assert_eq!(runtime.status, "error");
    assert_eq!(runtime.last_error.as_deref(), Some("boom"));
    assert!(runtime.metrics.is_empty());
}

#[test]
fn record_disabled_outcome_only_when_still_disabled() {
    let snapshot = stored_plugin("p1", "p1.lua", false);
    // Re-enabled during the window: the stale Disabled outcome is dropped.
    let mut state = EngineState {
        plugins: vec![stored_plugin("p1", "p1.lua", true)],
        runtime: HashMap::from([(
            "p1".to_string(),
            PluginRunState {
                status: "ok".to_string(),
                ..Default::default()
            },
        )]),
    };
    record_poll_outcome(&mut state, &snapshot, PollOutcome::Disabled);
    assert_eq!(state.runtime["p1"].status, "ok");

    // Still disabled: status is (re)asserted.
    state.plugins[0].enabled = false;
    record_poll_outcome(&mut state, &snapshot, PollOutcome::Disabled);
    assert_eq!(state.runtime["p1"].status, "disabled");
}

#[test]
fn init_once_arc_race_shares_one_instance() {
    use std::sync::Barrier;
    let cell = Arc::new(OnceLock::<Arc<usize>>::new());
    let barrier = Arc::new(Barrier::new(2));
    let a = std::thread::spawn({
        let barrier = Arc::clone(&barrier);
        let cell = Arc::clone(&cell);
        move || {
            barrier.wait();
            init_once_arc(&cell, || Arc::new(7))
        }
    });
    let b = std::thread::spawn({
        let barrier = Arc::clone(&barrier);
        let cell = Arc::clone(&cell);
        move || {
            barrier.wait();
            init_once_arc(&cell, || Arc::new(7))
        }
    });
    let va = a.join().expect("thread a");
    let vb = b.join().expect("thread b");
    assert!(
        Arc::ptr_eq(&va, &vb),
        "racing callers must share one instance"
    );
}

#[test]
fn claim_engine_start_grants_exactly_one_start() {
    let flag = AtomicBool::new(false);
    assert!(claim_engine_start(&flag));
    assert!(!claim_engine_start(&flag));
    assert!(!claim_engine_start(&flag));
}

#[test]
fn guarded_poll_swallows_panic_and_next_poll_runs() {
    let mut polls = 0;
    run_guarded_poll(|| {
        polls += 1;
        panic!("boom in poll");
    });
    run_guarded_poll(|| {
        polls += 1;
    });
    assert_eq!(
        polls, 2,
        "el panic no debe propagarse ni impedir el siguiente poll"
    );
}

#[test]
fn plugin_engine_install_list_enable_remove_and_poll() {
    let root = std::env::temp_dir().join(format!("omnimon-plugin-engine-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let engine = PluginEngine::from_root(root.clone()).expect("engine");

    let source = r#"
        function collect(ctx)
          return { metrics = { { name = "ok", value = 1.0, kind = "gauge" } } }
        end
    "#;
    let installed = engine
        .install_plugin("demo-plugin.lua".into(), source.into())
        .expect("install");
    assert_eq!(installed.id, "demo-plugin");
    assert!(installed.enabled);

    let listed = engine.list_plugins();
    assert_eq!(listed.len(), 1);

    let disabled = engine.set_enabled("demo-plugin", false).expect("disable");
    assert!(!disabled.enabled);
    assert_eq!(disabled.status, "disabled");

    let enabled = engine.set_enabled("demo-plugin", true).expect("enable");
    assert!(enabled.enabled);

    engine.poll_once();
    let after_poll = engine.list_plugins();
    assert_eq!(after_poll[0].status, "ok");
    assert!(!after_poll[0].metrics.is_empty());

    engine.remove_plugin("demo-plugin").expect("remove");
    assert!(engine.list_plugins().is_empty());

    let err = engine
        .install_plugin("demo-plugin.lua".into(), "   ".into())
        .unwrap_err();
    assert!(err.contains("empty"));

    let _ = fs::remove_dir_all(&root);
}

fn scratch_root(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("omnimon-plugin-{tag}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    root
}

const OK_SCRIPT: &str = "function collect(ctx) return { metrics = { { name = \"ok\", value = 1.0, kind = \"gauge\" } } } end";

#[test]
fn bom_prefixed_plugin_installs() {
    let root = scratch_root("bom");
    let engine = PluginEngine::from_root(root.clone()).unwrap();
    let source = format!("\u{FEFF}{OK_SCRIPT}");
    engine
        .install_plugin("bom.lua".into(), source)
        .expect("BOM must be stripped, not a syntax error");
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn tampered_script_path_never_reads_or_deletes_outside_scripts() {
    let root = scratch_root("tamper");
    let secret = root.join("outside.lua");
    fs::write(&secret, OK_SCRIPT).unwrap();
    let engine = PluginEngine::from_root(root.clone()).unwrap();
    engine
        .install_plugin("demo.lua".into(), OK_SCRIPT.into())
        .unwrap();
    {
        let mut state = engine.state.write().unwrap();
        state.plugins[0].script_path = secret.to_string_lossy().into_owned();
    }
    engine.poll_once();
    engine.remove_plugin("demo").unwrap();
    assert!(secret.exists(), "file outside scripts/ must survive remove");
    let _ = fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn symlinked_script_is_rejected() {
    let root = scratch_root("symlink");
    let engine = PluginEngine::from_root(root.clone()).unwrap();
    engine
        .install_plugin("demo.lua".into(), OK_SCRIPT.into())
        .unwrap();
    let target = root.join("elsewhere.lua");
    fs::write(&target, OK_SCRIPT).unwrap();
    let link = engine.scripts_dir.join("demo.lua");
    fs::remove_file(&link).unwrap();
    std::os::unix::fs::symlink(&target, &link).unwrap();
    engine.poll_once();
    let listed = engine.list_plugins();
    assert_eq!(listed[0].status, "error");
    assert!(listed[0]
        .last_error
        .as_deref()
        .unwrap_or("")
        .contains("symlink"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn corrupt_manifest_is_preserved_not_dropped() {
    let root = scratch_root("corrupt");
    fs::write(root.join(MANIFEST_FILENAME), b"{ not json").unwrap();
    let engine = PluginEngine::from_root(root.clone()).unwrap();
    assert!(engine.list_plugins().is_empty());
    let baks = fs::read_dir(&root)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
        .count();
    assert_eq!(baks, 1);
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn plugin_engine_rejects_oversized_source() {
    let root = std::env::temp_dir().join(format!("omnimon-plugin-big-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(&root).unwrap();
    let engine = PluginEngine::from_root(root.clone()).unwrap();
    let huge = "x".repeat(MAX_SCRIPT_BYTES + 1);
    let err = engine.install_plugin("huge.lua".into(), huge).unwrap_err();
    assert!(err.contains("exceeds"));
    let _ = fs::remove_dir_all(&root);
}

#[test]
fn plugins_public_api_reexports_remain_accessible() {
    let _start: fn(tauri::AppHandle) -> Result<(), String> = crate::plugins::start_engine;
    let _list: fn(tauri::AppHandle) -> Result<Vec<crate::plugins::PluginDescriptor>, String> =
        crate::plugins::list_plugins;
    let _enable: fn(
        tauri::AppHandle,
        String,
        bool,
    ) -> Result<crate::plugins::PluginDescriptor, String> = crate::plugins::set_plugin_enabled;
    let _remove: fn(tauri::AppHandle, String) -> Result<(), String> = crate::plugins::remove_plugin;
    let _ = std::mem::size_of::<crate::plugins::PluginMetric>();
    let _ = (_start, _list, _enable, _remove);
}

#[test]
fn set_enabled_leaves_state_unchanged_when_manifest_write_fails() {
    let root = scratch_root("enable-fail");
    let engine = PluginEngine::from_root(root.clone()).unwrap();
    engine
        .install_plugin("demo.lua".into(), OK_SCRIPT.into())
        .unwrap();

    // Replace index.json with a directory so persisting fails deterministically.
    fs::remove_file(&engine.manifest_path).unwrap();
    fs::create_dir(&engine.manifest_path).unwrap();

    assert!(engine.set_enabled("demo", false).is_err());
    let listed = engine.list_plugins();
    assert_eq!(listed.len(), 1);
    assert!(listed[0].enabled);
    assert_ne!(listed[0].status, "disabled");

    let _ = fs::remove_dir_all(&root);
}

#[test]
fn remove_plugin_leaves_state_and_script_intact_when_manifest_write_fails() {
    let root = scratch_root("remove-fail");
    let engine = PluginEngine::from_root(root.clone()).unwrap();
    engine
        .install_plugin("demo.lua".into(), OK_SCRIPT.into())
        .unwrap();
    let script_path = engine.scripts_dir.join("demo.lua");
    assert!(script_path.exists());

    fs::remove_file(&engine.manifest_path).unwrap();
    fs::create_dir(&engine.manifest_path).unwrap();

    assert!(engine.remove_plugin("demo").is_err());
    assert_eq!(engine.list_plugins().len(), 1);
    assert!(script_path.exists());

    let _ = fs::remove_dir_all(&root);
}
