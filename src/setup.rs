//! The first run: when no Discord login is set up, a small page (behind the
//! same gate as everything) links the account by QR code, the way Discord's
//! own login page does, with the code Yapfast's Discord crate shows. The
//! login is saved in the data folder and the program goes on to serve.
//!
//! Nobody pastes a token. The page asks Discord for a code, shows it, and the
//! phone app scans it and asks to confirm.

use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Context, Result};
use axum::{
    Json, Router,
    body::Body,
    extract::{Path, RawQuery, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::Response,
    routing::{any, get, post},
};
use serde::{Deserialize, Serialize};
use tokio::{sync::oneshot, task::AbortHandle};
use yapfast_discord::remote_auth::{self, Step, Stopped};

use crate::{
    app,
    auth::Auth,
    extras::{self, Autostart, Where},
    page,
};

/// Where the linking has got to, as the page shows it.
#[derive(Serialize, Default, Clone, Debug, PartialEq, Eq)]
pub struct View {
    /// `idle`, `code`, `scanned`, `captcha`, `done` or `error`.
    pub stage: &'static str,
    /// The code, as an SVG.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub qr: Option<String>,
    /// Who scanned it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// A page to solve Discord's captcha on, which runs on this machine.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub captcha: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

struct Shared {
    auth: Auth,
    at: Where,
    view: Mutex<View>,
    task: Mutex<Option<AbortHandle>>,
    done: Mutex<Option<oneshot::Sender<String>>>,
    /// "Start with my PC" runs this program with these arguments.
    exe_args: Vec<String>,
}

type St = Arc<Shared>;

/// What the router needs to be told, and gives back.
pub struct Setup {
    pub auth: Auth,
    pub at: Where,
    pub exe_args: Vec<String>,
}

pub fn router(setup: Setup) -> (Router, oneshot::Receiver<String>) {
    let (send, receive) = oneshot::channel();
    let state = Arc::new(Shared {
        auth: setup.auth,
        at: setup.at,
        view: Mutex::new(View {
            stage: "idle",
            ..View::default()
        }),
        task: Mutex::default(),
        done: Mutex::new(Some(send)),
        exe_args: setup.exe_args,
    });
    let router = Router::new()
        .route("/", get(index))
        .route("/login", any(login))
        .route("/favicon.svg", get(app::favicon))
        .route("/setup/state", get(state_of))
        .route("/setup/start", post(start))
        .route("/setup/autostart", post(autostart))
        .route("/setup/{name}", get(file))
        .layer(axum::extract::DefaultBodyLimit::max(4 * 1024))
        .layer(middleware::from_fn_with_state(state.clone(), gate))
        .with_state(state);
    (router, receive)
}

async fn gate(State(state): State<St>, request: Request, next: Next) -> Response {
    app::gate_with(&state.auth, request, next).await
}

async fn login(
    State(state): State<St>,
    method: Method,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> Response {
    app::login_response(&state.auth, &method, &headers, query.as_deref())
}

async fn index() -> Response {
    let mut response = Response::new(Body::from(page::SETUP_HTML));
    let out = response.headers_mut();
    out.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    out.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(page::SETUP_CSP),
    );
    response
}

async fn file(Path(name): Path<String>, headers: HeaderMap) -> Response {
    page::serve_asset(&[&page::SETUP_JS, &page::SETUP_CSS], &name, &headers)
}

#[derive(Serialize)]
struct Out {
    #[serde(flatten)]
    view: View,
    autostart: Autostart,
}

async fn state_of(State(state): State<St>) -> Json<Out> {
    Json(Out {
        view: state.view.lock().unwrap().clone(),
        autostart: extras::autostart_state(),
    })
}

/// `POST /setup/start`: asks Discord for a code (a new one each time).
async fn start(State(state): State<St>) -> Json<Out> {
    if let Some(old) = state.task.lock().unwrap().take() {
        old.abort();
    }
    *state.view.lock().unwrap() = View {
        stage: "idle",
        ..View::default()
    };
    let task = tokio::spawn({
        let state = state.clone();
        async move {
            let shown = state.clone();
            let result = remote_auth::link(move |step| {
                let mut view = shown.view.lock().unwrap();
                match step {
                    Step::Code(address) => {
                        *view = View {
                            stage: "code",
                            qr: extras::qr_svg(&address),
                            ..View::default()
                        }
                    }
                    Step::Scanned { name, .. } => {
                        *view = View {
                            stage: "scanned",
                            name: Some(name),
                            ..View::default()
                        }
                    }
                    Step::Captcha(address) => {
                        *view = View {
                            stage: "captcha",
                            captcha: Some(address),
                            ..View::default()
                        }
                    }
                }
            })
            .await;
            match result.and_then(|token| keep(&state, &token)) {
                Ok(()) => {}
                Err(error) => {
                    let text = match error.downcast_ref::<Stopped>() {
                        Some(stopped) => stopped.to_string(),
                        None => format!("{error:#}"),
                    };
                    tracing::warn!("linking stopped: {text}");
                    *state.view.lock().unwrap() = View {
                        stage: "error",
                        error: Some(text),
                        ..View::default()
                    };
                }
            }
        }
    });
    *state.task.lock().unwrap() = Some(task.abort_handle());
    state_of(State(state)).await
}

/// Saves the login and tells the program it can go on.
fn keep(state: &St, token: &str) -> Result<()> {
    let dir = state
        .at
        .data_dir
        .as_ref()
        .context("there is no folder to keep the login in")?;
    extras::token_save(dir, token)?;
    *state.view.lock().unwrap() = View {
        stage: "done",
        ..View::default()
    };
    if let Some(send) = state.done.lock().unwrap().take() {
        let _ = send.send(token.to_owned());
    }
    Ok(())
}

#[derive(Deserialize)]
struct Choice {
    on: bool,
}

async fn autostart(
    State(state): State<St>,
    Json(choice): Json<Choice>,
) -> Result<Json<Autostart>, app::ApiError> {
    let exe = std::env::current_exe()
        .map_err(|error| app::ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    extras::autostart_set(choice.on, &exe, &state.exe_args)
        .map_err(|error| app::ApiError(StatusCode::BAD_REQUEST, format!("{error:#}")))?;
    Ok(Json(extras::autostart_state()))
}

/// Serves the setup page until the account is linked, and returns the login.
/// After the page has been told, the server stops, so the caller can serve
/// the real thing on the same address.
pub async fn run(listener: tokio::net::TcpListener, setup: Setup) -> Result<String> {
    let (router, done) = router(setup);
    let (stop, stopped) = oneshot::channel::<()>();
    let server = tokio::spawn(async move {
        axum::serve(listener, router)
            .with_graceful_shutdown(async {
                let _ = stopped.await;
            })
            .await
    });
    let token = tokio::select! {
        token = done => token.context("the setup page ended without a login")?,
        _ = crate::shutdown() => anyhow::bail!("stopped before the account was linked"),
    };
    // Long enough for the page to ask once more and see it is done.
    tokio::time::sleep(Duration::from_millis(2500)).await;
    let _ = stop.send(());
    let _ = tokio::time::timeout(Duration::from_secs(3), server).await;
    Ok(token)
}

/// Opens the setup page in the person's browser, with the login address that
/// holds the secret. Says whether it could.
pub fn open_browser(address: &str) -> bool {
    #[cfg(target_os = "linux")]
    let (program, args): (&str, Vec<&str>) = ("xdg-open", vec![address]);
    #[cfg(target_os = "macos")]
    let (program, args): (&str, Vec<&str>) = ("open", vec![address]);
    #[cfg(windows)]
    let (program, args): (&str, Vec<&str>) = ("cmd", vec!["/c", "start", "", address]);
    #[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
    let (program, args): (&str, Vec<&str>) = ("true", vec![]);
    std::process::Command::new(program)
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .is_ok()
}

#[cfg(test)]
mod tests {
    use axum::body::to_bytes;
    use tower::ServiceExt;

    use super::*;

    const SECRET: &str = "0123456789abcdef0123456789abcdef0123456789abcdef";

    fn app() -> (Router, String) {
        let auth = Auth::new(SECRET, vec![]).unwrap();
        let cookie = auth.set_cookie(false).split(';').next().unwrap().to_owned();
        let (router, _done) = router(Setup {
            auth,
            at: Where::default(),
            exe_args: vec![],
        });
        (router, cookie)
    }

    async fn get(
        app: &Router,
        path: &str,
        cookie: Option<&str>,
    ) -> (StatusCode, HeaderMap, Vec<u8>) {
        let mut request = axum::http::Request::get(path);
        if let Some(cookie) = cookie {
            request = request.header(header::COOKIE, cookie);
        }
        let response = app
            .clone()
            .oneshot(request.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let (parts, body) = response.into_parts();
        (
            parts.status,
            parts.headers,
            to_bytes(body, 1 << 20).await.unwrap().to_vec(),
        )
    }

    #[tokio::test]
    async fn the_setup_page_is_behind_the_same_gate_and_has_its_own_policy() {
        let (app, cookie) = app();
        assert_eq!(get(&app, "/", None).await.0, StatusCode::NOT_FOUND);
        assert_eq!(
            get(&app, "/setup/state", None).await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            get(&app, "/api/lists", Some(&cookie)).await.0,
            StatusCode::NOT_FOUND
        );
        let (status, headers, body) = get(&app, "/", Some(&cookie)).await;
        assert_eq!(status, StatusCode::OK);
        let html = String::from_utf8(body).unwrap();
        assert!(html.contains("Scan QR Code") && !html.contains("<script>"));
        let csp = headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
        assert!(csp.contains("script-src 'self';") && !csp.contains("unsafe"));
        // Its script and style are the ones the page names.
        for name in [page::SETUP_JS.name, page::SETUP_CSS.name] {
            assert!(html.contains(&format!("/setup/{name}")), "{name}");
            let (status, ..) = get(&app, &format!("/setup/{name}"), Some(&cookie)).await;
            assert_eq!(status, StatusCode::OK);
        }
        let (status, _, body) = get(&app, "/setup/state", Some(&cookie)).await;
        assert_eq!(status, StatusCode::OK);
        let state: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(state["stage"], "idle");
        assert!(state["autostart"]["can"].is_boolean());
    }

    #[test]
    fn the_login_is_saved_and_the_program_told() {
        let dir = std::env::temp_dir().join(format!("yaplite-setup-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (send, mut receive) = oneshot::channel();
        let state = Arc::new(Shared {
            auth: Auth::new(SECRET, vec![]).unwrap(),
            at: Where {
                data_dir: Some(dir.clone()),
                ..Where::default()
            },
            view: Mutex::default(),
            task: Mutex::default(),
            done: Mutex::new(Some(send)),
            exe_args: vec![],
        });
        keep(&state, "abc.def.ghi").unwrap();
        assert_eq!(receive.try_recv().unwrap(), "abc.def.ghi");
        assert_eq!(state.view.lock().unwrap().stage, "done");
        assert_eq!(
            std::fs::read_to_string(dir.join("token")).unwrap(),
            "abc.def.ghi"
        );
        // Nowhere to keep it: an error, and nobody is told.
        let (send, mut receive) = oneshot::channel();
        let nowhere = Arc::new(Shared {
            auth: Auth::new(SECRET, vec![]).unwrap(),
            at: Where::default(),
            view: Mutex::default(),
            task: Mutex::default(),
            done: Mutex::new(Some(send)),
            exe_args: vec![],
        });
        assert!(keep(&nowhere, "x").is_err());
        assert!(receive.try_recv().is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}
