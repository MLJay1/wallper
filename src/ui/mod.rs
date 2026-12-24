use crate::config::{Config, SaveConfig, BUILTIN_CATEGORIES, SOURCES_CATALOG};
use crate::ipc::{send_request, IpcRequest, IpcResponse};
use crate::paths::AppPaths;
use crate::platform::{current_platform, Platform};
use crate::tray::build_minimal_icon_rgba;
use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::json;
use std::fs;
use std::path::Path;
use tao::dpi::LogicalSize;
use tao::event::{Event, WindowEvent};
use tao::event_loop::{ControlFlow, EventLoop};
use tao::window::{Icon, WindowBuilder};
use wry::http::{header, Request, Response, StatusCode};
use wry::{RequestAsyncResponder, WebContext, WebViewBuilder};

const INDEX_HTML: &str = include_str!("index.html");

pub fn run_ui(paths: AppPaths) -> Result<()> {
    let platform = current_platform();
    platform.enable_dpi_awareness();

    let event_loop = EventLoop::new();
    let (icon_rgba, icon_w, icon_h) = build_minimal_icon_rgba();
    let window_icon = Icon::from_rgba(icon_rgba, icon_w, icon_h).ok();

    let window = WindowBuilder::new()
        .with_title("Wallper")
        .with_inner_size(LogicalSize::new(450.0, 720.0))
        .with_min_inner_size(LogicalSize::new(390.0, 520.0))
        .with_window_icon(window_icon)
        .build(&event_loop)
        .context("Failed creating settings window")?;

    let webview_data_dir = paths.data_dir.join("webview2");
    let _ = fs::create_dir_all(&webview_data_dir);
    let mut web_context = WebContext::new(Some(webview_data_dir));

    let proxy_paths = paths.clone();
    let _webview = WebViewBuilder::with_web_context(&mut web_context)
        .with_asynchronous_custom_protocol(
            "wallper".into(),
            move |_webview_id, request, responder| {
                let paths = proxy_paths.clone();
                std::thread::spawn(move || {
                    handle_protocol_request(request, responder, &paths);
                });
            },
        )
        .with_url("http://wallper.localhost/")
        .with_devtools(cfg!(debug_assertions))
        .build(&window)
        .context("Failed creating WebView2 settings UI")?;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        if let Event::WindowEvent {
            event: WindowEvent::CloseRequested,
            ..
        } = event
        {
            *control_flow = ControlFlow::Exit;
        }
    });
}

fn handle_protocol_request(
    request: Request<Vec<u8>>,
    responder: RequestAsyncResponder,
    paths: &AppPaths,
) {
    let path = request.uri().path();
    let method = request.method().as_str();

    let resp = match (method, path) {
        ("GET", "/") | ("GET", "/index.html") => html_response(INDEX_HTML),
        ("GET", "/api/snapshot") => handle_snapshot(),
        ("POST", "/api/config") => handle_update_config(request.body()),
        ("POST", "/api/preview-prune") => handle_preview_prune(request.body()),
        ("POST", "/api/next") => forward_ipc(&IpcRequest::RotateNow),
        ("POST", "/api/save-now") => forward_ipc(&IpcRequest::SaveCurrent),
        ("POST", "/api/toggle-pause") => forward_ipc(&IpcRequest::TogglePause),
        ("POST", "/api/pick-folder") => handle_pick_folder(request.body()),
        ("POST", "/api/open-folder") => handle_open_folder(request.body(), paths),
        ("POST", "/api/open-url") => handle_open_url(request.body()),
        ("POST", "/api/quit") => {
            let _ = send_request(&IpcRequest::Quit);
            // Exit UI process shortly after responding
            std::thread::spawn(|| {
                std::thread::sleep(std::time::Duration::from_millis(80));
                std::process::exit(0);
            });
            json_response(StatusCode::OK, json!({ "status": "ok" }))
        }
        ("GET", "/api/preview/desktop") => serve_preview(true),
        ("GET", "/api/preview/lockscreen") => serve_preview(false),
        _ => json_response(
            StatusCode::NOT_FOUND,
            json!({ "status": "error", "message": "Not found" }),
        ),
    };

    responder.respond(resp);
}

fn handle_snapshot() -> Response<std::borrow::Cow<'static, [u8]>> {
    let catalog: Vec<_> = BUILTIN_CATEGORIES
        .iter()
        .map(|(slug, label)| json!({ "slug": slug, "label": label }))
        .collect();

    match send_request(&IpcRequest::GetSnapshot) {
        Ok(IpcResponse::Ok {
            snapshot, message, ..
        }) => json_response(
            StatusCode::OK,
            json!({
                "status": "ok",
                "snapshot": snapshot,
                "message": message,
                "categories_catalog": catalog,
                "sources_catalog": SOURCES_CATALOG
            }),
        ),
        Ok(IpcResponse::Error { message }) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "status": "error", "message": message }),
        ),
        Err(e) => json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "status": "error", "message": format!("{e}") }),
        ),
    }
}

fn handle_update_config(body: &[u8]) -> Response<std::borrow::Cow<'static, [u8]>> {
    let cfg: Config = match serde_json::from_slice(body) {
        Ok(c) => c,
        Err(e) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({ "status": "error", "message": format!("Invalid config JSON: {e}") }),
            )
        }
    };
    forward_ipc(&IpcRequest::UpdateConfig(cfg))
}

fn handle_preview_prune(body: &[u8]) -> Response<std::borrow::Cow<'static, [u8]>> {
    let save_cfg: SaveConfig = match serde_json::from_slice(body) {
        Ok(c) => c,
        Err(e) => {
            return json_response(
                StatusCode::BAD_REQUEST,
                json!({ "status": "error", "message": format!("Invalid save config JSON: {e}") }),
            )
        }
    };
    forward_ipc(&IpcRequest::PreviewPrune(save_cfg))
}

fn forward_ipc(req: &IpcRequest) -> Response<std::borrow::Cow<'static, [u8]>> {
    match send_request(req) {
        Ok(IpcResponse::Ok {
            snapshot,
            preview,
            message,
        }) => json_response(
            StatusCode::OK,
            json!({
                "status": "ok",
                "snapshot": snapshot,
                "preview": preview,
                "message": message
            }),
        ),
        Ok(IpcResponse::Error { message }) => json_response(
            StatusCode::BAD_REQUEST,
            json!({ "status": "error", "message": message }),
        ),
        Err(e) => json_response(
            StatusCode::SERVICE_UNAVAILABLE,
            json!({ "status": "error", "message": format!("{e}") }),
        ),
    }
}

#[derive(Deserialize)]
struct FolderPayload {
    path: Option<String>,
}

fn handle_pick_folder(body: &[u8]) -> Response<std::borrow::Cow<'static, [u8]>> {
    let payload: FolderPayload = serde_json::from_slice(body).unwrap_or(FolderPayload { path: None });
    let initial = payload.path.as_deref().filter(|s| !s.is_empty()).map(Path::new);
    let platform = current_platform();
    match platform.pick_folder(initial) {
        Ok(Some(chosen)) => json_response(
            StatusCode::OK,
            json!({ "status": "ok", "folder": chosen.to_string_lossy() }),
        ),
        Ok(None) => json_response(StatusCode::OK, json!({ "status": "ok", "folder": null })),
        Err(e) => json_response(
            StatusCode::INTERNAL_SERVER_ERROR,
            json!({ "status": "error", "message": format!("{e}") }),
        ),
    }
}

fn handle_open_folder(body: &[u8], paths: &AppPaths) -> Response<std::borrow::Cow<'static, [u8]>> {
    let payload: FolderPayload = serde_json::from_slice(body).unwrap_or(FolderPayload { path: None });
    let dir = payload
        .path
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| paths.default_save_dir.to_string_lossy().into_owned());
    let _ = fs::create_dir_all(&dir);
    let platform = current_platform();
    let _ = platform.open_in_shell(&dir);
    json_response(StatusCode::OK, json!({ "status": "ok" }))
}

#[derive(Deserialize)]
struct UrlPayload {
    url: String,
}

fn handle_open_url(body: &[u8]) -> Response<std::borrow::Cow<'static, [u8]>> {
    if let Ok(payload) = serde_json::from_slice::<UrlPayload>(body) {
        if payload.url.starts_with("https://") || payload.url.starts_with("http://") {
            let platform = current_platform();
            let _ = platform.open_in_shell(&payload.url);
        }
    }
    json_response(StatusCode::OK, json!({ "status": "ok" }))
}

fn serve_preview(desktop: bool) -> Response<std::borrow::Cow<'static, [u8]>> {
    let local_path = match send_request(&IpcRequest::GetSnapshot) {
        Ok(IpcResponse::Ok {
            snapshot: Some(snap),
            ..
        }) => {
            let rec = if desktop {
                snap.state.current_desktop
            } else {
                snap.state.current_lockscreen
            };
            rec.map(|r| r.local_path)
        }
        _ => None,
    };

    let Some(path_str) = local_path else {
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(std::borrow::Cow::Borrowed(&[][..]))
            .unwrap();
    };

    let Ok(bytes) = fs::read(&path_str) else {
        return Response::builder()
            .status(StatusCode::NOT_FOUND)
            .body(std::borrow::Cow::Borrowed(&[][..]))
            .unwrap();
    };

    let mime = if path_str.to_ascii_lowercase().ends_with(".png") {
        "image/png"
    } else {
        "image/jpeg"
    };

    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, mime)
        .header(header::CACHE_CONTROL, "no-store")
        .body(std::borrow::Cow::Owned(bytes))
        .unwrap()
}

fn html_response(html: &'static str) -> Response<std::borrow::Cow<'static, [u8]>> {
    Response::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "text/html; charset=utf-8")
        .header(header::CACHE_CONTROL, "no-store")
        .body(std::borrow::Cow::Borrowed(html.as_bytes()))
        .unwrap()
}

fn json_response(
    status: StatusCode,
    val: serde_json::Value,
) -> Response<std::borrow::Cow<'static, [u8]>> {
    let bytes = serde_json::to_vec(&val).unwrap_or_else(|_| b"{}".to_vec());
    Response::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json")
        .header(header::CACHE_CONTROL, "no-store")
        .body(std::borrow::Cow::Owned(bytes))
        .unwrap()
}
