use axum::{
    extract::{Query, State},
    http::StatusCode,
    response::{Html, IntoResponse},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
use std::{
    collections::HashMap,
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc, Arc, Mutex,
    },
    thread,
    time::Instant,
};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoop},
    window::WindowBuilder,
};
use wry::WebViewBuilder;

fn real_file_size(meta: &fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        // Use actual allocated disk blocks (512-byte units) so sparse VM images
        // (like .colima / Docker) and iCloud/cloud-only dataless files report
        // real disk usage instead of huge apparent/logical sizes.
        meta.blocks().saturating_mul(512)
    }
    #[cfg(not(unix))]
    {
        meta.len()
    }
}

#[derive(Deserialize)]
struct ScanQuery {
    path: Option<String>,
}

#[derive(Clone, Serialize)]
struct EntryItem {
    name: String,
    path: String,
    size: u64,
    is_dir: bool,
    percentage: f64,
    file_count: u64,
}

fn disk_space_info(path: &Path) -> (u64, u64) {
    #[cfg(unix)]
    {
        // Returns (total_bytes, free_bytes) for the volume containing `path`
        let output = match Command::new("df").arg("-k").arg(path).output() {
            Ok(o) if o.status.success() => o,
            _ => return (0, 0),
        };
        let text = String::from_utf8_lossy(&output.stdout);
        if let Some(line) = text.lines().nth(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() >= 4 {
                let total_kb = cols[1].parse::<u64>().unwrap_or(0);
                let avail_kb = cols[3].parse::<u64>().unwrap_or(0);
                return (total_kb.saturating_mul(1024), avail_kb.saturating_mul(1024));
            }
        }
        (0, 0)
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        (0, 0)
    }
}

#[derive(Clone, Serialize)]
struct ScanResponse {
    path: String,
    parent: Option<String>,
    total_size: u64,
    disk_total: u64,
    disk_free: u64,
    item_count: usize,
    skipped: u64,
    items: Vec<EntryItem>,
}

#[derive(Serialize)]
struct QuickLink {
    label: String,
    path: String,
}

#[derive(Serialize)]
struct DefaultsResponse {
    home: String,
    disk_total: u64,
    disk_free: u64,
    quick_links: Vec<QuickLink>,
}

#[derive(Deserialize)]
struct DeleteRequest {
    path: String,
}

#[derive(Serialize)]
struct DeleteResponse {
    ok: bool,
    message: String,
}

#[derive(Clone)]
struct AppState {
    jobs: Arc<Mutex<HashMap<u64, Arc<ScanJob>>>>,
    next_id: Arc<AtomicU64>,
}

struct ScanJob {
    cancelled: AtomicBool,
    started_at: Instant,
    progress: Mutex<ScanProgress>,
}

#[derive(Clone, Serialize)]
struct ScanProgress {
    status: String, // "scanning" | "done" | "error" | "cancelled"
    current_path: String,
    dirs_scanned: u64,
    files_scanned: u64,
    bytes_found: u64,
    skipped: u64,
    elapsed_ms: u64,
    result: Option<ScanResponse>,
    error: Option<String>,
}

#[derive(Deserialize)]
struct JobQuery {
    job_id: u64,
}

#[derive(Serialize)]
struct StartScanResponse {
    job_id: u64,
}

fn dir_size(
    path: &Path,
    job: &ScanJob,
    root_dev: u64,
    global_dirs: &mut u64,
    global_files: &mut u64,
    global_bytes: &mut u64,
    global_skipped: &mut u64,
    last_report: &mut Instant,
) -> (u64, u64, u64) {
    let mut total_size: u64 = 0;
    let mut file_count: u64 = 0;
    let mut skipped: u64 = 0;

    let mut stack = vec![path.to_path_buf()];
    while let Some(current) = stack.pop() {
        if job.cancelled.load(Ordering::Relaxed) {
            break;
        }

        *global_dirs = global_dirs.saturating_add(1);

        if last_report.elapsed().as_millis() >= 60 {
            if let Ok(mut p) = job.progress.lock() {
                p.current_path = current.to_string_lossy().to_string();
                p.dirs_scanned = *global_dirs;
                p.files_scanned = *global_files;
                p.bytes_found = *global_bytes;
                p.skipped = *global_skipped;
                p.elapsed_ms = job.started_at.elapsed().as_millis() as u64;
            }
            *last_report = Instant::now();
        }

        let entries = match fs::read_dir(&current) {
            Ok(e) => e,
            Err(_) => {
                skipped += 1;
                *global_skipped = global_skipped.saturating_add(1);
                continue;
            }
        };

        for entry in entries {
            if job.cancelled.load(Ordering::Relaxed) {
                break;
            }

            let entry = match entry {
                Ok(e) => e,
                Err(_) => {
                    skipped += 1;
                    *global_skipped = global_skipped.saturating_add(1);
                    continue;
                }
            };

            let metadata = match entry.metadata() {
                Ok(m) => m,
                Err(_) => {
                    skipped += 1;
                    *global_skipped = global_skipped.saturating_add(1);
                    continue;
                }
            };

            // Never follow symlinks to avoid infinite loops or double counting
            if metadata.file_type().is_symlink() {
                continue;
            }

            if metadata.is_dir() {
                let child_path = entry.path();
                #[cfg(unix)]
                {
                    // Stay on the same filesystem/device and skip macOS firmlink
                    // /System/Volumes/Data to avoid double-counting /Users, /Applications, etc.
                    if metadata.dev() != root_dev
                        || child_path == Path::new("/System/Volumes/Data")
                    {
                        continue;
                    }
                }
                stack.push(child_path);
            } else {
                let len = real_file_size(&metadata);
                total_size = total_size.saturating_add(len);
                file_count = file_count.saturating_add(1);
                *global_bytes = global_bytes.saturating_add(len);
                *global_files = global_files.saturating_add(1);
            }
        }
    }

    (total_size, file_count, skipped)
}

fn scan_directory_with_progress(target: &Path, job: &ScanJob) -> Result<ScanResponse, String> {
    let canonical = fs::canonicalize(target)
        .map_err(|e| format!("Cannot access '{}': {}", target.display(), e))?;

    if !canonical.is_dir() {
        return Err(format!("'{}' is not a directory", canonical.display()));
    }

    let canonical_meta = fs::metadata(&canonical)
        .map_err(|e| format!("Cannot inspect '{}': {}", canonical.display(), e))?;
    #[cfg(unix)]
    let root_dev = canonical_meta.dev();
    #[cfg(not(unix))]
    let root_dev: u64 = 0;

    let entries = fs::read_dir(&canonical)
        .map_err(|e| format!("Cannot read directory '{}': {}", canonical.display(), e))?;

    let mut items = Vec::new();
    let mut total_size: u64 = 0;
    let mut total_skipped: u64 = 0;
    let mut global_dirs: u64 = 1;
    let mut global_files: u64 = 0;
    let mut global_bytes: u64 = 0;
    let mut last_report = Instant::now();

    for entry in entries {
        if job.cancelled.load(Ordering::Relaxed) {
            return Err("Scan cancelled".to_string());
        }

        let entry = match entry {
            Ok(e) => e,
            Err(_) => {
                total_skipped += 1;
                continue;
            }
        };

        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => {
                total_skipped += 1;
                continue;
            }
        };

        if meta.file_type().is_symlink() {
            continue;
        }

        let entry_path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let is_dir = meta.is_dir();

        if let Ok(mut p) = job.progress.lock() {
            p.current_path = entry_path.to_string_lossy().to_string();
            p.dirs_scanned = global_dirs;
            p.files_scanned = global_files;
            p.bytes_found = global_bytes;
            p.skipped = total_skipped;
            p.elapsed_ms = job.started_at.elapsed().as_millis() as u64;
        }

        let (size, file_count, skipped) = if is_dir {
            dir_size(
                &entry_path,
                job,
                root_dev,
                &mut global_dirs,
                &mut global_files,
                &mut global_bytes,
                &mut total_skipped,
                &mut last_report,
            )
        } else {
            let len = real_file_size(&meta);
            global_bytes = global_bytes.saturating_add(len);
            global_files = global_files.saturating_add(1);
            (len, 1, 0)
        };

        total_size = total_size.saturating_add(size);
        let _ = skipped;

        items.push(EntryItem {
            name,
            path: entry_path.to_string_lossy().to_string(),
            size,
            is_dir,
            percentage: 0.0,
            file_count,
        });
    }

    if job.cancelled.load(Ordering::Relaxed) {
        return Err("Scan cancelled".to_string());
    }

    items.sort_by(|a, b| b.size.cmp(&a.size));

    if total_size > 0 {
        for item in &mut items {
            item.percentage = (item.size as f64 / total_size as f64) * 100.0;
        }
    }

    let parent = canonical.parent().map(|p| p.to_string_lossy().to_string());
    let item_count = items.len();
    let (disk_total, disk_free) = disk_space_info(&canonical);

    Ok(ScanResponse {
        path: canonical.to_string_lossy().to_string(),
        parent,
        total_size,
        disk_total,
        disk_free,
        item_count,
        skipped: total_skipped,
        items,
    })
}

fn default_home() -> String {
    env::var("HOME")
        .or_else(|_| env::var("USERPROFILE"))
        .unwrap_or_else(|_| "/".to_string())
}

async fn index() -> Html<&'static str> {
    Html(include_str!("index.html"))
}

async fn icon_png() -> impl IntoResponse {
    (
        [(axum::http::header::CONTENT_TYPE, "image/png")],
        include_bytes!("icon.png").as_slice(),
    )
}

async fn api_defaults() -> Json<DefaultsResponse> {
    let home = default_home();
    let home_path = PathBuf::from(&home);

    let candidates = [
        ("Home", home_path.clone()),
        ("Downloads", home_path.join("Downloads")),
        ("Documents", home_path.join("Documents")),
        ("Desktop", home_path.join("Desktop")),
        ("Root /", PathBuf::from("/")),
    ];

    let quick_links = candidates
        .into_iter()
        .filter(|(_, p)| p.exists() && p.is_dir())
        .map(|(label, p)| QuickLink {
            label: label.to_string(),
            path: p.to_string_lossy().to_string(),
        })
        .collect();

    let (disk_total, disk_free) = disk_space_info(&home_path);

    Json(DefaultsResponse {
        home,
        disk_total,
        disk_free,
        quick_links,
    })
}

async fn api_scan_start(
    State(state): State<AppState>,
    Query(query): Query<ScanQuery>,
) -> Json<StartScanResponse> {
    let raw_path = query.path.unwrap_or_else(default_home);
    let target = PathBuf::from(&raw_path);
    let job_id = state.next_id.fetch_add(1, Ordering::Relaxed);

    let job = Arc::new(ScanJob {
        cancelled: AtomicBool::new(false),
        started_at: Instant::now(),
        progress: Mutex::new(ScanProgress {
            status: "scanning".to_string(),
            current_path: raw_path,
            dirs_scanned: 0,
            files_scanned: 0,
            bytes_found: 0,
            skipped: 0,
            elapsed_ms: 0,
            result: None,
            error: None,
        }),
    });

    // Cancel any previous running jobs and keep map tidy
    if let Ok(mut jobs) = state.jobs.lock() {
        for prev in jobs.values() {
            prev.cancelled.store(true, Ordering::Relaxed);
        }
        if jobs.len() > 20 {
            jobs.clear();
        }
        jobs.insert(job_id, job.clone());
    }

    tokio::task::spawn_blocking(move || {
        let res = scan_directory_with_progress(&target, &job);
        let elapsed_ms = job.started_at.elapsed().as_millis() as u64;
        if let Ok(mut p) = job.progress.lock() {
            p.elapsed_ms = elapsed_ms;
            if job.cancelled.load(Ordering::Relaxed) {
                p.status = "cancelled".to_string();
            } else {
                match res {
                    Ok(data) => {
                        p.bytes_found = data.total_size;
                        p.skipped = data.skipped;
                        p.status = "done".to_string();
                        p.result = Some(data);
                    }
                    Err(err) => {
                        p.status = "error".to_string();
                        p.error = Some(err);
                    }
                }
            }
        }
    });

    Json(StartScanResponse { job_id })
}

async fn api_scan_status(
    State(state): State<AppState>,
    Query(query): Query<JobQuery>,
) -> impl IntoResponse {
    let job = state
        .jobs
        .lock()
        .ok()
        .and_then(|jobs| jobs.get(&query.job_id).cloned());

    match job {
        Some(j) => {
            let mut snapshot = j.progress.lock().unwrap().clone();
            if snapshot.status == "scanning" {
                snapshot.elapsed_ms = j.started_at.elapsed().as_millis() as u64;
            }
            (StatusCode::OK, Json(serde_json::to_value(snapshot).unwrap())).into_response()
        }
        None => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "Scan job not found" })),
        )
            .into_response(),
    }
}

async fn api_scan_cancel(
    State(state): State<AppState>,
    Query(query): Query<JobQuery>,
) -> impl IntoResponse {
    if let Ok(jobs) = state.jobs.lock() {
        if let Some(j) = jobs.get(&query.job_id) {
            j.cancelled.store(true, Ordering::Relaxed);
        }
    }
    Json(serde_json::json!({ "ok": true }))
}

async fn api_delete(Json(req): Json<DeleteRequest>) -> impl IntoResponse {
    let raw = req.path.trim().to_string();
    if raw.is_empty() || raw == "/" {
        return (
            StatusCode::BAD_REQUEST,
            Json(DeleteResponse {
                ok: false,
                message: "Refusing to delete empty or root path.".to_string(),
            }),
        );
    }

    let result = tokio::task::spawn_blocking(move || {
        let path = PathBuf::from(&raw);
        let canonical = fs::canonicalize(&path)
            .map_err(|e| format!("Path not found or inaccessible: {}", e))?;

        if canonical.parent().is_none() {
            return Err("Refusing to delete filesystem root.".to_string());
        }

        let meta = fs::symlink_metadata(&canonical)
            .map_err(|e| format!("Cannot inspect path: {}", e))?;

        if meta.is_dir() {
            fs::remove_dir_all(&canonical)
                .map_err(|e| format!("Failed to delete folder: {}", e))?;
        } else {
            fs::remove_file(&canonical).map_err(|e| format!("Failed to delete file: {}", e))?;
        }

        Ok(canonical.to_string_lossy().to_string())
    })
    .await
    .unwrap_or_else(|e| Err(format!("Delete task failed: {}", e)));

    match result {
        Ok(deleted) => (
            StatusCode::OK,
            Json(DeleteResponse {
                ok: true,
                message: format!("Deleted {}", deleted),
            }),
        ),
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(DeleteResponse {
                ok: false,
                message: err,
            }),
        ),
    }
}

fn main() {
    let (tx, rx) = mpsc::channel::<String>();

    // Start local axum API server on a background thread using an ephemeral port
    thread::spawn(move || {
        let rt = tokio::runtime::Runtime::new().expect("Failed to create tokio runtime");
        rt.block_on(async move {
            let state = AppState {
                jobs: Arc::new(Mutex::new(HashMap::new())),
                next_id: Arc::new(AtomicU64::new(1)),
            };

            let app = Router::new()
                .route("/", get(index))
                .route("/icon.png", get(icon_png))
                .route("/api/defaults", get(api_defaults))
                .route("/api/scan/start", get(api_scan_start))
                .route("/api/scan/status", get(api_scan_status))
                .route("/api/scan/cancel", post(api_scan_cancel))
                .route("/api/delete", post(api_delete))
                .with_state(state);

            let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
                .await
                .expect("Failed to bind local port");

            let addr = listener.local_addr().unwrap();
            let url = format!("http://{}", addr);
            let _ = tx.send(url);

            axum::serve(listener, app).await.unwrap();
        });
    });

    let url = rx.recv().expect("Local server failed to start");

    // Create native macOS window + WKWebView on the main thread
    let event_loop = EventLoop::new();
    let window = WindowBuilder::new()
        .with_title("Rust Disk Space Analyzer")
        .with_inner_size(LogicalSize::new(1240.0, 820.0))
        .with_min_inner_size(LogicalSize::new(760.0, 520.0))
        .build(&event_loop)
        .expect("Failed to create window");

    let _webview = WebViewBuilder::new()
        .with_url(&url)
        .with_ipc_handler(|msg| {
            if msg.body() == "quit" {
                std::process::exit(0);
            }
        })
        .build(&window)
        .expect("Failed to create WebView");

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;

        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            }
            | Event::LoopDestroyed => {
                *control_flow = ControlFlow::Exit;
                std::process::exit(0);
            }
            _ => {}
        }
    });
}
