pub mod actions;
pub mod apps;
pub mod changes;
pub mod disk;
pub mod docker;
pub mod duplicates;
pub mod extras;
#[cfg(target_os = "macos")]
pub mod fsevents;
pub mod fsmeta;
pub mod history;
pub mod model;
pub mod platform;
pub mod rules;
pub mod scanner;
pub mod settings;
pub mod util;

use model::{ActionKind, ActionReport, ScanResult};
use scanner::{Counters, Running, ScanOptions};
use settings::Settings;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tauri::image::Image;
use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, WindowEvent};
use tauri_plugin_autostart::{MacosLauncher, ManagerExt};
use tauri_plugin_notification::NotificationExt;

struct Inner {
    home: PathBuf,
    config_dir: PathBuf,
    cache_dir: PathBuf,
    history_dir: PathBuf,
    started: Instant,
    settings: Mutex<Settings>,
    last: Mutex<Option<ScanResult>>,
    running: Mutex<Option<Running>>,
    dups: Mutex<Option<duplicates::DupResult>>,
    dup_cancel: Mutex<Option<Arc<AtomicBool>>>,
    low_notified: AtomicBool,
}

#[derive(Clone)]
struct Shared(Arc<Inner>);

fn shared(app: &AppHandle) -> Arc<Inner> {
    app.state::<Shared>().0.clone()
}

// ---------- commands ----------

#[tauri::command]
fn disk() -> disk::DiskInfo {
    disk::disk_info()
}

#[tauri::command]
fn get_settings(app: AppHandle) -> Settings {
    let mut st = shared(&app).settings.lock().unwrap().clone();
    // Show whether it really starts at login, not just what was last saved.
    st.launch_at_login = app.autolaunch().is_enabled().unwrap_or(st.launch_at_login);
    st
}

#[tauri::command]
fn set_settings(app: AppHandle, settings: Settings) -> Result<(), String> {
    let s = shared(&app);
    settings.save(&s.config_dir).map_err(|e| e.to_string())?;
    let al = app.autolaunch();
    if settings.launch_at_login != al.is_enabled().unwrap_or(false) {
        let r = if settings.launch_at_login { al.enable() } else { al.disable() };
        r.map_err(|e| format!("launch at login: {e}"))?;
    }
    *s.settings.lock().unwrap() = settings;
    s.low_notified.store(false, Relaxed);
    Ok(())
}

#[tauri::command]
fn last_scan(app: AppHandle) -> Option<ScanResult> {
    shared(&app).last.lock().unwrap().clone()
}

#[tauri::command]
fn start_scan(app: AppHandle, full: Option<bool>) -> Result<(), String> {
    begin_scan(&app, full.unwrap_or(false))
}

#[tauri::command]
fn cancel_scan(app: AppHandle) {
    if let Some(r) = shared(&app).running.lock().unwrap().as_ref() {
        r.cancel.store(true, Relaxed);
    }
}

#[tauri::command]
async fn trash_paths(app: AppHandle, paths: Vec<String>) -> Result<ActionReport, String> {
    let s = shared(&app);
    let r = blocking(move || actions::trash(&s.home, &paths)).await?;
    after_action(&app, &r);
    Ok(r)
}

#[tauri::command]
async fn delete_paths(app: AppHandle, paths: Vec<String>) -> Result<ActionReport, String> {
    let s = shared(&app);
    // Permanent delete only for suggestions from the last scan marked regenerable.
    let allowed: HashSet<String> = s
        .last
        .lock()
        .unwrap()
        .as_ref()
        .map(|l| {
            l.suggestions
                .iter()
                .filter(|x| x.permanent_ok && x.action == ActionKind::Trash)
                .filter_map(|x| x.path.clone())
                .collect()
        })
        .unwrap_or_default();
    let (ok, refused): (Vec<String>, Vec<String>) = paths.into_iter().partition(|p| allowed.contains(p));
    let mut r = blocking(move || actions::delete(&s.home, &ok)).await?;
    for p in refused {
        r.failed.push((p, "only regenerable caches can be deleted permanently".into()));
    }
    after_action(&app, &r);
    Ok(r)
}

#[tauri::command]
async fn run_command(app: AppHandle, id: String) -> Result<ActionReport, String> {
    let r = blocking(move || actions::run_command(&id)).await?;
    after_action(&app, &r);
    Ok(r)
}

#[tauri::command]
async fn empty_trash(app: AppHandle) -> Result<ActionReport, String> {
    let s = shared(&app);
    let a = app.clone();
    let r = blocking(move || actions::empty_trash(&s.home, &|p| { let _ = a.emit("trash-progress", p); })).await?;
    after_action(&app, &r);
    Ok(r)
}

#[tauri::command]
fn reveal(app: AppHandle, path: String) -> Result<(), String> {
    actions::reveal(&shared(&app).home, &path)
}

#[tauri::command]
fn full_disk_access(app: AppHandle) -> bool {
    platform::full_disk_access(&shared(&app).home)
}

#[tauri::command]
fn open_full_disk_access() {
    platform::open_privacy_settings();
}

#[tauri::command]
fn platform_info() -> platform::PlatformInfo {
    platform::info()
}

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Result<T, String> {
    tauri::async_runtime::spawn_blocking(f).await.map_err(|e| e.to_string())
}

/// Drop finished items from the cached scan so the UI and cache stay in sync.
fn after_action(app: &AppHandle, r: &ActionReport) {
    let s = shared(app);
    let done: HashSet<&String> = r.done.iter().collect();
    {
        let mut last = s.last.lock().unwrap();
        if let Some(l) = last.as_mut() {
            l.suggestions.retain(|x| !done.contains(&x.id) && !x.path.as_ref().map_or(false, |p| done.contains(p)));
            l.large_files.retain(|f| !done.contains(&f.path) && !r.done.iter().any(|d| std::path::Path::new(&f.path).starts_with(d)));
            save_cache(&s, l);
        }
    }
    refresh_disk(app);
}

// ---------- scanning ----------

/// Full scan, or an incremental one when the last scan is recent, used the same options
/// and the FSEvents journal can say what changed since.
fn begin_scan(app: &AppHandle, full: bool) -> Result<(), String> {
    let s = shared(app);
    let counters = Arc::new(Counters::default());
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut running = s.running.lock().unwrap();
        if running.is_some() {
            return Err("a scan is already running".into());
        }
        *running = Some(Running { counters: counters.clone(), cancel: cancel.clone() });
    }
    let st = s.settings.lock().unwrap().clone();
    let opts = ScanOptions {
        root: s.home.clone(),
        large_file_bytes: st.large_file_mb * 1_000_000,
        large_file_cap: 300,
        keep_dir_bytes: 25_000_000,
        stale_days: st.stale_days,
        dropbox_days: st.dropbox_days,
        dropbox_min_bytes: 20_000_000,
        suggest_min_bytes: 20_000_000,
    };
    let app = app.clone();
    std::thread::spawn(move || {
        let started = Instant::now();
        let finished = Arc::new(AtomicBool::new(false));
        {
            let (app, c, f) = (app.clone(), counters.clone(), finished.clone());
            std::thread::spawn(move || {
                while !f.load(Relaxed) {
                    let _ = app.emit("scan-progress", c.snapshot(started));
                    std::thread::sleep(Duration::from_millis(200));
                }
            });
        }
        let s = shared(&app);
        let access = platform::full_disk_access(&s.home);
        // A scan made without access reused as-is would keep the Trash etc. at 0 bytes.
        let prev = if full { None } else { s.last.lock().unwrap().clone().filter(|p| !(p.no_access && access)) };
        let res = match prev.filter(|p| p.opts_sig == opts.sig() && p.event_id != 0 && rules::now() - p.full_at < 7 * 86_400) {
            None => scanner::scan(&opts, &counters, &cancel),
            Some(p) => {
                let start_id = changes::current_id();
                match changes::changed_since(&opts.root, p.event_id, start_id) {
                    changes::Changes::Dirs(d) => {
                        let units = changes::units(&opts.root, &d);
                        if units.len() > 5000 {
                            scanner::scan(&opts, &counters, &cancel)
                        } else {
                            scanner::incremental(&opts, &p, &units, start_id, &counters, &cancel)
                        }
                    }
                    changes::Changes::Everything(_) => scanner::scan(&opts, &counters, &cancel),
                }
            }
        };
        finished.store(true, Relaxed);
        match res {
            Some(mut r) => {
                r.no_access = !access;
                r.suggestions.extend(docker::suggestions());
                r.suggestions.extend(extras::suggestions(&s.home));
                r.suggestions.sort_by(|a, b| b.bytes.cmp(&a.bytes));
                save_cache(&s, &r);
                let d = disk::disk_info();
                let _ = history::save(&s.history_dir, &history::snapshot(&r, d.used, d.total));
                *s.last.lock().unwrap() = Some(r.clone());
                let _ = app.emit("scan-done", r);
            }
            None => {
                let _ = app.emit("scan-cancelled", ());
            }
        }
        *s.running.lock().unwrap() = None;
    });
    Ok(())
}

fn save_cache(s: &Inner, r: &ScanResult) {
    let _ = std::fs::create_dir_all(&s.cache_dir);
    if let Ok(b) = serde_json::to_vec(r) {
        let _ = std::fs::write(s.cache_dir.join("last_scan.json"), b);
    }
}

fn load_cache(dir: &std::path::Path) -> Option<ScanResult> {
    serde_json::from_slice(&std::fs::read(dir.join("last_scan.json")).ok()?).ok()
}

// ---------- apps ----------

#[tauri::command]
async fn list_apps(app: AppHandle) -> Result<Vec<apps::AppInfo>, String> {
    let s = shared(&app);
    let (home, icons) = (s.home.clone(), s.cache_dir.join("icons"));
    blocking(move || apps::list(&home, Some(&icons))).await
}

#[tauri::command]
async fn trash_apps(app: AppHandle, paths: Vec<String>) -> Result<ActionReport, String> {
    let home = shared(&app).home.clone();
    let r = blocking(move || apps::remove(&home, &paths)).await?;
    refresh_disk(&app);
    Ok(r)
}

#[tauri::command]
async fn app_leftovers(app: AppHandle, path: String) -> Result<Vec<apps::Leftover>, String> {
    let home = shared(&app).home.clone();
    blocking(move || apps::leftovers_for(&home, &path)).await?
}

#[tauri::command]
async fn uninstall_app(app: AppHandle, path: String, leftovers: Vec<String>) -> Result<ActionReport, String> {
    let home = shared(&app).home.clone();
    let r = blocking(move || apps::uninstall(&home, &path, &leftovers)).await?;
    refresh_disk(&app);
    Ok(r)
}

// ---------- history ----------

#[tauri::command]
fn growth(app: AppHandle, days: u32) -> Option<history::Growth> {
    let s = shared(&app);
    history::growth(&s.history_dir, days.max(1), &s.home, 50_000_000)
}

#[tauri::command]
fn history_list(app: AppHandle) -> Vec<history::Meta> {
    history::list(&shared(&app).history_dir)
}

// ---------- duplicates ----------

fn load_json<T: serde::de::DeserializeOwned>(dir: &std::path::Path, name: &str) -> Option<T> {
    serde_json::from_slice(&std::fs::read(dir.join(name)).ok()?).ok()
}

fn save_dups(s: &Inner, r: &duplicates::DupResult) {
    let _ = std::fs::create_dir_all(&s.cache_dir);
    if let Ok(b) = serde_json::to_vec(r) {
        let _ = std::fs::write(s.cache_dir.join("duplicates.json"), b);
    }
}

#[tauri::command]
fn last_duplicates(app: AppHandle) -> Option<duplicates::DupResult> {
    shared(&app).dups.lock().unwrap().clone()
}

#[tauri::command]
fn cancel_duplicates(app: AppHandle) {
    if let Some(c) = shared(&app).dup_cancel.lock().unwrap().as_ref() {
        c.store(true, Relaxed);
    }
}

#[tauri::command]
fn start_duplicates(app: AppHandle) -> Result<(), String> {
    let s = shared(&app);
    let cancel = Arc::new(AtomicBool::new(false));
    {
        let mut slot = s.dup_cancel.lock().unwrap();
        if slot.is_some() {
            return Err("already looking for duplicates".into());
        }
        *slot = Some(cancel.clone());
    }
    let (min, include_repos) = {
        let st = s.settings.lock().unwrap();
        (st.dup_min_mb.max(1) * 1_000_000, st.dup_include_repos)
    };
    std::thread::spawn(move || {
        let started = Instant::now();
        let counters = Arc::new(duplicates::DupCounters::default());
        let finished = Arc::new(AtomicBool::new(false));
        {
            let (app, c, f) = (app.clone(), counters.clone(), finished.clone());
            std::thread::spawn(move || {
                while !f.load(Relaxed) {
                    let _ = app.emit("dups-progress", c.snapshot(started));
                    std::thread::sleep(Duration::from_millis(200));
                }
            });
        }
        let s = shared(&app);
        let res = duplicates::find(&s.home, min, include_repos, &counters, &cancel);
        finished.store(true, Relaxed);
        match res {
            Some(r) => {
                save_dups(&s, &r);
                *s.dups.lock().unwrap() = Some(r.clone());
                let _ = app.emit("dups-done", r);
            }
            None => {
                let _ = app.emit("dups-cancelled", ());
            }
        }
        *s.dup_cancel.lock().unwrap() = None;
    });
    Ok(())
}

/// Trash duplicate copies. Refuses to remove every copy of a group, and re-hashes the
/// kept copy and each copy being removed so nothing goes unless it is still identical.
#[tauri::command]
async fn trash_duplicates(app: AppHandle, paths: Vec<String>) -> Result<ActionReport, String> {
    let s = shared(&app);
    let groups = s.dups.lock().unwrap().as_ref().map(|d| d.groups.clone()).unwrap_or_default();
    let home = s.home.clone();
    let r = blocking(move || {
        let wanted: HashSet<String> = paths.into_iter().collect();
        let mut report = ActionReport::default();
        let mut ok = Vec::new();
        let mut seen = HashSet::new();
        let never = AtomicBool::new(false);
        let sink = std::sync::atomic::AtomicU64::new(0);
        for g in &groups {
            let sel: Vec<&duplicates::DupFile> = g.files.iter().filter(|f| wanted.contains(&f.path)).collect();
            if sel.is_empty() {
                continue;
            }
            for f in &sel {
                seen.insert(f.path.clone());
            }
            let keep = if wanted.contains(&g.files[g.keep].path) {
                g.files.iter().find(|f| !wanted.contains(&f.path))
            } else {
                Some(&g.files[g.keep])
            };
            let Some(keep) = keep else {
                for f in sel {
                    report.failed.push((f.path.clone(), "refused: this would remove every copy".into()));
                }
                continue;
            };
            let kh = duplicates::full_hash(std::path::Path::new(&keep.path), &never, &sink);
            for f in sel {
                let same = kh.is_some()
                    && std::fs::metadata(&f.path).map(|m| m.len() == g.size).unwrap_or(false)
                    && duplicates::full_hash(std::path::Path::new(&f.path), &never, &sink) == kh;
                if same {
                    ok.push(f.path.clone());
                } else {
                    report.failed.push((f.path.clone(), "skipped: no longer identical to the copy you keep".into()));
                }
            }
        }
        for p in wanted.difference(&seen) {
            report.failed.push((p.clone(), "not part of the last duplicate search".into()));
        }
        let t = actions::trash(&home, &ok);
        report.done = t.done;
        report.failed.extend(t.failed);
        report
    })
    .await?;
    {
        let done: HashSet<&String> = r.done.iter().collect();
        let mut d = s.dups.lock().unwrap();
        if let Some(d) = d.as_mut() {
            for g in d.groups.iter_mut() {
                let keep_path = g.files[g.keep].path.clone();
                g.files.retain(|f| !done.contains(&f.path));
                g.keep = g.files.iter().position(|f| f.path == keep_path).unwrap_or(0);
                g.wasted = g.size * (g.files.len().saturating_sub(1) as u64);
            }
            d.groups.retain(|g| g.files.len() > 1);
            save_dups(&s, d);
        }
    }
    refresh_disk(&app);
    Ok(r)
}

// ---------- tray & monitor ----------

fn refresh_disk(app: &AppHandle) -> disk::DiskInfo {
    let d = disk::disk_info();
    if let Some(tray) = app.tray_by_id("main") {
        #[cfg(target_os = "macos")]
        let _ = tray.set_title(Some(disk::format_gb(d.free)));
        let pct = if d.total > 0 { d.used as f64 * 100.0 / d.total as f64 } else { 0.0 };
        let _ = tray.set_tooltip(Some(format!("{} free · {pct:.0}% used", disk::format_gb(d.free))));
    }
    let _ = app.emit("disk", d);
    d
}

fn monitor(app: AppHandle) {
    loop {
        let d = refresh_disk(&app);
        let s = shared(&app);
        let (threshold, notify) = {
            let st = s.settings.lock().unwrap();
            ((st.threshold_gb * 1e9) as u64, st.notify)
        };
        if d.free < threshold {
            if notify && !s.low_notified.swap(true, Relaxed) {
                let _ = app
                    .notification()
                    .builder()
                    .title("Disk space is low")
                    .body(format!("Only {} left. Open Spacewise to see what can go.", disk::format_gb(d.free)))
                    .show();
            }
        } else if d.free > threshold + threshold / 10 {
            s.low_notified.store(false, Relaxed); // re-arm once we're comfortably above
        }
        // Daily background scan, not in the first 10 minutes after launch (login is busy enough).
        let auto = s.settings.lock().unwrap().auto_scan_daily;
        let stale = s.last.lock().unwrap().as_ref().map_or(true, |l| rules::now() - l.finished_at > 23 * 3600);
        if auto && stale && s.started.elapsed() > Duration::from_secs(600) && s.running.lock().unwrap().is_none() {
            let _ = begin_scan(&app, false);
        }
        std::thread::sleep(Duration::from_secs(30));
    }
}

fn show_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let _ = w.show();
        let _ = w.unminimize();
        let _ = w.set_focus();
    }
}

fn toggle_main(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        if w.is_visible().unwrap_or(false) && w.is_focused().unwrap_or(false) {
            let _ = w.hide();
        } else {
            show_main(app);
        }
    }
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin(tauri_plugin_autostart::init(MacosLauncher::LaunchAgent, Some(vec!["--hidden"])))
        .setup(|app| {
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            let config_dir = app.path().app_config_dir()?;
            let cache_dir = app.path().app_cache_dir()?;
            let cache_dir_for_dups = cache_dir.clone();
            let history_dir = app.path().app_data_dir()?.join("history");
            let last = load_cache(&cache_dir);
            // Seed the history with the scan we already have, so growth has a starting point.
            if let Some(l) = &last {
                if history::list(&history_dir).is_empty() {
                    let d = disk::disk_info();
                    let _ = history::save(&history_dir, &history::snapshot(l, d.used, d.total));
                }
            }
            let inner = Inner {
                home: settings::home(),
                settings: Mutex::new(Settings::load(&config_dir)),
                last: Mutex::new(last),
                history_dir,
                started: Instant::now(),
                config_dir,
                cache_dir,
                running: Mutex::new(None),
                dups: Mutex::new(load_json(&cache_dir_for_dups, "duplicates.json")),
                dup_cancel: Mutex::new(None),
                low_notified: AtomicBool::new(false),
            };
            app.manage(Shared(Arc::new(inner)));

            // An installer or upgrade (e.g. Homebrew) may have removed the login item: put it back.
            let wanted = shared(app.handle()).settings.lock().unwrap().launch_at_login;
            let al = app.autolaunch();
            if wanted && !al.is_enabled().unwrap_or(true) {
                let _ = al.enable();
            }

            let open = MenuItem::with_id(app, "open", "Open Spacewise", true, None::<&str>)?;
            let scan = MenuItem::with_id(app, "scan", "Scan now", true, None::<&str>)?;
            let quit = MenuItem::with_id(app, "quit", "Quit", true, Some("CmdOrCtrl+Q"))?;
            let menu = Menu::with_items(app, &[&open, &scan, &PredefinedMenuItem::separator(app)?, &quit])?;

            // macOS tints a template icon to match the menu bar; elsewhere use the app icon.
            #[cfg(target_os = "macos")]
            let tray = TrayIconBuilder::with_id("main").icon_templated(Image::from_bytes(include_bytes!("../icons/tray.png"))?);
            #[cfg(not(target_os = "macos"))]
            let tray = TrayIconBuilder::with_id("main").icon(Image::from_bytes(include_bytes!("../icons/32x32.png"))?);
            tray
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_tray_icon_event(|tray, e| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                        toggle_main(tray.app_handle());
                    }
                })
                .on_menu_event(|app, e| match e.id.as_ref() {
                    "open" => show_main(app),
                    "scan" => {
                        show_main(app);
                        let _ = begin_scan(app, false);
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .build(app)?;

            changes::start(&shared(app.handle()).home);
            let handle = app.handle().clone();
            std::thread::spawn(move || monitor(handle));

            if !std::env::args().any(|a| a == "--hidden") {
                show_main(app.handle());
            }
            Ok(())
        })
        .on_window_event(|w, e| {
            if let WindowEvent::CloseRequested { api, .. } = e {
                api.prevent_close();
                let _ = w.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![
            disk,
            get_settings,
            set_settings,
            last_scan,
            start_scan,
            cancel_scan,
            trash_paths,
            delete_paths,
            run_command,
            empty_trash,
            reveal,
            open_full_disk_access,
            full_disk_access,
            platform_info,
            start_duplicates,
            cancel_duplicates,
            last_duplicates,
            trash_duplicates,
            growth,
            history_list,
            list_apps,
            trash_apps,
            app_leftovers,
            uninstall_app
        ])
        .run(tauri::generate_context!())
        .expect("error while running Spacewise");
}
