//! The settings panel's server side: the custom stylesheet, the status, who
//! else is logged in, "start with my PC" and the tunnel for the phone. All of
//! it behind the gate; the panel's page code loads when it first opens.

use axum::{
    Json,
    body::Body,
    extract::State,
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    app::{ApiError, Shared},
    backend::Backend,
    extras::{self, Autostart, TunnelError},
};

/// The longest custom status Discord takes.
const CUSTOM_MAX: usize = 128;

#[derive(Serialize)]
pub struct Phone {
    /// `on` while the tunnel runs.
    state: &'static str,
    /// Whether `cloudflared` is installed, which the tunnel needs.
    installed: bool,
    /// The tunnel's address and the login address on it (the secret is in
    /// it), with that as a QR code.
    #[serde(skip_serializing_if = "Option::is_none")]
    url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    link: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    qr: Option<String>,
}

async fn phone_view<B: Backend>(state: &Shared<B>) -> Phone {
    let mut guard = state.phone.lock().await;
    if guard.as_mut().is_some_and(|tunnel| !tunnel.alive())
        && let Some(gone) = guard.take()
    {
        state.auth.allow_origin(&gone.url, false);
    }
    let installed = extras::installed(state.at.cloudflared());
    match guard.as_ref() {
        Some(tunnel) => {
            let link = format!("{}/login?key={}", tunnel.url, state.auth.secret());
            Phone {
                state: "on",
                installed,
                url: Some(tunnel.url.clone()),
                qr: extras::qr_svg(&link),
                link: Some(link),
            }
        }
        None => Phone {
            state: "off",
            installed,
            url: None,
            link: None,
            qr: None,
        },
    }
}

/// `GET /api/settings`: what the panel shows when it opens.
pub async fn settings<B: Backend>(State(state): State<Shared<B>>) -> Json<Value> {
    let snap = state.backend.snap();
    let status = if snap.presence.is_empty() {
        "online"
    } else {
        snap.presence.as_str()
    };
    let text = snap
        .custom_status
        .as_ref()
        .map(|custom| custom.text.clone())
        .unwrap_or_default();
    Json(json!({
        "css": extras::css_own(&state.at),
        "dir": state.at.data_dir.as_ref().map(|dir| dir.display().to_string()),
        "status": status,
        "text": text,
        "autostart": extras::autostart_state(),
        "phone": phone_view(&state).await,
    }))
}

#[derive(Deserialize)]
pub struct Css {
    css: String,
}

/// `PUT /api/settings/css`: the box's text, kept as `custom.css` in the data
/// folder. Empty takes it away.
pub async fn put_css<B: Backend>(
    State(state): State<Shared<B>>,
    Json(body): Json<Css>,
) -> Result<Json<Value>, ApiError> {
    extras::css_write(&state.at, &body.css)
        .map_err(|error| ApiError::new(StatusCode::BAD_REQUEST, &format!("{error:#}")))?;
    let name = extras::css_read(&state.at).map(|(_, name)| name);
    Ok(Json(json!({ "v": name })))
}

/// `GET /custom.css?v=NAME`: the stylesheet, as the page links it.
pub async fn custom_css<B: Backend>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
) -> Response {
    let Some((text, name)) = extras::css_read(&state.at) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let tag = format!("\"{name}\"");
    let fresh = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|value| value.to_str().ok())
        .is_some_and(|tags| tags.split(',').any(|candidate| candidate.trim() == tag));
    let mut response = if fresh {
        let mut response = Response::new(Body::empty());
        *response.status_mut() = StatusCode::NOT_MODIFIED;
        response
    } else {
        Response::new(Body::from(text))
    };
    let out = response.headers_mut();
    out.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/css; charset=utf-8"),
    );
    if let Ok(tag) = HeaderValue::from_str(&tag) {
        out.insert(header::ETAG, tag);
    }
    out.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-cache"),
    );
    response
}

#[derive(Deserialize)]
pub struct Presence {
    status: String,
    #[serde(default)]
    text: String,
}

/// `POST /api/status`: the status and the custom status text.
pub async fn post_status<B: Backend>(
    State(state): State<Shared<B>>,
    Json(body): Json<Presence>,
) -> Result<Json<Value>, ApiError> {
    if !["online", "idle", "dnd", "invisible"].contains(&body.status.as_str()) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "Pick a status from the list.",
        ));
    }
    let text = body.text.trim();
    if text.chars().count() > CUSTOM_MAX {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            &format!("A custom status is at most {CUSTOM_MAX} characters."),
        ));
    }
    state
        .backend
        .set_presence(&body.status, text)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "Discord refused the status");
            ApiError(StatusCode::BAD_GATEWAY, error.to_string())
        })?;
    Ok(Json(json!({ "status": body.status, "text": text })))
}

/// `POST /api/access/others`: a new secret. Every browser logged in before,
/// and every login link given out, stops working; this browser gets the new
/// cookie in the answer.
pub async fn post_others<B: Backend>(
    State(state): State<Shared<B>>,
    headers: HeaderMap,
) -> Result<Response, ApiError> {
    let Some(file) = &state.at.secret_file else {
        return Err(ApiError::new(
            StatusCode::SERVICE_UNAVAILABLE,
            "The secret is not kept in a file here, so it cannot be changed from the page.",
        ));
    };
    let secret = crate::auth::replace(file)
        .map_err(|error| ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("{error:#}")))?;
    state
        .auth
        .rotate(&secret)
        .map_err(|error| ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    let secure = headers
        .get("x-forwarded-proto")
        .is_some_and(|proto| proto == "https");
    let mut response = Json(json!({ "ok": true })).into_response();
    if let Ok(cookie) = HeaderValue::from_str(&state.auth.set_cookie(secure)) {
        response.headers_mut().insert(header::SET_COOKIE, cookie);
    }
    Ok(response)
}

#[derive(Deserialize)]
pub struct Choice {
    on: bool,
}

/// `PUT /api/settings/autostart`.
pub async fn put_autostart<B: Backend>(
    State(state): State<Shared<B>>,
    Json(choice): Json<Choice>,
) -> Result<Json<Autostart>, ApiError> {
    let exe = std::env::current_exe()
        .map_err(|error| ApiError(StatusCode::INTERNAL_SERVER_ERROR, error.to_string()))?;
    extras::autostart_set(choice.on, &exe, &state.exe_args)
        .map_err(|error| ApiError::new(StatusCode::BAD_REQUEST, &format!("{error:#}")))?;
    Ok(Json(extras::autostart_state()))
}

/// `POST /api/phone`: starts or stops the tunnel. Starting waits for its
/// address, up to about 45 seconds.
pub async fn post_phone<B: Backend>(
    State(state): State<Shared<B>>,
    Json(choice): Json<Choice>,
) -> Result<Json<Phone>, ApiError> {
    if !choice.on {
        if let Some(tunnel) = state.phone.lock().await.take() {
            state.auth.allow_origin(&tunnel.url, false);
        }
        return Ok(Json(phone_view(&state).await));
    }
    if state.phone.lock().await.is_none() {
        let started = extras::tunnel_start(state.at.cloudflared(), &state.at.local).await;
        match started {
            Ok(tunnel) => {
                state.auth.allow_origin(&tunnel.url, true);
                *state.phone.lock().await = Some(tunnel);
            }
            Err(TunnelError::Missing) => {
                return Err(ApiError::new(
                    StatusCode::FAILED_DEPENDENCY,
                    "cloudflared is not installed.",
                ));
            }
            Err(TunnelError::Failed(why)) => {
                return Err(ApiError(StatusCode::BAD_GATEWAY, why));
            }
        }
    }
    Ok(Json(phone_view(&state).await))
}
