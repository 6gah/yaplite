//! The web side: one page, a small JSON API and one WebSocket, all behind
//! the gate in [`crate::auth`].

use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use axum::{
    Json, Router,
    body::Body,
    body::Bytes,
    extract::{DefaultBodyLimit, Path, Query, RawQuery, Request, State, WebSocketUpgrade, ws},
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{any, get, post, put},
};
use futures_util::{SinkExt, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::broadcast::error::RecvError;
use yapfast_discord::{ready::PRIVATE, service::Live};

use crate::{
    auth::Auth,
    backend::Backend,
    extras::{self, Where},
    images, lists, page, panel, people, render,
};

/// The most files one message carries, as Discord allows.
const MAX_FILES: usize = 10;
/// The most this site takes for one message's files: they are held in memory
/// while they go to Discord, so this is lower than what Nitro allows.
const UPLOAD_TOTAL: u64 = 100 * 1024 * 1024;
/// The most a request for a message with files may weigh: the files and their
/// description.
const UPLOAD_BODY: usize = UPLOAD_TOTAL as usize + HEAD_MAX + 4;
/// The longest description of the files of a message.
const HEAD_MAX: usize = 16 * 1024;
/// A typing notice is passed on at most this often per channel: the page asks
/// about every 8 seconds, and Discord shows one for about 10.
const TYPING_EVERY: Duration = Duration::from_secs(5);

pub struct AppState<B: Backend> {
    pub backend: B,
    pub auth: Auth,
    pub pictures: images::Cache,
    /// Where the settings panel keeps things; see [`extras::Where`].
    pub at: Where,
    /// The arguments "start with my PC" starts this program with.
    pub exe_args: Vec<String>,
    /// The tunnel to the phone, while there is one.
    pub phone: tokio::sync::Mutex<Option<extras::Tunnel>>,
    /// When this account last showed it was typing, by channel.
    typed: Mutex<HashMap<String, Instant>>,
    /// The call this server holds, when it joins calls.
    #[cfg(feature = "calls")]
    pub calls: Option<Arc<crate::calls::Calls>>,
}

/// What the app may do besides text.
#[derive(Default)]
pub struct Extras {
    #[cfg(feature = "calls")]
    pub calls: Option<Arc<crate::calls::Calls>>,
}

pub type Shared<B> = Arc<AppState<B>>;

/// The app with the default picture cache.
pub fn router<B: Backend>(backend: B, auth: Auth) -> Router {
    router_with(backend, auth, images::Cache::default())
}

pub fn router_with<B: Backend>(backend: B, auth: Auth, pictures: images::Cache) -> Router {
    router_full(
        backend,
        auth,
        pictures,
        Where::default(),
        Vec::new(),
        Extras::default(),
    )
}

pub fn router_full<B: Backend>(
    backend: B,
    auth: Auth,
    pictures: images::Cache,
    at: Where,
    exe_args: Vec<String>,
    #[cfg_attr(not(feature = "calls"), allow(unused_variables))] extras: Extras,
) -> Router {
    let state = Arc::new(AppState {
        backend,
        auth,
        pictures,
        at,
        exe_args,
        phone: tokio::sync::Mutex::default(),
        typed: Mutex::default(),
        #[cfg(feature = "calls")]
        calls: extras.calls,
    });

    let router = Router::new()
        .route("/", get(index::<B>))
        .route("/login", any(login::<B>))
        .route("/custom.css", get(panel::custom_css::<B>))
        .route("/settings/{name}", get(settings_file))
        .route("/api/settings", get(panel::settings::<B>))
        .route(
            "/api/settings/css",
            axum::routing::put(panel::put_css::<B>)
                .layer(DefaultBodyLimit::max(extras::CSS_MAX + 4096)),
        )
        .route(
            "/api/settings/autostart",
            axum::routing::put(panel::put_autostart::<B>),
        )
        .route("/api/status", post(panel::post_status::<B>))
        .route("/api/access/others", post(panel::post_others::<B>))
        .route("/api/phone", post(panel::post_phone::<B>))
        .route("/favicon.svg", get(favicon))
        .route("/img", get(img::<B>))
        .route("/api/lists", get(api_lists::<B>))
        .route("/api/profile/{user}", get(api_profile::<B>))
        .route("/api/guilds/{id}/channels", get(api_channels::<B>))
        .route(
            "/api/channels/{id}/messages",
            get(api_history::<B>).post(api_send::<B>),
        )
        .route(
            "/api/channels/{id}/messages/{message}",
            axum::routing::patch(api_edit::<B>).delete(api_delete::<B>),
        )
        .route(
            "/api/channels/{id}/messages/{message}/reactions/{emoji}",
            put(api_react::<B>).delete(api_unreact::<B>),
        )
        .route(
            "/api/channels/{id}/files",
            post(api_files::<B>).layer(DefaultBodyLimit::max(UPLOAD_BODY)),
        )
        .route("/api/channels/{id}/typing", post(api_typing::<B>))
        .route("/api/channels/{id}/members", get(api_members::<B>))
        .route("/api/channels/{id}/mentions", get(api_mentions::<B>))
        .route("/api/channels/{id}/emojis", get(api_emojis::<B>))
        .route("/api/channels/{id}/read", post(api_read::<B>))
        .route("/api/channels/{id}/stickers", get(api_stickers::<B>))
        .route("/api/channels/{id}/sticker", post(api_sticker::<B>))
        .route("/stickers/{name}", get(sticker_file))
        .route("/emoji/{name}", get(emoji_list))
        .route("/chat/{name}", get(chat_file))
        .route("/ws", get(socket::<B>));
    #[cfg(feature = "calls")]
    let router = router
        .route("/calls/ws", get(calls_socket::<B>))
        .route("/calls/{name}", get(calls_file));
    router
        .layer(DefaultBodyLimit::max(64 * 1024))
        .layer(middleware::from_fn(compress))
        .layer(middleware::from_fn_with_state(state.clone(), gate::<B>))
        .with_state(state)
}

fn not_found() -> Response {
    StatusCode::NOT_FOUND.into_response()
}

/// Everything but `/login` needs the cookie and a fitting origin; anything
/// else is a bare 404, the same as a path that does not exist.
async fn gate<B: Backend>(
    State(state): State<Shared<B>>,
    request: Request,
    next: Next,
) -> Response {
    gate_with(&state.auth, request, next).await
}

pub async fn gate_with(auth: &Auth, request: Request, next: Next) -> Response {
    let mut migrate = None;
    if request.uri().path() != "/login" {
        let headers = request.headers();
        if !auth.cookie_ok(headers) || !auth.origin_ok(request.method(), headers) {
            return not_found();
        }
        // Logged in under the old cookie name: hand over the new one.
        if auth.legacy_cookie_only(headers) {
            let secure = headers
                .get("x-forwarded-proto")
                .is_some_and(|proto| proto == "https");
            migrate = HeaderValue::from_str(&auth.set_cookie(secure)).ok();
        }
    }
    let mut response = next.run(request).await;
    let headers = response.headers_mut();
    if let Some(cookie) = migrate {
        headers.append(header::SET_COOKIE, cookie);
    }
    for (name, value) in [
        ("x-content-type-options", "nosniff"),
        ("referrer-policy", "no-referrer"),
        ("x-frame-options", "DENY"),
        ("cache-control", "no-store"),
    ] {
        // A picture sets its own caching.
        headers
            .entry(HeaderName::from_static(name))
            .or_insert(HeaderValue::from_static(value));
    }
    response
}

/// The longest JSON answer that is compressed; none comes near it.
const COMPRESS_UP_TO: usize = 16 * 1024 * 1024;
/// Shorter answers gain too little.
const COMPRESS_FROM: usize = 256;

/// JSON answers compressed as they go: brotli at a quick level with a small
/// window (little memory per answer), or gzip, for who takes it. The page
/// comes compressed already, and pictures are WebP, PNG or JPEG.
async fn compress(request: Request, next: Next) -> Response {
    let encoding = page::accepts(request.headers());
    let mut response = next.run(request).await;
    let json = response
        .headers()
        .get(header::CONTENT_TYPE)
        .is_some_and(|kind| kind.as_bytes().starts_with(b"application/json"));
    if !json || response.headers().contains_key(header::CONTENT_ENCODING) {
        return response;
    }
    response
        .headers_mut()
        .insert(header::VARY, HeaderValue::from_static("Accept-Encoding"));
    let Some(encoding) = encoding else {
        return response;
    };
    let (mut parts, body) = response.into_parts();
    let Ok(bytes) = axum::body::to_bytes(body, COMPRESS_UP_TO).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if bytes.len() < COMPRESS_FROM {
        return Response::from_parts(parts, Body::from(bytes));
    }
    let packed = match encoding {
        "br" => page::brotli_with(&bytes, 5, 18),
        _ => page::gzip_with(&bytes, 6),
    };
    parts.headers.remove(header::CONTENT_LENGTH);
    parts
        .headers
        .insert(header::CONTENT_ENCODING, HeaderValue::from_static(encoding));
    Response::from_parts(parts, Body::from(packed))
}

/// The tab's icon: static, so the browser's own request for one is not a 404.
pub async fn favicon() -> Response {
    let mut response = Response::new(Body::from(
        "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 32 32'><rect width='32' height='32' rx='8' fill='#8aa4ff'/><text x='16' y='23' font-family='sans-serif' font-size='20' font-weight='700' text-anchor='middle' fill='#101320'>y</text></svg>",
    ));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("image/svg+xml"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'"),
    );
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=86400"),
    );
    response
}

async fn index<B: Backend>(State(state): State<Shared<B>>, headers: HeaderMap) -> Response {
    // A custom stylesheet, when there is one, is linked after the page's own.
    let css = extras::css_read(&state.at).map(|(_, name)| name);
    // The channel this browser had open last comes with the page, which
    // saves the round trip for its messages.
    if let Some(first) = first_screen(&state, &headers).await {
        return page::serve_first(&headers, css.as_deref(), &first);
    }
    match css {
        Some(name) => page::serve_with_css(&headers, &name),
        None => page::serve(&headers),
    }
}

/// How long the page waits for Discord's answer before it goes without.
const FIRST_WAIT: std::time::Duration = std::time::Duration::from_millis(700);

/// The newest messages of the channel the `yl` cookie names, as the JSON
/// the page embeds, or none: no cookie, a channel this account cannot see
/// any more, or Discord too slow.
async fn first_screen<B: Backend>(state: &Shared<B>, headers: &HeaderMap) -> Option<String> {
    let channel = headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|value| value.to_str().ok())
        .flat_map(|value| value.split(';'))
        .find_map(|part| part.trim().strip_prefix("yl="))
        .filter(|id| snowflake(id))?;
    let place = lists::locate(&state.backend.snap(), channel)?;
    let answer = tokio::time::timeout(FIRST_WAIT, history_of(state, &place, channel, None))
        .await
        .ok()?
        .ok()?;
    // `<` is escaped, so the data can never close its own tag.
    Some(
        json!({ "c": channel, "r": answer })
            .to_string()
            .replace('<', "\\u003c"),
    )
}

/// The settings panel's script and style, loaded the first time it opens.
async fn settings_file(Path(name): Path<String>, headers: HeaderMap) -> Response {
    page::serve_asset(&[&page::SETTINGS_JS, &page::SETTINGS_CSS], &name, &headers)
}

/// The emoji list the picker loads when it first opens.
async fn emoji_list(Path(name): Path<String>, headers: HeaderMap) -> Response {
    page::serve_asset(&[&page::EMOJI], &name, &headers)
}

/// The sticker picker's script and style, and the Lottie player, each
/// loaded when first used.
async fn sticker_file(Path(name): Path<String>, headers: HeaderMap) -> Response {
    page::serve_asset(
        &[&page::STICKERS_JS, &page::STICKERS_CSS, &page::LOTTIE_JS],
        &name,
        &headers,
    )
}

/// The chat script and style, loaded the first time they are used.
async fn chat_file(Path(name): Path<String>, headers: HeaderMap) -> Response {
    page::serve_asset(&[&page::CHAT_JS, &page::CHAT_CSS], &name, &headers)
}

const SIGNED_IN: &str = "<!doctype html><meta charset=utf-8>\
<meta name=viewport content=\"width=device-width,initial-scale=1\">\
<meta http-equiv=refresh content=\"0;url=/\"><title>yaplite</title>\
<body style=\"background:#17181b;color:#e4e5e8;font:16px system-ui;padding:16px\">\
Signed in. <a href=\"/\" style=\"color:#8aa4ff\">Open yaplite</a>";

/// `/login?key=SECRET`: a right key gets the cookie and goes to the page.
async fn login<B: Backend>(
    State(state): State<Shared<B>>,
    method: Method,
    headers: HeaderMap,
    RawQuery(query): RawQuery,
) -> Response {
    login_response(&state.auth, &method, &headers, query.as_deref())
}

pub fn login_response(
    auth: &Auth,
    method: &Method,
    headers: &HeaderMap,
    query: Option<&str>,
) -> Response {
    let key = query.and_then(|query| query.split('&').find_map(|pair| pair.strip_prefix("key=")));
    if method != Method::GET || !key.is_some_and(|key| auth.key_ok(key)) {
        return not_found();
    }
    let secure = headers
        .get("x-forwarded-proto")
        .is_some_and(|proto| proto == "https");
    let Ok(cookie) = HeaderValue::from_str(&auth.set_cookie(secure)) else {
        return not_found();
    };
    // A small page rather than a redirect: the next step is a navigation of
    // this site's own page, so a browser that treats a redirect chain from
    // another site strictly still sends the cookie.
    let mut response = Response::new(Body::from(SIGNED_IN));
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("text/html; charset=utf-8"),
    );
    headers.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static("default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'"),
    );
    headers.insert(header::SET_COOKIE, cookie);
    response
}

pub struct ApiError(pub StatusCode, pub String);

impl ApiError {
    pub fn new(status: StatusCode, message: &str) -> Self {
        Self(status, message.to_owned())
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

/// What Discord said, for the page to show; the login is never in it.
fn upstream(error: &anyhow::Error) -> ApiError {
    tracing::warn!(%error, "Discord refused a request");
    // A rate limit is told as one, for the page to hold back (the hover
    // prefetch does).
    let limited = error.chain().any(|cause| {
        cause
            .downcast_ref::<yapfast_discord::api::Refused>()
            .is_some_and(yapfast_discord::api::Refused::rate_limited)
    });
    let status = if limited {
        StatusCode::TOO_MANY_REQUESTS
    } else {
        StatusCode::BAD_GATEWAY
    };
    ApiError(status, error.to_string())
}

#[derive(Deserialize)]
struct Picture {
    u: Option<String>,
    /// A custom emoji's id, in place of an address.
    e: Option<String>,
    /// With `e`: 1 for an animated emoji, which moves.
    a: Option<u8>,
    s: Option<u32>,
    w: Option<u32>,
    h: Option<u32>,
    full: Option<u8>,
    /// A sticker's id, with `f` its format (Discord's `format_type`), `a=1`
    /// to move and `j=1` for a Lottie sticker's animation file.
    k: Option<String>,
    f: Option<u8>,
    j: Option<u8>,
}

/// `/img?e=EMOJI_ID&s=SIZE` is a custom emoji, as the page names them.
/// `/img?u=ADDRESS&s=SIZE` (square) or `/img?u=ADDRESS&w=W&h=H[&full=1]` (a
/// message's picture): fetched from Discord's CDN here, never by the page,
/// and kept in memory. Any other address is refused before anything is
/// fetched, so this is no open proxy.
async fn img<B: Backend>(State(state): State<Shared<B>>, Query(asked): Query<Picture>) -> Response {
    if let Some(id) = &asked.k {
        return sticker_picture(&state, id, &asked).await;
    }
    let ask = match (asked.w, asked.h) {
        (Some(w), Some(h)) => images::Ask::Fit {
            w,
            h,
            full: asked.full == Some(1),
        },
        (None, None) => images::Ask::Square(asked.s.unwrap_or(64)),
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    let test = yapfast_discord::client::test_server();
    let from = match (&asked.u, &asked.e) {
        (Some(address), None) => address.clone(),
        (None, Some(id)) if snowflake(id) => format!(
            "{}/emojis/{id}.webp",
            test.map_or("https://cdn.discordapp.com", |test| test
                .trim_end_matches('/'))
        ),
        _ => return StatusCode::BAD_REQUEST.into_response(),
    };
    let Some(mut url) = images::address(&from, ask, test) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if asked.e.is_some() && asked.a == Some(1) {
        url.push_str("&animated=true");
    }
    let picture = match state.pictures.get(&url) {
        Some(picture) => picture,
        None => {
            let Ok(data) = state.backend.picture(&url, ask.limit()).await else {
                return not_found();
            };
            // What the bytes are, not what the server said they are.
            let Some(kind) = images::kind(&data) else {
                return not_found();
            };
            if data.len() > ask.limit() {
                return not_found();
            }
            let picture = images::Picture {
                kind,
                data: data.into(),
            };
            state.pictures.put(url, picture.clone());
            picture
        }
    };
    picture_response(&picture)
}

fn picture_response(picture: &images::Picture) -> Response {
    let mut response = Response::new(Body::from(picture.data.to_vec()));
    let headers = response.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(picture.kind));
    // Discord's addresses name a picture by its hash: it never changes.
    headers.insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, max-age=604800, immutable"),
    );
    response
}

/// `/img?k=ID&f=FORMAT&s=SIZE[&a=1]`: a sticker as a small WebP (a still PNG
/// for a Lottie one), or with `j=1` a Lottie sticker's animation file.
async fn sticker_picture<B: Backend>(state: &Shared<B>, id: &str, asked: &Picture) -> Response {
    let json = asked.j == Some(1);
    let Some(url) = images::sticker_address(
        id,
        asked.f.unwrap_or(1),
        asked.s.unwrap_or(0),
        asked.a == Some(1),
        json,
        yapfast_discord::client::test_server(),
    ) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if let Some(picture) = state.pictures.get(&url) {
        return picture_response(&picture);
    }
    let limit = if json {
        512 * 1024
    } else {
        images::LIMIT_SMALL
    };
    let Ok(data) = state.backend.picture(&url, limit).await else {
        return not_found();
    };
    if data.len() > limit {
        return not_found();
    }
    let kind = if json {
        // The animation is text: only an object, which the player parses.
        if data.first() != Some(&b'{') || serde_json::from_slice::<Value>(&data).is_err() {
            return not_found();
        }
        "application/json"
    } else if let Some(kind) = images::kind(&data) {
        kind
    } else {
        return not_found();
    };
    let picture = images::Picture {
        kind,
        data: data.into(),
    };
    state.pictures.put(url, picture.clone());
    picture_response(&picture)
}

#[derive(Deserialize)]
struct Whose {
    guild: Option<String>,
}

/// A profile card: what Yapfast's profile popout shows, in a server's terms
/// when `guild` names one of this account's servers.
async fn api_profile<B: Backend>(
    State(state): State<Shared<B>>,
    Path(user): Path<String>,
    Query(whose): Query<Whose>,
) -> Result<Json<people::CardOut>, ApiError> {
    let guild = whose.guild.unwrap_or_else(|| PRIVATE.to_owned());
    let snapshot = state.backend.snap();
    if !snowflake(&user) || (guild != PRIVATE && people::server(&snapshot, &guild).is_none()) {
        return Err(ApiError::new(StatusCode::NOT_FOUND, "no such person"));
    }
    let profile = state
        .backend
        .profile(&guild, &user)
        .await
        .map_err(|error| upstream(&error))?;
    Ok(Json(people::card(&state.backend.snap(), &guild, &profile)))
}

async fn api_lists<B: Backend>(State(state): State<Shared<B>>) -> Json<lists::Lists> {
    #[cfg_attr(not(feature = "calls"), allow(unused_mut))]
    let mut lists = lists::lists(&state.backend.snap());
    // A call going on: the page loads its part at once, to take its sound.
    #[cfg(feature = "calls")]
    if let Some(calls) = &state.calls {
        lists.dmcall = true;
        let call = calls.state();
        if call.phase != crate::calls::Phase::Idle {
            lists.call = Some(json!({ "guild": call.guild, "channel": call.channel }));
        }
    }
    Json(lists)
}

/// The call's script, style and worklet, loaded when a call is joined.
#[cfg(feature = "calls")]
async fn calls_file(Path(name): Path<String>, headers: HeaderMap) -> Response {
    page::serve_asset(
        &[&page::CALLS_JS, &page::CALLS_CSS, &page::WORKLET_JS],
        &name,
        &headers,
    )
}

/// The call's socket: control as JSON, sound as binary frames; see
/// [`crate::calls`]. A 404 when this server joins no calls.
#[cfg(feature = "calls")]
async fn calls_socket<B: Backend>(
    State(state): State<Shared<B>>,
    upgrade: WebSocketUpgrade,
) -> Response {
    match state.calls.clone() {
        Some(calls) => upgrade
            .max_message_size(64 * 1024)
            .on_upgrade(move |socket| crate::calls::socket(calls, socket)),
        None => not_found(),
    }
}

async fn api_channels<B: Backend>(
    State(state): State<Shared<B>>,
    Path(id): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let snapshot = state.backend.snap();
    let channels = lists::channels(&snapshot, &id)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such server"))?;
    let tier = people::server(&snapshot, &id).map(|server| server.premium_tier);
    Ok(Json(json!({
        "channels": channels,
        "upload_limit": lists::upload_limit(&snapshot, tier),
    })))
}

fn snowflake(text: &str) -> bool {
    !text.is_empty() && text.len() <= 20 && text.bytes().all(|byte| byte.is_ascii_digit())
}

#[derive(Deserialize)]
struct History {
    before: Option<String>,
}

async fn api_history<B: Backend>(
    State(state): State<Shared<B>>,
    Path(channel): Path<String>,
    Query(history): Query<History>,
) -> Result<Json<Value>, ApiError> {
    if history
        .before
        .as_deref()
        .is_some_and(|before| !snowflake(before))
    {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "before is not a message id",
        ));
    }
    let place = lists::locate(&state.backend.snap(), &channel)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such channel"))?;
    history_of(&state, &place, &channel, history.before.as_deref())
        .await
        .map(Json)
        .map_err(|error| upstream(&error))
}

/// A page of a channel's messages, as the page takes them.
async fn history_of<B: Backend>(
    state: &Shared<B>,
    place: &lists::Place,
    channel: &str,
    before: Option<&str>,
) -> anyhow::Result<Value> {
    let page = state.backend.page(&place.guild, channel, before).await?;
    let snapshot = state.backend.snap();
    let messages: Vec<_> = page
        .messages
        .iter()
        .filter(|message| render::visible(message))
        .map(|message| render::message(&snapshot, &place.guild, message))
        .collect();
    Ok(json!({ "messages": messages, "more": page.full }))
}

#[derive(Deserialize)]
struct Send {
    content: String,
    reply_to: Option<String>,
}

async fn api_send<B: Backend>(
    State(state): State<Shared<B>>,
    Path(channel): Path<String>,
    Json(body): Json<Send>,
) -> Result<Json<render::MessageOut>, ApiError> {
    let snapshot = state.backend.snap();
    let place = lists::locate(&snapshot, &channel)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such channel"))?;
    if !place.can_send {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "this channel is read only",
        ));
    }
    let content = body.content.trim();
    if content.is_empty() {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "nothing to send"));
    }
    check_length(&snapshot, content)?;
    if body.reply_to.as_deref().is_some_and(|id| !snowflake(id)) {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "reply_to is not a message id",
        ));
    }
    let sent = state
        .backend
        .post(
            &place.guild,
            &channel,
            content,
            body.reply_to.as_deref(),
            Vec::new(),
        )
        .await
        .map_err(|error| upstream(&error))?;
    Ok(Json(render::message(
        &state.backend.snap(),
        &place.guild,
        &sent,
    )))
}

async fn api_read<B: Backend>(
    State(state): State<Shared<B>>,
    Path(channel): Path<String>,
) -> Result<StatusCode, ApiError> {
    let place = lists::locate(&state.backend.snap(), &channel)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such channel"))?;
    state.backend.read(&place.guild, &channel);
    Ok(StatusCode::NO_CONTENT)
}

/// A message holds at most 4000 characters with Nitro, else 2000.
fn check_length(
    snapshot: &yapfast_discord::service::Snapshot,
    content: &str,
) -> Result<(), ApiError> {
    let premium = snapshot
        .account
        .as_ref()
        .map_or(0, |account| account.premium_type);
    let limit = yapfast_discord::api::message_limit(premium);
    if content.chars().count() > limit {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            &format!("a message holds at most {limit} characters"),
        ));
    }
    Ok(())
}

/// The channel and message ids of a request, which must look like ids, and
/// the channel's place, if this account may see it.
fn target<B: Backend>(
    state: &Shared<B>,
    channel: &str,
    message: &str,
) -> Result<lists::Place, ApiError> {
    if !snowflake(message) {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "not a message id"));
    }
    lists::locate(&state.backend.snap(), channel)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such channel"))
}

/// An emoji as Discord's API names it: a Unicode emoji (no letters of ours,
/// but digits, `#` and `*` may start a keycap), or a custom one as `name:id`.
fn emoji_ok(emoji: &str) -> bool {
    if let Some((name, id)) = emoji.split_once(':') {
        return (2..=32).contains(&name.len())
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
            && snowflake(id);
    }
    emoji.len() <= 64
        && !emoji.is_ascii()
        && emoji
            .chars()
            .all(|c| !c.is_ascii() || matches!(c, '0'..='9' | '#' | '*'))
}

async fn react<B: Backend>(
    state: Shared<B>,
    channel: String,
    message: String,
    emoji: String,
    add: bool,
) -> Result<StatusCode, ApiError> {
    let place = target(&state, &channel, &message)?;
    if !emoji_ok(&emoji) {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "not an emoji"));
    }
    if place.reacts == lists::Reacts::None {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "you cannot react in this channel",
        ));
    }
    state
        .backend
        .react(&channel, &message, &emoji, add)
        .await
        .map_err(|error| upstream(&error))?;
    Ok(StatusCode::NO_CONTENT)
}

/// `PUT .../messages/ID/reactions/EMOJI`: this account reacts.
async fn api_react<B: Backend>(
    State(state): State<Shared<B>>,
    Path((channel, message, emoji)): Path<(String, String, String)>,
) -> Result<StatusCode, ApiError> {
    react(state, channel, message, emoji, true).await
}

/// `DELETE .../messages/ID/reactions/EMOJI`: this account takes it back.
async fn api_unreact<B: Backend>(
    State(state): State<Shared<B>>,
    Path((channel, message, emoji)): Path<(String, String, String)>,
) -> Result<StatusCode, ApiError> {
    react(state, channel, message, emoji, false).await
}

#[derive(Deserialize)]
struct Edit {
    content: String,
}

/// `PATCH .../messages/ID`: changes one of this account's messages; Discord
/// refuses another person's.
async fn api_edit<B: Backend>(
    State(state): State<Shared<B>>,
    Path((channel, message)): Path<(String, String)>,
    Json(body): Json<Edit>,
) -> Result<Json<render::MessageOut>, ApiError> {
    let place = target(&state, &channel, &message)?;
    let content = body.content.trim();
    check_length(&state.backend.snap(), content)?;
    let edited = state
        .backend
        .edit(&channel, &message, content)
        .await
        .map_err(|error| upstream(&error))?;
    Ok(Json(render::message(
        &state.backend.snap(),
        &place.guild,
        &edited,
    )))
}

/// `DELETE .../messages/ID`.
async fn api_delete<B: Backend>(
    State(state): State<Shared<B>>,
    Path((channel, message)): Path<(String, String)>,
) -> Result<StatusCode, ApiError> {
    target(&state, &channel, &message)?;
    state
        .backend
        .delete(&channel, &message)
        .await
        .map_err(|error| upstream(&error))?;
    Ok(StatusCode::NO_CONTENT)
}

/// `POST .../typing`: shows this account is typing. Asked again within
/// [`TYPING_EVERY`] it is answered and not passed on.
async fn api_typing<B: Backend>(
    State(state): State<Shared<B>>,
    Path(channel): Path<String>,
) -> Result<StatusCode, ApiError> {
    let place = lists::locate(&state.backend.snap(), &channel)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such channel"))?;
    if !place.can_send {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "this channel is read only",
        ));
    }
    {
        let now = Instant::now();
        let mut typed = state.typed.lock().unwrap_or_else(|e| e.into_inner());
        typed.retain(|_, at| now.duration_since(*at) < TYPING_EVERY);
        if typed.contains_key(&channel) {
            return Ok(StatusCode::NO_CONTENT);
        }
        typed.insert(channel.clone(), now);
    }
    state
        .backend
        .typing(&channel)
        .await
        .map_err(|error| upstream(&error))?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct Head {
    #[serde(default)]
    content: String,
    reply_to: Option<String>,
    files: Vec<FileHead>,
}

#[derive(Deserialize)]
struct FileHead {
    name: String,
    size: u64,
}

/// A file name as Discord takes it: no path, no control characters.
fn file_name(name: &str) -> String {
    let name: String = name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or_default()
        .chars()
        .filter(|c| !c.is_control())
        .collect();
    let name = name.trim();
    if name.is_empty() || name.len() > 255 {
        "file".to_owned()
    } else {
        name.to_owned()
    }
}

fn megabytes(bytes: u64) -> String {
    format!("{:.2} MB", bytes as f64 / 1_048_576.0)
}

/// `POST .../files`: a message with files. The body is a 4-byte length, that
/// many bytes of JSON (`content`, `reply_to`, and each file's `name` and
/// `size`), then the files' bytes one after the other. The page checks the
/// same limits first, in Discord's words; these are the backstop.
async fn api_files<B: Backend>(
    State(state): State<Shared<B>>,
    Path(channel): Path<String>,
    body: Bytes,
) -> Result<Json<render::MessageOut>, ApiError> {
    let bad = |text: &str| ApiError::new(StatusCode::BAD_REQUEST, text);
    let snapshot = state.backend.snap();
    let place = lists::locate(&snapshot, &channel)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such channel"))?;
    if !place.can_send {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "this channel is read only",
        ));
    }
    if !place.attach {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "you cannot attach files in this channel",
        ));
    }
    let length = body
        .get(..4)
        .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
        .map(|bytes| u32::from_be_bytes(bytes) as usize)
        .filter(|length| *length <= HEAD_MAX && body.len() >= 4 + length)
        .ok_or_else(|| bad("not a message with files"))?;
    let head: Head = serde_json::from_slice(&body[4..4 + length])
        .map_err(|_| bad("not a message with files"))?;
    if head.files.is_empty() {
        return Err(bad("no files"));
    }
    if head.files.len() > MAX_FILES {
        return Err(bad(&format!(
            "Too many uploads! You can only upload {MAX_FILES} files at a time!"
        )));
    }
    if let Some(big) = head
        .files
        .iter()
        .find(|file| file.size > place.upload_limit)
    {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            &format!(
                "{} is over the limit: max file size is {} please.",
                file_name(&big.name),
                megabytes(place.upload_limit)
            ),
        ));
    }
    let total: u64 = head.files.iter().map(|file| file.size).sum();
    if total > UPLOAD_TOTAL {
        return Err(ApiError::new(
            StatusCode::PAYLOAD_TOO_LARGE,
            &format!(
                "yaplite sends at most {} of files with one message",
                megabytes(UPLOAD_TOTAL)
            ),
        ));
    }
    let data = &body[4 + length..];
    if data.len() as u64 != total {
        return Err(bad("the files are not as long as they say"));
    }
    let content = head.content.trim();
    check_length(&snapshot, content)?;
    if head.reply_to.as_deref().is_some_and(|id| !snowflake(id)) {
        return Err(bad("reply_to is not a message id"));
    }
    let mut files = Vec::with_capacity(head.files.len());
    let mut rest = data;
    for file in &head.files {
        let (this, after) = rest.split_at(file.size as usize);
        files.push((file_name(&file.name), this.to_vec()));
        rest = after;
    }
    let sent = state
        .backend
        .post(
            &place.guild,
            &channel,
            content,
            head.reply_to.as_deref(),
            files,
        )
        .await
        .map_err(|error| upstream(&error))?;
    Ok(Json(render::message(
        &state.backend.snap(),
        &place.guild,
        &sent,
    )))
}

#[derive(Deserialize)]
struct Find {
    q: String,
}

#[derive(serde::Serialize)]
struct Person {
    id: String,
    name: String,
    avatar: String,
    color: Option<u32>,
}

/// `GET .../members?q=NAME`: server members whose names start with `q`, as
/// Discord's own search finds them, for `@` to offer.
async fn api_members<B: Backend>(
    State(state): State<Shared<B>>,
    Path(channel): Path<String>,
    Query(find): Query<Find>,
) -> Result<Json<Vec<Person>>, ApiError> {
    let snapshot = state.backend.snap();
    let place = lists::locate(&snapshot, &channel)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such channel"))?;
    let query = find.q.trim();
    if query.is_empty() || query.chars().count() > 32 {
        return Err(ApiError::new(
            StatusCode::BAD_REQUEST,
            "no name to look for",
        ));
    }
    if place.guild == PRIVATE {
        return Ok(Json(Vec::new()));
    }
    let ids = state
        .backend
        .find_members(&place.guild, query)
        .await
        .map_err(|error| upstream(&error))?;
    let snapshot = state.backend.snap();
    let names = snapshot.names.read();
    let found = ids
        .into_iter()
        .map(|id| Person {
            name: names
                .name(&place.guild, &id)
                .unwrap_or("Discord user")
                .to_owned(),
            avatar: names.avatar(Some(&place.guild), &id),
            color: people::name_color(&snapshot, &place.guild, &id),
            id,
        })
        .collect();
    Ok(Json(found))
}

/// `GET .../mentions`: the roles and @everyone a message here may mention,
/// as Discord's client offers them: every role and @everyone with Mention
/// Everyone, else the roles anyone may mention.
async fn api_mentions<B: Backend>(
    State(state): State<Shared<B>>,
    Path(channel): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let snapshot = state.backend.snap();
    let place = lists::locate(&snapshot, &channel)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such channel"))?;
    let roles: Vec<Value> = people::server(&snapshot, &place.guild)
        .map(|server| server.mentionable(place.everyone))
        .unwrap_or_default()
        .into_iter()
        .map(|(id, name, color)| json!({"id": id, "name": name, "color": color}))
        .collect();
    Ok(Json(json!({ "everyone": place.everyone, "roles": roles })))
}

/// `GET .../emojis`: the custom emoji this account may use in the channel:
/// the server's own, and with Nitro every server's. Each is `[id, name,
/// animated]`.
async fn api_emojis<B: Backend>(
    State(state): State<Shared<B>>,
    Path(channel): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let snapshot = state.backend.snap();
    let place = lists::locate(&snapshot, &channel)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such channel"))?;
    let everywhere = snapshot
        .account
        .as_ref()
        .is_some_and(|account| account.premium_type != 0);
    let mut sets = Vec::new();
    // This server's first.
    let here = snapshot
        .servers
        .iter()
        .filter(|server| server.server.id == place.guild);
    let others = snapshot
        .servers
        .iter()
        .filter(|server| everywhere && server.server.id != place.guild);
    for server in here.chain(others) {
        let emojis: Vec<Value> = server
            .server
            .emojis
            .iter()
            .filter(|emoji| emoji.available)
            .map(|emoji| json!([emoji.id, emoji.name, u8::from(emoji.animated)]))
            .collect();
        if !emojis.is_empty() {
            sets.push(json!({"name": server.server.name, "emojis": emojis}));
        }
    }
    Ok(Json(json!({ "sets": sets })))
}

/// `GET .../stickers`: what the sticker picker lists for the channel: the
/// server's own stickers (every server's with Nitro), then Discord's default
/// packs. Each set is `{name, stickers: [[id, name, format, tags]]}`; the
/// page asks only when the picker opens.
async fn api_stickers<B: Backend>(
    State(state): State<Shared<B>>,
    Path(channel): Path<String>,
) -> Result<Json<Value>, ApiError> {
    let snapshot = state.backend.snap();
    let place = lists::locate(&snapshot, &channel)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such channel"))?;
    let everywhere = snapshot
        .account
        .as_ref()
        .is_some_and(|account| account.premium_type != 0);
    let set = |name: &str, stickers: &[yapfast_discord::stickers::Sticker]| {
        let list: Vec<Value> = stickers
            .iter()
            .filter(|sticker| !sticker.unavailable)
            .map(|sticker| json!([sticker.id, sticker.name, sticker.format, sticker.tags]))
            .collect();
        (!list.is_empty()).then(|| json!({"name": name, "stickers": list}))
    };
    let mut sets = Vec::new();
    let here = snapshot
        .servers
        .iter()
        .filter(|server| server.server.id == place.guild);
    let others = snapshot
        .servers
        .iter()
        .filter(|server| everywhere && server.server.id != place.guild);
    for server in here.chain(others) {
        sets.extend(set(&server.server.name, &server.server.stickers));
    }
    match state.backend.sticker_packs().await {
        Ok(packs) => {
            for pack in &packs {
                sets.extend(set(&pack.name, &pack.stickers));
            }
        }
        Err(error) => tracing::warn!(%error, "Discord's sticker packs did not come"),
    }
    Ok(Json(json!({ "sets": sets })))
}

#[derive(Deserialize)]
struct Sticking {
    sticker: String,
    reply_to: Option<String>,
}

/// `POST .../sticker`: sends a sticker, as the picker does. The message
/// comes back over the socket, like any other.
async fn api_sticker<B: Backend>(
    State(state): State<Shared<B>>,
    Path(channel): Path<String>,
    Json(body): Json<Sticking>,
) -> Result<StatusCode, ApiError> {
    let place = lists::locate(&state.backend.snap(), &channel)
        .ok_or_else(|| ApiError::new(StatusCode::NOT_FOUND, "no such channel"))?;
    if !place.can_send {
        return Err(ApiError::new(
            StatusCode::FORBIDDEN,
            "this channel is read only",
        ));
    }
    if !snowflake(&body.sticker) || body.reply_to.as_deref().is_some_and(|id| !snowflake(id)) {
        return Err(ApiError::new(StatusCode::BAD_REQUEST, "not a sticker"));
    }
    state
        .backend
        .send_sticker(
            &place.guild,
            &channel,
            &body.sticker,
            body.reply_to.as_deref(),
        )
        .await
        .map_err(|error| upstream(&error))?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct SocketAsk {
    /// The page can unzip: events over [`ZIP_OVER`] bytes come gzipped.
    z: Option<u8>,
}

async fn socket<B: Backend>(
    State(state): State<Shared<B>>,
    Query(ask): Query<SocketAsk>,
    upgrade: WebSocketUpgrade,
) -> Response {
    let zip = ask.z == Some(1);
    upgrade.on_upgrade(move |socket| client(state, socket, zip))
}

/// Events at least this long go gzipped to a page that asked for it, as a
/// binary frame; shorter ones gain too little to be worth it.
pub const ZIP_OVER: usize = 512;

/// How often the socket is pinged, so a tunnel never sees it idle.
const PING: Duration = Duration::from_secs(25);
/// How long a change of the account waits for more before the page hears.
const SETTLE: Duration = Duration::from_millis(250);

/// One page's socket. The server sends `hello`, `lists` (the lists changed:
/// fetch them again), `create`, `update` and `delete` for the channel the
/// page says it has open, and `resync` when events were missed. The page
/// sends `{"op":"view","channel":ID}` or the same with `null`.
async fn client<B: Backend>(state: Shared<B>, socket: ws::WebSocket, zip: bool) {
    let (mut out, mut incoming) = socket.split();
    let mut events = state.backend.events();
    let mut changes = state.backend.watch();
    let snapshot = state.backend.snap();
    let mut shown = (lists::digest(&snapshot), lists::status(&snapshot));
    let mut dirty = false;
    let mut viewing: Option<String> = None;
    let mut members_sent = String::new();
    let first = tokio::time::Instant::now();
    let mut ping = tokio::time::interval_at(first + PING, PING);
    let mut settle = tokio::time::interval_at(first + SETTLE, SETTLE);
    let hello = json!({ "t": "hello", "status": shown.1 });
    if send(&mut out, &hello, zip).await.is_err() {
        return;
    }
    loop {
        let event = tokio::select! {
            frame = incoming.next() => match frame {
                Some(Ok(ws::Message::Text(text))) => {
                    let before = viewing.clone();
                    view(&state, &text, &mut viewing);
                    if viewing != before {
                        members_sent.clear();
                    }
                    continue;
                }
                Some(Ok(ws::Message::Close(_)) | Err(_)) | None => break,
                Some(Ok(_)) => continue,
            },
            event = events.recv() => match event {
                Ok(Live::Created(message)) => about(&state, &viewing, &message, "create"),
                Ok(Live::Updated(message)) => about(&state, &viewing, &message, "update"),
                Ok(Live::Deleted { channel, id }) => {
                    (viewing.as_deref() == Some(channel.as_str()))
                        .then(|| json!({ "t": "delete", "channel": channel, "id": id }))
                }
                Ok(Live::Reaction { channel, message, key, emoji, me, added }) => {
                    (viewing.as_deref() == Some(channel.as_str())).then(|| json!({
                        "t": "react", "channel": channel, "message": message,
                        "key": key, "api": emoji, "me": me, "added": added,
                    }))
                }
                Ok(Live::ReactionsCleared { channel, message, key }) => {
                    (viewing.as_deref() == Some(channel.as_str())).then(|| json!({
                        "t": "reactclear", "channel": channel, "message": message, "key": key,
                    }))
                }
                Ok(Live::Typing { channel, user, name, .. }) => {
                    (viewing.as_deref() == Some(channel.as_str())).then(|| json!({
                        "t": "typing", "channel": channel, "user": user, "name": name,
                    }))
                }
                Ok(Live::Members { channel, members }) => {
                    let out = people::members(&members);
                    let text = serde_json::to_string(&out).unwrap_or_default();
                    // Presence churns: say it only when the list reads differently.
                    let new = viewing.as_deref() == Some(channel.as_str()) && text != members_sent;
                    if new {
                        members_sent = text;
                    }
                    new.then(|| json!({ "t": "members", "channel": channel, "members": out }))
                }
                Ok(_) => None,
                Err(RecvError::Lagged(_)) => Some(json!({ "t": "resync" })),
                Err(RecvError::Closed) => break,
            },
            changed = changes.changed() => {
                if changed.is_err() {
                    break;
                }
                dirty = true;
                continue;
            }
            _ = settle.tick() => {
                if !std::mem::take(&mut dirty) {
                    continue;
                }
                let snapshot = state.backend.snap();
                let now = (lists::digest(&snapshot), lists::status(&snapshot));
                if now == shown {
                    continue;
                }
                shown = now;
                Some(json!({ "t": "lists", "status": now.1 }))
            }
            _ = ping.tick() => {
                if out.send(ws::Message::Ping(Vec::new().into())).await.is_err() {
                    break;
                }
                continue;
            }
        };
        if let Some(event) = event
            && send(&mut out, &event, zip).await.is_err()
        {
            break;
        }
    }
}

async fn send<S>(out: &mut S, event: &Value, zip: bool) -> Result<(), S::Error>
where
    S: futures_util::Sink<ws::Message> + Unpin,
{
    out.send(frame(event, zip)).await
}

/// An event as a socket frame: text, or gzipped JSON in a binary frame.
pub fn frame(event: &Value, zip: bool) -> ws::Message {
    let text = event.to_string();
    if zip && text.len() >= ZIP_OVER {
        use std::io::Write as _;
        let mut encoder = flate2::write::GzEncoder::new(
            Vec::with_capacity(text.len() / 3),
            flate2::Compression::new(6),
        );
        if encoder.write_all(text.as_bytes()).is_ok()
            && let Ok(zipped) = encoder.finish()
        {
            return ws::Message::Binary(zipped.into());
        }
    }
    ws::Message::Text(text.into())
}

/// The page opened a channel, or none.
fn view<B: Backend>(state: &Shared<B>, text: &str, viewing: &mut Option<String>) {
    #[derive(Deserialize)]
    struct Op {
        op: String,
        channel: Option<String>,
    }
    let Ok(op) = serde_json::from_str::<Op>(text) else {
        return;
    };
    if op.op != "view" {
        return;
    }
    let Some(channel) = op.channel else {
        *viewing = None;
        return;
    };
    if let Some(place) = lists::locate(&state.backend.snap(), &channel) {
        state.backend.focus(&place.guild, &channel);
        *viewing = Some(channel);
    }
}

/// A message event for the open channel, as the page gets it.
fn about<B: Backend>(
    state: &Shared<B>,
    viewing: &Option<String>,
    message: &yapfast_discord::message::Message,
    kind: &str,
) -> Option<Value> {
    if viewing.as_deref() != Some(message.channel_id.as_str()) || !render::visible(message) {
        return None;
    }
    let snapshot = state.backend.snap();
    let place = lists::locate(&snapshot, &message.channel_id)?;
    let out = render::message(&snapshot, &place.guild, message);
    Some(json!({ "t": kind, "message": out }))
}

#[cfg(test)]
mod tests {
    use axum::{
        body::to_bytes,
        http::{Request, header},
    };
    use futures_util::{SinkExt, StreamExt};
    use tokio_tungstenite::{connect_async, tungstenite};
    use tower::ServiceExt;

    use super::*;
    use crate::testkit::{FakeBackend, message, sample};

    const SECRET: &str = "0123456789abcdef0123456789abcdef0123456789abcdef";

    fn setup() -> (Router, FakeBackend, String) {
        let backend = FakeBackend::new(sample());
        let auth = Auth::new(SECRET, vec![]).unwrap();
        let cookie = auth.set_cookie(false).split(';').next().unwrap().to_owned();
        (router(backend.clone(), auth), backend, cookie)
    }

    fn get(path: &str, cookie: Option<&str>) -> Request<Body> {
        let mut request = Request::get(path);
        if let Some(cookie) = cookie {
            request = request.header(header::COOKIE, cookie);
        }
        request.body(Body::empty()).unwrap()
    }

    fn post(path: &str, cookie: &str, origin: Option<&str>, body: Value) -> Request<Body> {
        let mut request = Request::post(path)
            .header(header::COOKIE, cookie)
            .header(header::HOST, "yaplite.test")
            .header(header::CONTENT_TYPE, "application/json");
        if let Some(origin) = origin {
            request = request.header(header::ORIGIN, origin);
        }
        request.body(Body::from(body.to_string())).unwrap()
    }

    async fn run(app: &Router, request: Request<Body>) -> (StatusCode, HeaderMap, Vec<u8>) {
        let response = app.clone().oneshot(request).await.unwrap();
        let (parts, body) = response.into_parts();
        let bytes = to_bytes(body, 1 << 20).await.unwrap().to_vec();
        (parts.status, parts.headers, bytes)
    }

    async fn json_of(app: &Router, request: Request<Body>) -> (StatusCode, Value) {
        let (status, _, body) = run(app, request).await;
        (status, serde_json::from_slice(&body).unwrap_or(Value::Null))
    }

    #[tokio::test]
    async fn without_the_cookie_everything_is_a_bare_404() {
        let (app, ..) = setup();
        for path in [
            "/",
            "/api/lists",
            "/favicon.svg",
            "/img?u=x",
            "/api/profile/7",
            "/api/guilds/1/channels",
            "/api/channels/12/messages",
            "/ws",
            "/nothing-here",
            "/login/",
            "/index.html",
        ] {
            let (status, _, body) = run(&app, get(path, None)).await;
            assert_eq!((path, status), (path, StatusCode::NOT_FOUND));
            assert!(body.is_empty(), "{path} gives nothing away");
        }
        // The wrong method on a real path looks the same as no path at all.
        let (status, _, body) = run(&app, post("/api/lists", "yaplite=x", None, json!({}))).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(body.is_empty());
        let wrong = Request::delete("/api/channels/12/messages")
            .body(Body::empty())
            .unwrap();
        assert_eq!(run(&app, wrong).await.0, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn a_wrong_cookie_is_the_same_as_none() {
        let (app, ..) = setup();
        for cookie in ["yaplite=nope", &format!("yaplite={SECRET}"), "other=1"] {
            let (status, _, body) = run(&app, get("/api/lists", Some(cookie))).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{cookie}");
            assert!(body.is_empty());
        }
    }

    #[tokio::test]
    async fn login_trades_the_key_for_a_cookie() {
        let (app, _, cookie) = setup();
        for bad in [
            "/login",
            "/login?key=",
            "/login?key=wrong",
            &format!("/login?key={SECRET}x"),
            &format!("/login?other={SECRET}"),
        ] {
            let (status, headers, body) = run(&app, get(bad, None)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{bad}");
            assert!(body.is_empty() && !headers.contains_key(header::SET_COOKIE));
        }
        let (status, headers, page) = run(&app, get(&format!("/login?key={SECRET}"), None)).await;
        let page = String::from_utf8(page).unwrap();
        assert!(page.contains("http-equiv=refresh") && page.contains("href=\"/\""));
        assert!(!page.contains(SECRET), "the page never repeats the key");
        assert_eq!(status, StatusCode::OK);
        assert!(!headers.contains_key(header::LOCATION), "no redirect chain");
        let set = headers[header::SET_COOKIE].to_str().unwrap();
        assert!(set.starts_with(&cookie), "{set}");
        assert!(
            set.contains("HttpOnly") && set.contains("SameSite=Lax") && !set.contains("Secure")
        );
        assert!(
            !set.contains("Strict"),
            "Strict is not sent after a login link from another site"
        );
        assert!(!set.contains(SECRET), "the cookie never holds the secret");
        // Behind the tunnel the cookie is Secure.
        let mut tunnelled = get(&format!("/login?key={SECRET}"), None);
        tunnelled
            .headers_mut()
            .insert("x-forwarded-proto", HeaderValue::from_static("https"));
        let (_, headers, _) = run(&app, tunnelled).await;
        assert!(
            headers[header::SET_COOKIE]
                .to_str()
                .unwrap()
                .contains("; Secure")
        );
        // Only GET logs in.
        let posted = Request::post(format!("/login?key={SECRET}"))
            .body(Body::empty())
            .unwrap();
        assert_eq!(run(&app, posted).await.0, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn an_old_cookie_name_stays_logged_in_and_is_swapped() {
        let (app, _, cookie) = setup();
        let value = cookie.split_once('=').unwrap().1;
        let old = format!("yaptext={value}");
        let (status, headers, _) = run(&app, get("/api/lists", Some(&old))).await;
        assert_eq!(status, StatusCode::OK);
        let set = headers[header::SET_COOKIE].to_str().unwrap();
        assert!(
            set.starts_with(&cookie),
            "the new name is handed over: {set}"
        );
        // With the new name there is nothing to swap.
        let (status, headers, _) = run(&app, get("/api/lists", Some(&cookie))).await;
        assert_eq!(status, StatusCode::OK);
        assert!(!headers.contains_key(header::SET_COOKIE));
        // An old name with a wrong value is a 404 like any other.
        let (status, ..) = run(&app, get("/api/lists", Some("yaptext=nope"))).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn the_page_is_served_with_a_strict_policy() {
        let (app, _, cookie) = setup();
        let (status, headers, body) = run(&app, get("/", Some(&cookie))).await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            String::from_utf8(body)
                .unwrap()
                .contains("<title>yaplite</title>")
        );
        let csp = headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
        assert!(csp.contains("default-src 'none'") && csp.contains("connect-src 'self'"));
        assert!(!csp.contains("script-src 'unsafe-inline'"));
        assert_eq!(headers[header::CACHE_CONTROL], "private, no-cache");
        assert_eq!(headers["x-content-type-options"], "nosniff");
        // Asked again with its tag, an unchanged page is a bodiless 304.
        let etag = headers[header::ETAG].to_str().unwrap().to_owned();
        let mut again = get("/", Some(&cookie));
        again
            .headers_mut()
            .insert(header::IF_NONE_MATCH, etag.parse().unwrap());
        let (status, _, body) = run(&app, again).await;
        assert_eq!(status, StatusCode::NOT_MODIFIED);
        assert!(body.is_empty());
        // Without the cookie the tag tells nothing either.
        let mut stranger = get("/", None);
        stranger
            .headers_mut()
            .insert(header::IF_NONE_MATCH, etag.parse().unwrap());
        assert_eq!(run(&app, stranger).await.0, StatusCode::NOT_FOUND);
    }

    fn encoded(path: &str, cookie: &str, encoding: &str) -> Request<Body> {
        let mut request = get(path, Some(cookie));
        request
            .headers_mut()
            .insert(header::ACCEPT_ENCODING, encoding.parse().unwrap());
        request
    }

    fn unpack(encoding: Option<&str>, body: &[u8]) -> Vec<u8> {
        use std::io::Read;
        let mut out = Vec::new();
        match encoding {
            Some("br") => {
                brotli::Decompressor::new(body, 4096)
                    .read_to_end(&mut out)
                    .unwrap();
            }
            Some("gzip") => {
                flate2::read::GzDecoder::new(body)
                    .read_to_end(&mut out)
                    .unwrap();
            }
            None => out = body.to_vec(),
            Some(other) => panic!("unexpected encoding {other}"),
        }
        out
    }

    #[tokio::test]
    async fn the_page_and_the_api_are_compressed_for_who_takes_it() {
        let (app, backend, cookie) = setup();
        backend.set_history(
            "12",
            (1..=50)
                .map(|n| {
                    message(
                        n,
                        "12",
                        "Bob",
                        &format!("message number {n} with some words"),
                    )
                })
                .collect(),
        );
        for path in ["/", "/api/channels/12/messages", "/api/lists"] {
            let (_, _, plain) = run(&app, encoded(path, &cookie, "identity")).await;
            for (asked, expected) in [
                ("gzip, deflate, br, zstd", Some("br")),
                ("gzip", Some("gzip")),
                ("identity", None),
            ] {
                let (status, headers, body) = run(&app, encoded(path, &cookie, asked)).await;
                assert_eq!(status, StatusCode::OK, "{path}");
                let got = headers
                    .get(header::CONTENT_ENCODING)
                    .map(|v| v.to_str().unwrap().to_owned());
                assert_eq!(got.as_deref(), expected, "{path} with {asked}");
                assert!(
                    headers[header::VARY]
                        .to_str()
                        .unwrap()
                        .to_ascii_lowercase()
                        .contains("accept-encoding"),
                    "{path}"
                );
                assert_eq!(unpack(expected, &body), plain, "{path} with {asked}");
                if expected.is_some() && plain.len() > 2000 {
                    assert!(
                        body.len() * 3 < plain.len(),
                        "{path}: {} of {}",
                        body.len(),
                        plain.len()
                    );
                }
            }
        }
        // A picture is not compressed again.
        let (_, headers, _) = run(
            &app,
            encoded(
                "/img?u=https%3A%2F%2Fcdn.discordapp.com%2Favatars%2F7%2Fa.png&s=64",
                &cookie,
                "br",
            ),
        )
        .await;
        assert!(!headers.contains_key(header::CONTENT_ENCODING));
    }

    #[test]
    fn long_socket_events_are_gzipped_only_when_asked() {
        use std::io::Read;
        let small = json!({"t": "hello", "status": "online"});
        assert!(matches!(frame(&small, true), ws::Message::Text(_)));
        let big = json!({"t": "members", "members": vec![json!({"name": "somebody", "group": "Online - 40"}); 40]});
        assert!(matches!(frame(&big, false), ws::Message::Text(_)));
        let ws::Message::Binary(zipped) = frame(&big, true) else {
            panic!("a long event is zipped");
        };
        let mut text = String::new();
        flate2::read::GzDecoder::new(&zipped[..])
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, big.to_string());
        assert!(
            zipped.len() * 4 < text.len(),
            "{} of {}",
            zipped.len(),
            text.len()
        );
    }

    #[tokio::test]
    async fn lists_and_channels() {
        let (app, _, cookie) = setup();
        let (status, lists) = json_of(&app, get("/api/lists", Some(&cookie))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(lists["status"], "online");
        assert_eq!(lists["guilds"][0]["name"], "Server");
        assert_eq!(lists["dms"][0]["name"], "Bob");
        let (_, channels) = json_of(&app, get("/api/guilds/1/channels", Some(&cookie))).await;
        let names: Vec<_> = channels["channels"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| c["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["welcome", "rules", "announcements", "general"]);
        let (status, _) = json_of(&app, get("/api/guilds/404/channels", Some(&cookie))).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn history_comes_in_pages_oldest_first() {
        let (app, backend, cookie) = setup();
        backend.set_history(
            "12",
            (1..=120)
                .map(|n| message(n, "12", "Bob", &format!("m{n}")))
                .collect(),
        );
        let (status, page) = json_of(&app, get("/api/channels/12/messages", Some(&cookie))).await;
        assert_eq!(status, StatusCode::OK);
        let texts: Vec<_> = page["messages"]
            .as_array()
            .unwrap()
            .iter()
            .map(|m| m["text"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(texts.len(), 50);
        assert_eq!((texts[0].as_str(), texts[49].as_str()), ("m71", "m120"));
        assert_eq!(page["more"], true);
        let oldest = page["messages"][0]["id"].as_str().unwrap().to_owned();
        let (_, older) = json_of(
            &app,
            get(
                &format!("/api/channels/12/messages?before={oldest}"),
                Some(&cookie),
            ),
        )
        .await;
        assert_eq!(older["messages"][0]["text"], "m21");
        assert_eq!(older["messages"][49]["text"], "m70");
        let first = older["messages"][0]["id"].as_str().unwrap();
        let (_, last) = json_of(
            &app,
            get(
                &format!("/api/channels/12/messages?before={first}"),
                Some(&cookie),
            ),
        )
        .await;
        assert_eq!(last["messages"].as_array().unwrap().len(), 20);
        assert_eq!(last["more"], false);
    }

    #[tokio::test]
    async fn history_refuses_hidden_channels_and_bad_input() {
        let (app, _, cookie) = setup();
        for channel in ["13", "14", "999"] {
            let (status, _) = json_of(
                &app,
                get(&format!("/api/channels/{channel}/messages"), Some(&cookie)),
            )
            .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{channel} is not visible");
        }
        for before in ["abc", "1%2F2", "123456789012345678901"] {
            let (status, _) = json_of(
                &app,
                get(
                    &format!("/api/channels/12/messages?before={before}"),
                    Some(&cookie),
                ),
            )
            .await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{before}");
        }
    }

    #[tokio::test]
    async fn sending_goes_to_discord_as_plain_text() {
        let (app, backend, cookie) = setup();
        let origin = Some("http://yaplite.test");
        let (status, sent) = json_of(
            &app,
            post(
                "/api/channels/12/messages",
                &cookie,
                origin,
                json!({"content": "  hi there  ", "reply_to": "77"}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(sent["text"], "hi there");
        assert_eq!(
            backend.sent(),
            [(
                "1".into(),
                "12".into(),
                "hi there".into(),
                Some("77".into())
            )]
        );
        let (_, dm) = json_of(
            &app,
            post(
                "/api/channels/21/messages",
                &cookie,
                origin,
                json!({"content": "yo"}),
            ),
        )
        .await;
        assert_eq!(dm["text"], "yo");
        assert_eq!(backend.sent()[1].0, "@me");
    }

    #[tokio::test]
    async fn sending_is_checked() {
        let (app, backend, cookie) = setup();
        let origin = Some("http://yaplite.test");
        let send = |channel: &str, body: Value| {
            post(
                &format!("/api/channels/{channel}/messages"),
                &cookie,
                origin,
                body,
            )
        };
        assert_eq!(
            json_of(&app, send("12", json!({"content": "   "}))).await.0,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            json_of(&app, send("12", json!({"content": "x".repeat(2001)})))
                .await
                .0,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            json_of(&app, send("12", json!({"content": "x".repeat(2000)})))
                .await
                .0,
            StatusCode::OK
        );
        assert_eq!(
            json_of(&app, send("12", json!({"content": "x", "reply_to": "no"})))
                .await
                .0,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            json_of(&app, send("16", json!({"content": "x"}))).await.0,
            StatusCode::FORBIDDEN,
            "locked"
        );
        assert_eq!(
            json_of(&app, send("13", json!({"content": "x"}))).await.0,
            StatusCode::NOT_FOUND,
            "hidden"
        );
        assert_eq!(
            json_of(&app, send("12", json!({"nope": 1}))).await.0,
            StatusCode::UNPROCESSABLE_ENTITY
        );
        assert_eq!(backend.sent().len(), 1, "only the valid send went out");
        backend.fail_sends();
        let (status, error) = json_of(&app, send("12", json!({"content": "x"}))).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(error["error"], "Missing Permissions");
    }

    #[tokio::test]
    async fn posts_need_this_sites_own_origin() {
        let (app, backend, cookie) = setup();
        let body = json!({"content": "hi"});
        for origin in [None, Some("https://evil.example"), Some("null")] {
            let (status, _, bytes) = run(
                &app,
                post("/api/channels/12/messages", &cookie, origin, body.clone()),
            )
            .await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{origin:?}");
            assert!(bytes.is_empty());
        }
        assert!(backend.sent().is_empty());
    }

    #[tokio::test]
    async fn reading_marks_the_channel_read() {
        let (app, backend, cookie) = setup();
        let request = |channel: &str| {
            post(
                &format!("/api/channels/{channel}/read"),
                &cookie,
                Some("http://yaplite.test"),
                json!({}),
            )
        };
        assert_eq!(run(&app, request("12")).await.0, StatusCode::NO_CONTENT);
        assert_eq!(run(&app, request("13")).await.0, StatusCode::NOT_FOUND);
        assert_eq!(backend.read_calls(), [("1".into(), "12".into())]);
    }

    /// Serves the app on a free port for the socket tests.
    async fn serve() -> (String, FakeBackend, String) {
        let (app, backend, cookie) = setup();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        (address.to_string(), backend, cookie)
    }

    fn handshake(
        address: &str,
        cookie: Option<&str>,
        origin: Option<&str>,
    ) -> tungstenite::handshake::client::Request {
        use tungstenite::client::IntoClientRequest;
        let mut request = format!("ws://{address}/ws").into_client_request().unwrap();
        if let Some(cookie) = cookie {
            request
                .headers_mut()
                .insert("cookie", cookie.parse().unwrap());
        }
        if let Some(origin) = origin {
            request
                .headers_mut()
                .insert("origin", origin.parse().unwrap());
        }
        request
    }

    type Socket = tokio_tungstenite::WebSocketStream<
        tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>,
    >;

    async fn next(socket: &mut Socket) -> Value {
        loop {
            let frame = tokio::time::timeout(Duration::from_secs(5), socket.next())
                .await
                .expect("an event in time")
                .unwrap()
                .unwrap();
            if let tungstenite::Message::Text(text) = frame {
                return serde_json::from_str(&text).unwrap();
            }
        }
    }

    /// Nothing but pings arrives for `ms` milliseconds.
    async fn silent(socket: &mut Socket, ms: u64) -> bool {
        let end = tokio::time::Instant::now() + Duration::from_millis(ms);
        while let Ok(Some(frame)) = tokio::time::timeout_at(end, socket.next()).await {
            if matches!(frame, Ok(tungstenite::Message::Text(_))) {
                return false;
            }
        }
        true
    }

    #[tokio::test]
    async fn the_socket_needs_the_cookie_and_an_origin_of_its_own_site() {
        let (address, _, cookie) = serve().await;
        let own = format!("http://{address}");
        for (cookie, origin) in [
            (None, Some(own.as_str())),
            (Some(cookie.as_str()), None),
            (Some(cookie.as_str()), Some("https://evil.example")),
            (Some("yaplite=nope"), Some(own.as_str())),
        ] {
            let error = connect_async(handshake(&address, cookie, origin))
                .await
                .unwrap_err();
            assert!(
                matches!(&error, tungstenite::Error::Http(response) if response.status() == 404),
                "{cookie:?} {origin:?}: {error}"
            );
        }
        let (mut socket, _) = connect_async(handshake(&address, Some(&cookie), Some(&own)))
            .await
            .unwrap();
        assert_eq!(next(&mut socket).await["t"], "hello");
    }

    #[tokio::test]
    async fn live_events_reach_only_the_open_channel() {
        let (address, backend, cookie) = serve().await;
        let own = format!("http://{address}");
        let (mut socket, _) = connect_async(handshake(&address, Some(&cookie), Some(&own)))
            .await
            .unwrap();
        assert_eq!(next(&mut socket).await["t"], "hello");
        // Nothing is open yet: nothing arrives.
        backend.emit(Live::Created(message(1, "12", "Bob", "unseen")));
        socket
            .send(tungstenite::Message::text(
                json!({"op": "view", "channel": "12"}).to_string(),
            ))
            .await
            .unwrap();
        // The view is told to Discord, so a big server sends its messages.
        for _ in 0..50 {
            if !backend.focused().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert_eq!(backend.focused(), [("1".into(), "12".into())]);
        backend.emit(Live::Created(message(2, "15", "Bob", "elsewhere")));
        backend.emit(Live::Created(message(3, "12", "Bob", "hello <@7>")));
        let created = next(&mut socket).await;
        assert_eq!(created["t"], "create");
        assert_eq!(created["message"]["text"], "hello @Discord user");
        let mut edited = message(3, "12", "Bob", "hello again");
        edited.edited = true;
        backend.emit(Live::Updated(edited));
        let updated = next(&mut socket).await;
        assert_eq!(
            (updated["t"].as_str(), updated["message"]["text"].as_str()),
            (Some("update"), Some("hello again"))
        );
        assert_eq!(updated["message"]["edited"], true);
        backend.emit(Live::Deleted {
            channel: "15".into(),
            id: "x".into(),
        });
        let mut private = message(4, "12", "Bot", "only you");
        private.ephemeral = true;
        backend.emit(Live::Created(private));
        backend.emit(Live::Deleted {
            channel: "12".into(),
            id: updated["message"]["id"].as_str().unwrap().into(),
        });
        let deleted = next(&mut socket).await;
        assert_eq!(deleted["t"], "delete");
        assert_eq!(deleted["channel"], "12");
    }

    #[tokio::test]
    async fn a_channel_that_cannot_be_seen_cannot_be_opened() {
        let (address, backend, cookie) = serve().await;
        let own = format!("http://{address}");
        let (mut socket, _) = connect_async(handshake(&address, Some(&cookie), Some(&own)))
            .await
            .unwrap();
        next(&mut socket).await;
        socket
            .send(tungstenite::Message::text(
                json!({"op": "view", "channel": "13"}).to_string(),
            ))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        backend.emit(Live::Created(message(1, "13", "Bob", "secret")));
        backend.emit(Live::Deleted {
            channel: "21".into(),
            id: "1".into(),
        });
        assert!(backend.focused().is_empty());
        assert!(
            silent(&mut socket, 300).await,
            "nothing was sent for a hidden channel"
        );
    }

    #[tokio::test]
    async fn the_page_hears_when_the_lists_change() {
        let (address, backend, cookie) = serve().await;
        let own = format!("http://{address}");
        let (mut socket, _) = connect_async(handshake(&address, Some(&cookie), Some(&own)))
            .await
            .unwrap();
        next(&mut socket).await;
        let mut changed = sample();
        changed.conversations = Vec::new();
        backend.change(changed);
        let event = next(&mut socket).await;
        assert_eq!(
            (event["t"].as_str(), event["status"].as_str()),
            (Some("lists"), Some("online"))
        );
        // The same lists again say nothing.
        backend.change(sample());
        backend.change(sample());
        let again = next(&mut socket).await;
        assert_eq!(again["t"], "lists", "the DMs came back");
        assert!(
            silent(&mut socket, 600).await,
            "an unchanged account is not announced"
        );
    }

    #[tokio::test]
    async fn pictures_come_through_the_backend_from_discords_cdn_only() {
        let (app, backend, cookie) = setup();
        let get_img = |url: &str, size: &str| {
            let encoded: String = url
                .bytes()
                .map(|b| match b {
                    b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'.' | b'_' => {
                        (b as char).to_string()
                    }
                    _ => format!("%{b:02X}"),
                })
                .collect();
            get(&format!("/img?u={encoded}&s={size}"), Some(&cookie))
        };
        let cdn = "https://cdn.discordapp.com/avatars/7/a.png?size=128";
        let (status, headers, body) = run(&app, get_img(cdn, "64")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "image/png");
        assert_eq!(
            headers[header::CACHE_CONTROL],
            "private, max-age=604800, immutable"
        );
        assert!(body.starts_with(b"\x89PNG"));
        assert_eq!(
            backend.picture_calls(),
            ["https://cdn.discordapp.com/avatars/7/a.webp?size=64"],
            "asked of the CDN as WebP"
        );
        // The second ask is answered from memory.
        run(&app, get_img(cdn, "64")).await;
        assert_eq!(backend.picture_calls().len(), 1);
        run(&app, get_img(cdn, "128")).await;
        assert_eq!(
            backend.picture_calls().len(),
            2,
            "another size is another picture"
        );
        // Anything else is refused before it is fetched.
        for (url, size) in [
            ("https://evil.example/a.png", "64"),
            ("http://cdn.discordapp.com/a.png", "64"),
            ("https://cdn.discordapp.com.evil.example/a.png", "64"),
            ("http://127.0.0.1:22/a.png", "64"),
            ("file:///etc/passwd", "64"),
            (cdn, "9999"),
        ] {
            let (status, _, body) = run(&app, get_img(url, size)).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{url} {size}");
            assert!(body.is_empty());
        }
        assert_eq!(backend.picture_calls().len(), 2, "none of them was fetched");
        // A message's picture: a WebP of the size asked, from the media proxy.
        let fit = |url: &str, rest: &str| {
            get(
                &format!(
                    "/img?u={}{rest}",
                    url.replace(':', "%3A")
                        .replace('/', "%2F")
                        .replace('?', "%3F")
                        .replace('&', "%26")
                        .replace('=', "%3D")
                ),
                Some(&cookie),
            )
        };
        let attachment =
            "https://cdn.discordapp.com/attachments/1/2/cat.png?ex=1a&is=2b&hm=3c&evil=1";
        assert_eq!(
            run(&app, fit(attachment, "&w=320&h=240")).await.0,
            StatusCode::OK
        );
        assert_eq!(
            backend.picture_calls()[2],
            "https://media.discordapp.net/attachments/1/2/cat.png?ex=1a&is=2b&hm=3c&format=webp&width=320&height=240"
        );
        assert_eq!(
            backend.picture_limits()[2],
            images::LIMIT_SMALL,
            "a preview may be 2 MB at most"
        );
        run(&app, fit(attachment, "&w=1920&h=1080&full=1")).await;
        assert_eq!(backend.picture_limits()[3], images::LIMIT_LARGE);
        for rest in [
            "&w=320",
            "&h=240",
            "&w=4000&h=10",
            "&w=1920&h=1920",
            "&w=0&h=0",
            "&w=320&h=240&s=64x",
        ] {
            assert_eq!(
                run(&app, fit(attachment, rest)).await.0,
                StatusCode::BAD_REQUEST,
                "{rest}"
            );
        }
        assert_eq!(backend.picture_calls().len(), 4);
        // More than the limit is never passed on.
        let (status, _, body) = run(
            &app,
            fit(
                "https://media.discordapp.net/attachments/1/2/huge.png",
                "&w=320&h=240",
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert!(body.is_empty());
        // What is not a picture is not passed on, and a failure is a 404.
        let (status, _, _) = run(&app, get_img("https://cdn.discordapp.com/evil.png", "64")).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        let (status, _, _) = run(
            &app,
            get_img("https://cdn.discordapp.com/missing.png", "64"),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        // And the gate applies.
        let bare = Request::get("/img?u=https%3A%2F%2Fcdn.discordapp.com%2Fa.png")
            .body(Body::empty())
            .unwrap();
        assert_eq!(run(&app, bare).await.0, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn the_page_may_load_pictures_from_itself_only() {
        let (app, _, cookie) = setup();
        let (_, headers, _) = run(&app, get("/", Some(&cookie))).await;
        let csp = headers[header::CONTENT_SECURITY_POLICY].to_str().unwrap();
        assert!(
            csp.contains("img-src 'self' blob:;"),
            "this site's own and the composer's file previews, nothing else: {csp}"
        );
    }

    #[tokio::test]
    async fn a_profile_card_is_fetched_in_the_servers_terms() {
        let (app, backend, cookie) = setup();
        let (status, card) = json_of(&app, get("/api/profile/7?guild=1", Some(&cookie))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            (card["name"].as_str(), card["username"].as_str()),
            (Some("Bobby"), Some("bob"))
        );
        assert_eq!(card["bio"], "hello **there**");
        assert_eq!(card["joined"], 1_600_000_000_000_u64);
        assert_eq!(backend.profile_calls(), [("1".into(), "7".into())]);
        let (status, _) = json_of(&app, get("/api/profile/7", Some(&cookie))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            backend.profile_calls()[1].0,
            "@me",
            "outside a server by default"
        );
        for path in [
            "/api/profile/abc",
            "/api/profile/7?guild=999",
            "/api/profile/7?guild=x%2Fy",
        ] {
            let (status, _) = json_of(&app, get(path, Some(&cookie))).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "{path}");
        }
        assert_eq!(
            backend.profile_calls().len(),
            2,
            "refused before asking Discord"
        );
        let (status, error) = json_of(&app, get("/api/profile/404?guild=1", Some(&cookie))).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(error["error"], "Unknown User");
        let (status, _, _) = run(&app, get("/api/profile/7", None)).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn the_member_list_of_the_open_channel_is_pushed_when_it_changes() {
        use yapfast_discord::member_list::{ListedMember, Presence};
        let member = |name: &str, presence| ListedMember {
            user_id: "7".into(),
            bot: false,
            name: name.into(),
            username: None,
            avatar: "https://cdn.discordapp.com/avatars/7/a.png".into(),
            decoration: None,
            nameplate: None,
            style: None,
            group: "Online - 1".into(),
            group_icon: None,
            role_icon: None,
            tag: None,
            presence,
            color: Some(0xff0000),
            color_end: None,
            activity: None,
            activities: Default::default(),
            roles: Arc::from(Vec::new()),
            timed_out_until: None,
            boosting_since: None,
        };
        let (address, backend, cookie) = serve().await;
        let own = format!("http://{address}");
        let (mut socket, _) = connect_async(handshake(&address, Some(&cookie), Some(&own)))
            .await
            .unwrap();
        next(&mut socket).await;
        let live = |name: &str, channel: &str| Live::Members {
            channel: channel.into(),
            members: vec![member(name, Presence::Online)],
        };
        backend.emit(live("Early", "12"));
        socket
            .send(tungstenite::Message::text(
                json!({"op": "view", "channel": "12"}).to_string(),
            ))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        backend.emit(live("Elsewhere", "15"));
        backend.emit(live("Bob", "12"));
        let event = next(&mut socket).await;
        assert_eq!(event["t"], "members");
        assert_eq!(event["members"][0]["name"], "Bob");
        assert_eq!(event["members"][0]["color"], 0xff0000);
        assert_eq!(event["members"][0]["online"], true);
        backend.emit(live("Bob", "12"));
        backend.emit(live("Bobby", "12"));
        let changed = next(&mut socket).await;
        assert_eq!(
            changed["members"][0]["name"], "Bobby",
            "the unchanged list was not repeated"
        );
        // A page that can unzip gets a long list gzipped, in a binary frame.
        let mut zipped_request = handshake(&address, Some(&cookie), Some(&own));
        *zipped_request.uri_mut() = format!("ws://{address}/ws?z=1").parse().unwrap();
        let (mut zipped, _) = connect_async(zipped_request).await.unwrap();
        assert_eq!(
            next(&mut zipped).await["t"],
            "hello",
            "a short event stays text"
        );
        zipped
            .send(tungstenite::Message::text(
                json!({"op": "view", "channel": "12"}).to_string(),
            ))
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        backend.emit(Live::Members {
            channel: "12".into(),
            members: (0..30)
                .map(|n| member(&format!("Person {n}"), Presence::Online))
                .collect(),
        });
        let frame = loop {
            let frame = tokio::time::timeout(Duration::from_secs(5), zipped.next())
                .await
                .unwrap()
                .unwrap()
                .unwrap();
            if !matches!(frame, tungstenite::Message::Ping(_)) {
                break frame;
            }
        };
        let tungstenite::Message::Binary(bytes) = frame else {
            panic!("the long list was not zipped: {frame:?}");
        };
        let mut text = String::new();
        std::io::Read::read_to_string(&mut flate2::read::GzDecoder::new(&bytes[..]), &mut text)
            .unwrap();
        let event: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(event["t"], "members");
        assert_eq!(event["members"].as_array().unwrap().len(), 30);
        assert!(
            bytes.len() * 3 < text.len(),
            "{} of {}",
            bytes.len(),
            text.len()
        );
    }
    // ---- chat: reactions, editing, typing, uploads, suggestions

    const ORIGIN: &str = "http://yaplite.test";
    const MINE: &str = "1480000000000000001";
    const THEIRS: &str = "1480000000000000002";

    /// A request with a JSON body, of any method.
    fn with(method: &str, path: &str, cookie: &str, body: Value) -> Request<Body> {
        Request::builder()
            .method(method)
            .uri(path)
            .header(header::COOKIE, cookie)
            .header(header::ORIGIN, ORIGIN)
            .header(header::HOST, "yaplite.test")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(body.to_string()))
            .unwrap()
    }

    fn bare(method: &str, path: &str, cookie: &str) -> Request<Body> {
        Request::builder()
            .method(method)
            .uri(path)
            .header(header::COOKIE, cookie)
            .header(header::ORIGIN, ORIGIN)
            .header(header::HOST, "yaplite.test")
            .body(Body::empty())
            .unwrap()
    }

    fn app_with(snapshot: yapfast_discord::service::Snapshot) -> (Router, FakeBackend, String) {
        let backend = FakeBackend::new(snapshot);
        let auth = Auth::new(SECRET, vec![]).unwrap();
        let cookie = auth.set_cookie(false).split(';').next().unwrap().to_owned();
        (router(backend.clone(), auth), backend, cookie)
    }

    /// Two messages in #general: this account's and Bob's.
    fn history(backend: &FakeBackend) {
        let mine = yapfast_discord::message::Message {
            id: MINE.into(),
            author_id: "9".into(),
            author: "Alice".into(),
            editable: true,
            ..message(1, "12", "Alice", "old words")
        };
        backend.set_history(
            "12",
            vec![
                mine,
                yapfast_discord::message::Message {
                    id: THEIRS.into(),
                    ..message(2, "12", "Bob", "hi")
                },
            ],
        );
    }

    #[tokio::test]
    async fn a_reaction_is_added_and_taken_back() {
        let (app, backend, cookie) = setup();
        let base = format!("/api/channels/12/messages/{THEIRS}/reactions");
        // The emoji itself, percent-encoded, and a custom one as name:id.
        for emoji in ["%F0%9F%91%8D", "pog%3A55"] {
            let put = run(&app, bare("PUT", &format!("{base}/{emoji}"), &cookie)).await;
            assert_eq!(put.0, StatusCode::NO_CONTENT, "{emoji}");
            let delete = run(&app, bare("DELETE", &format!("{base}/{emoji}"), &cookie)).await;
            assert_eq!(delete.0, StatusCode::NO_CONTENT);
        }
        let want = |emoji: &str, add| ("12".to_owned(), THEIRS.to_owned(), emoji.to_owned(), add);
        assert_eq!(
            backend.reacted(),
            [
                want("\u{1f44d}", true),
                want("\u{1f44d}", false),
                want("pog:55", true),
                want("pog:55", false)
            ]
        );
        // Anything else is no emoji, and ids must look like ids.
        for bad in ["abc", "a%2Fb", "x%3Ay", "%3A55", ""] {
            let (status, ..) = run(&app, bare("PUT", &format!("{base}/{bad}"), &cookie)).await;
            assert!(
                status == StatusCode::BAD_REQUEST || status == StatusCode::NOT_FOUND,
                "{bad}: {status}"
            );
        }
        let (status, ..) = run(
            &app,
            bare(
                "PUT",
                "/api/channels/12/messages/x/reactions/%F0%9F%91%8D",
                &cookie,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        let (status, ..) = run(
            &app,
            bare(
                "PUT",
                &format!("/api/channels/13/messages/{THEIRS}/reactions/%F0%9F%91%8D"),
                &cookie,
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "a hidden channel");
        assert_eq!(backend.reacted().len(), 4, "nothing else went out");
        // Another site cannot do it for the page.
        let mut foreign = bare("PUT", &format!("{base}/%F0%9F%91%8D"), &cookie);
        foreign
            .headers_mut()
            .insert(header::ORIGIN, "https://evil.example".parse().unwrap());
        assert_eq!(run(&app, foreign).await.0, StatusCode::NOT_FOUND);
        backend.fail_sends();
        let (status, error) =
            json_of(&app, bare("PUT", &format!("{base}/%F0%9F%91%8D"), &cookie)).await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(error["error"], "Missing Permissions");
    }

    #[tokio::test]
    async fn reactions_follow_what_the_account_may_do_there() {
        use yapfast_discord::ready::permission::{ADD_REACTIONS, SEND_MESSAGES, VIEW_CHANNEL};
        let react = format!("/api/channels/12/messages/{THEIRS}/reactions/%F0%9F%91%8D");
        let general = |channels: &Value| channels["channels"][3].clone();
        // Without Read Message History: nothing, and the page is told.
        let mut closed = sample();
        Arc::make_mut(&mut closed.servers[0].server).roles =
            Arc::new([("1".to_owned(), VIEW_CHANNEL | SEND_MESSAGES)].into());
        let (app, backend, cookie) = app_with(closed);
        let (status, error) = json_of(&app, bare("PUT", &react, &cookie)).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(error["error"], "you cannot react in this channel");
        assert!(backend.reacted().is_empty());
        let (_, channels) = json_of(&app, get("/api/guilds/1/channels", Some(&cookie))).await;
        assert_eq!(general(&channels)["react"], "none");
        // With it but without Add Reactions: only to what is there, which
        // Discord checks; the page is told.
        let (app, backend, cookie) = app_with(crate::testkit::limited(sample(), 0));
        assert_eq!(
            run(&app, bare("PUT", &react, &cookie)).await.0,
            StatusCode::NO_CONTENT
        );
        assert_eq!(backend.reacted().len(), 1);
        let (_, channels) = json_of(&app, get("/api/guilds/1/channels", Some(&cookie))).await;
        assert_eq!(general(&channels)["react"], "existing");
        // With it, nothing is said.
        let (app, _, cookie) = app_with(crate::testkit::limited(sample(), ADD_REACTIONS));
        let (_, channels) = json_of(&app, get("/api/guilds/1/channels", Some(&cookie))).await;
        assert!(general(&channels).get("react").is_none());
        // A DM may always.
        let (_, lists) = json_of(&app, get("/api/lists", Some(&cookie))).await;
        assert!(lists["dms"][0].get("react").is_none());
    }

    #[tokio::test]
    async fn one_may_edit_ones_own_message_and_discord_refuses_other_peoples() {
        let (app, backend, cookie) = setup();
        history(&backend);
        let path = |id: &str| format!("/api/channels/12/messages/{id}");
        let (status, out) = json_of(
            &app,
            with(
                "PATCH",
                &path(MINE),
                &cookie,
                json!({"content": "  new words <@7> "}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(out["text"], "new words @Discord user");
        assert_eq!(out["edited"], true);
        assert_eq!(out["editable"], true);
        assert_eq!(
            out["raw"], "new words <@7>",
            "editing starts from Discord's text"
        );
        assert_eq!(
            backend.edited(),
            [("12".into(), MINE.into(), "new words <@7>".into())]
        );
        assert_eq!(
            backend.stored("12", MINE).unwrap().content,
            "new words <@7>"
        );
        // Someone else's: Discord says no, and the page is told its words.
        let (status, error) = json_of(
            &app,
            with(
                "PATCH",
                &path(THEIRS),
                &cookie,
                json!({"content": "mine now"}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::BAD_GATEWAY);
        assert_eq!(
            error["error"],
            "Cannot edit a message authored by another user"
        );
        assert_eq!(backend.stored("12", THEIRS).unwrap().content, "hi");
        // Checked before Discord hears of it.
        for (id, body, want) in [
            (
                MINE,
                json!({"content": "x".repeat(2001)}),
                StatusCode::BAD_REQUEST,
            ),
            ("nope", json!({"content": "x"}), StatusCode::BAD_REQUEST),
            (MINE, json!({"text": "x"}), StatusCode::UNPROCESSABLE_ENTITY),
        ] {
            assert_eq!(
                json_of(&app, with("PATCH", &path(id), &cookie, body))
                    .await
                    .0,
                want
            );
        }
        let (status, _) = json_of(
            &app,
            with(
                "PATCH",
                "/api/channels/13/messages/1",
                &cookie,
                json!({"content": "x"}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND, "a hidden channel");
        assert_eq!(backend.edited().len(), 1);
        // With Nitro a message may be 4000 characters long.
        let (app, backend, cookie) = app_with(crate::testkit::with_premium(sample(), 2));
        history(&backend);
        let long = json!({"content": "x".repeat(4000)});
        assert_eq!(
            json_of(&app, with("PATCH", &path(MINE), &cookie, long))
                .await
                .0,
            StatusCode::OK
        );
    }

    #[tokio::test]
    async fn one_may_delete_ones_own_message() {
        let (app, backend, cookie) = setup();
        history(&backend);
        let path = |id: &str| format!("/api/channels/12/messages/{id}");
        let (status, _, bytes) = run(&app, bare("DELETE", &path(MINE), &cookie)).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert!(bytes.is_empty());
        assert_eq!(backend.deleted(), [("12".into(), MINE.into())]);
        assert!(backend.stored("12", MINE).is_none());
        let (status, error) = json_of(&app, bare("DELETE", &path(THEIRS), &cookie)).await;
        assert_eq!(
            status,
            StatusCode::BAD_GATEWAY,
            "Discord refuses someone else's"
        );
        assert_eq!(error["error"], "Missing Permissions");
        assert!(backend.stored("12", THEIRS).is_some());
        assert_eq!(
            run(&app, bare("DELETE", &path("nope"), &cookie)).await.0,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            run(&app, bare("DELETE", "/api/channels/13/messages/1", &cookie))
                .await
                .0,
            StatusCode::NOT_FOUND
        );
        let mut foreign = bare("DELETE", &path(THEIRS), &cookie);
        foreign.headers_mut().remove(header::ORIGIN);
        assert_eq!(run(&app, foreign).await.0, StatusCode::NOT_FOUND);
        assert_eq!(backend.deleted().len(), 1, "only the first one went out");
    }

    #[tokio::test]
    async fn typing_is_passed_on_once_in_a_while() {
        let (app, backend, cookie) = setup();
        let typing =
            |channel: &str| bare("POST", &format!("/api/channels/{channel}/typing"), &cookie);
        assert_eq!(run(&app, typing("12")).await.0, StatusCode::NO_CONTENT);
        assert_eq!(run(&app, typing("12")).await.0, StatusCode::NO_CONTENT);
        assert_eq!(run(&app, typing("12")).await.0, StatusCode::NO_CONTENT);
        assert_eq!(backend.typed(), ["12"], "asked three times, told once");
        assert_eq!(run(&app, typing("21")).await.0, StatusCode::NO_CONTENT);
        assert_eq!(backend.typed(), ["12", "21"], "each channel on its own");
        assert_eq!(run(&app, typing("16")).await.0, StatusCode::FORBIDDEN);
        assert_eq!(run(&app, typing("13")).await.0, StatusCode::NOT_FOUND);
        assert_eq!(backend.typed().len(), 2);
    }

    /// A body for `/files`: length, JSON, then each file's bytes.
    fn pack(content: &str, files: &[(&str, &[u8])]) -> Vec<u8> {
        let head = json!({
            "content": content,
            "files": files.iter().map(|(n, d)| json!({"name": n, "size": d.len()})).collect::<Vec<_>>(),
        })
        .to_string();
        let mut body = (head.len() as u32).to_be_bytes().to_vec();
        body.extend(head.as_bytes());
        for (_, data) in files {
            body.extend(*data);
        }
        body
    }

    fn upload(channel: &str, cookie: &str, body: Vec<u8>) -> Request<Body> {
        Request::post(format!("/api/channels/{channel}/files"))
            .header(header::COOKIE, cookie)
            .header(header::ORIGIN, ORIGIN)
            .header(header::HOST, "yaplite.test")
            .header(header::CONTENT_TYPE, "application/octet-stream")
            .body(Body::from(body))
            .unwrap()
    }

    /// A body whose head claims `sizes` and whose files are shorter.
    fn claim(sizes: &[u64]) -> Vec<u8> {
        let head = json!({
            "content": "",
            "files": sizes.iter().enumerate().map(|(i, n)| json!({"name": format!("f{i}.bin"), "size": n})).collect::<Vec<_>>(),
        })
        .to_string();
        let mut body = (head.len() as u32).to_be_bytes().to_vec();
        body.extend(head.as_bytes());
        body
    }

    #[tokio::test]
    async fn files_go_with_the_message() {
        let (app, backend, cookie) = setup();
        let body = pack("look", &[("a.png", b"abc"), ("../../b.txt", b"hello")]);
        let (status, out) = json_of(&app, upload("12", &cookie, body)).await;
        assert_eq!(status, StatusCode::OK, "{out}");
        assert_eq!(out["text"], "look");
        assert_eq!(
            backend.sent(),
            [("1".into(), "12".into(), "look".into(), None)]
        );
        assert_eq!(
            backend.uploads(),
            [[("a.png".to_owned(), 3), ("b.txt".to_owned(), 5)]],
            "names and sizes, no path"
        );
        // A file is not held to the small limit of the page's other requests.
        let big = vec![7_u8; 300 * 1024];
        let (status, _) =
            json_of(&app, upload("12", &cookie, pack("", &[("big.bin", &big)]))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(backend.uploads()[1], [("big.bin".to_owned(), 300 * 1024)]);
        // Files alone are a message, in a DM too.
        let (status, _) = json_of(&app, upload("21", &cookie, pack("", &[("c.bin", b"z")]))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(backend.sent()[2].0, "@me");
        assert_eq!(backend.sent()[2].2, "");
    }

    #[tokio::test]
    async fn files_are_checked_against_what_the_account_may_send() {
        let mib = 1024 * 1024;
        let (app, backend, cookie) = setup();
        let refuse = |body: Vec<u8>| upload("12", &cookie, body);
        // 20 MB each without Nitro: Discord's wording, to the hundredth.
        let (status, error) = json_of(&app, refuse(claim(&[20 * mib + 1]))).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(
            error["error"],
            "f0.bin is over the limit: max file size is 20.00 MB please."
        );
        // Just within is past that check (and then found shorter than it says).
        let (status, error) = json_of(&app, refuse(claim(&[20 * mib]))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST);
        assert_eq!(error["error"], "the files are not as long as they say");
        // A server's boosts raise it, for everyone there.
        let mut boosted = sample();
        Arc::make_mut(&mut boosted.servers[0].server).premium_tier = 3;
        let (boosted_app, _, boosted_cookie) = app_with(boosted);
        let (status, error) = json_of(
            &boosted_app,
            upload("12", &boosted_cookie, claim(&[100 * mib + 1])),
        )
        .await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(
            error["error"],
            "f0.bin is over the limit: max file size is 100.00 MB please."
        );
        assert_eq!(
            json_of(
                &boosted_app,
                upload("12", &boosted_cookie, claim(&[50 * mib]))
            )
            .await
            .0,
            StatusCode::BAD_REQUEST,
            "50 MB passes there"
        );
        // Nitro: 500 MB a file, but this site holds 100 MB of them at once.
        let (nitro, _, nitro_cookie) = app_with(crate::testkit::with_premium(sample(), 2));
        let (status, error) = json_of(
            &nitro,
            upload("12", &nitro_cookie, claim(&[60 * mib, 60 * mib])),
        )
        .await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        assert_eq!(
            error["error"],
            "yaplite sends at most 100.00 MB of files with one message"
        );
        // A DM goes by the account alone.
        let (status, _) = json_of(&app, upload("21", &cookie, claim(&[21 * mib]))).await;
        assert_eq!(status, StatusCode::PAYLOAD_TOO_LARGE);
        let (status, _) = json_of(&nitro, upload("21", &nitro_cookie, claim(&[21 * mib]))).await;
        assert_eq!(status, StatusCode::BAD_REQUEST, "past the limit check");
        assert!(backend.uploads().is_empty(), "none went to Discord");
    }

    #[tokio::test]
    async fn a_message_with_files_must_make_sense() {
        let (app, backend, cookie) = setup();
        let many: Vec<(&str, &[u8])> = (0..11).map(|_| ("a", &b"x"[..])).collect();
        let cases: Vec<(&str, Vec<u8>, StatusCode)> = vec![
            ("12", pack("", &many), StatusCode::BAD_REQUEST),
            ("12", pack("", &[]), StatusCode::BAD_REQUEST),
            ("12", vec![0, 1, 2], StatusCode::BAD_REQUEST),
            ("12", vec![0, 0, 0, 200, b'{'], StatusCode::BAD_REQUEST),
            (
                "12",
                pack(&"x".repeat(2001), &[("a", b"1")]),
                StatusCode::BAD_REQUEST,
            ),
            ("16", pack("", &[("a", b"1")]), StatusCode::FORBIDDEN),
            ("13", pack("", &[("a", b"1")]), StatusCode::NOT_FOUND),
        ];
        for (channel, body, want) in cases {
            assert_eq!(
                run(&app, upload(channel, &cookie, body)).await.0,
                want,
                "{channel}"
            );
        }
        // 10 are fine.
        let ten: Vec<(&str, &[u8])> = (0..10).map(|_| ("a", &b"x"[..])).collect();
        assert_eq!(
            run(&app, upload("12", &cookie, pack("", &ten))).await.0,
            StatusCode::OK
        );
        assert_eq!(backend.uploads()[0].len(), 10);
        // The head says one thing and the bytes are another.
        let mut short = pack("", &[("a", b"abc")]);
        short.pop();
        assert_eq!(
            run(&app, upload("12", &cookie, short)).await.0,
            StatusCode::BAD_REQUEST
        );
        // Where attaching is not allowed, nothing goes.
        let (app, backend, cookie) = app_with(crate::testkit::limited(sample(), 0));
        let (status, error) = json_of(&app, upload("12", &cookie, pack("", &[("a", b"1")]))).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(error["error"], "you cannot attach files in this channel");
        assert!(backend.uploads().is_empty());
        let (_, channels) = json_of(&app, get("/api/guilds/1/channels", Some(&cookie))).await;
        assert_eq!(channels["channels"][3]["no_attach"], true);
        // With the permission it works, and the page is told nothing odd.
        let allowed =
            crate::testkit::limited(sample(), yapfast_discord::ready::permission::ATTACH_FILES);
        let (app, _, cookie) = app_with(allowed);
        assert_eq!(
            run(&app, upload("12", &cookie, pack("", &[("a", b"1")])))
                .await
                .0,
            StatusCode::OK
        );
        let (_, channels) = json_of(&app, get("/api/guilds/1/channels", Some(&cookie))).await;
        assert!(channels["channels"][3].get("no_attach").is_none());
        // Another site may not send files for the page.
        let mut foreign = upload("12", &cookie, pack("", &[("a", b"1")]));
        foreign.headers_mut().remove(header::ORIGIN);
        assert_eq!(run(&app, foreign).await.0, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn the_page_is_told_the_upload_limit() {
        let mib = 1024 * 1024;
        let (app, _, cookie) = setup();
        let (_, channels) = json_of(&app, get("/api/guilds/1/channels", Some(&cookie))).await;
        assert_eq!(channels["upload_limit"], 20 * mib);
        let (_, lists) = json_of(&app, get("/api/lists", Some(&cookie))).await;
        assert_eq!(lists["me"]["upload_limit"], 20 * mib);
        let (app, _, cookie) = app_with(crate::testkit::with_premium(sample(), 2));
        let (_, channels) = json_of(&app, get("/api/guilds/1/channels", Some(&cookie))).await;
        assert_eq!(channels["upload_limit"], 500 * mib);
    }

    fn with_people() -> yapfast_discord::service::Snapshot {
        use yapfast_discord::message::Names;
        let mut names = Names::default();
        names.learn_user(&json!({"id": "7", "username": "bob", "global_name": "Bob"}));
        names.learn_user(&json!({"id": "8", "username": "bobby", "global_name": "Bobby"}));
        let mut snapshot = sample();
        snapshot.names =
            yapfast_discord::service::SharedNames::new(Arc::new(std::sync::RwLock::new(names)));
        snapshot
    }

    #[tokio::test]
    async fn members_are_found_by_the_start_of_their_name() {
        let (app, backend, cookie) = app_with(with_people());
        let (status, found) =
            json_of(&app, get("/api/channels/12/members?q=bo", Some(&cookie))).await;
        assert_eq!(status, StatusCode::OK);
        let names: Vec<_> = found
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["name"].as_str().unwrap())
            .collect();
        assert_eq!(names, ["Bob", "Bobby"]);
        assert_eq!(found[0]["id"], "7");
        assert_eq!(backend.searched(), [("1".into(), "bo".into())]);
        // A DM has its few people already; a bad ask is no ask.
        let (_, dm) = json_of(&app, get("/api/channels/21/members?q=bo", Some(&cookie))).await;
        assert_eq!(dm, json!([]));
        for bad in [
            "/api/channels/12/members?q=",
            "/api/channels/12/members?q=%20",
            &format!("/api/channels/12/members?q={}", "a".repeat(40)),
        ] {
            assert_eq!(
                run(&app, get(bad, Some(&cookie))).await.0,
                StatusCode::BAD_REQUEST,
                "{bad}"
            );
        }
        assert_eq!(
            run(&app, get("/api/channels/13/members?q=bo", Some(&cookie)))
                .await
                .0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            run(&app, get("/api/channels/12/members?q=bo", None))
                .await
                .0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            backend.searched().len(),
            1,
            "the DM and the bad asks did not search"
        );
    }

    #[tokio::test]
    async fn roles_and_everyone_are_offered_only_to_who_may_mention_them() {
        use yapfast_discord::ready::permission::MENTION_EVERYONE;
        let roles = |mut snapshot: yapfast_discord::service::Snapshot| {
            let server = Arc::make_mut(&mut snapshot.servers[0].server);
            server.role_names = Arc::new(
                [
                    ("1".to_owned(), "@everyone".to_owned()),
                    ("10".into(), "Mods".into()),
                    ("11".into(), "Secret".into()),
                ]
                .into(),
            );
            server.mentionable_roles = Arc::new(["10".to_owned()].into());
            server.role_colors = Arc::new([("10".to_owned(), (5, 0x3498db))].into());
            snapshot
        };
        let (app, _, cookie) = app_with(roles(crate::testkit::limited(sample(), 0)));
        let (status, men) = json_of(&app, get("/api/channels/12/mentions", Some(&cookie))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(men["everyone"], false);
        assert_eq!(
            men["roles"],
            json!([{"id": "10", "name": "Mods", "color": 0x3498db}]),
            "only the mentionable one"
        );
        let (app, _, cookie) = app_with(roles(crate::testkit::limited(sample(), MENTION_EVERYONE)));
        let (_, men) = json_of(&app, get("/api/channels/12/mentions", Some(&cookie))).await;
        assert_eq!(men["everyone"], true);
        let names: Vec<_> = men["roles"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names.len(),
            2,
            "with Mention Everyone, every role: {names:?}"
        );
        // A DM has none.
        let (_, dm) = json_of(&app, get("/api/channels/21/mentions", Some(&cookie))).await;
        assert_eq!(dm, json!({"everyone": false, "roles": []}));
        assert_eq!(
            run(&app, get("/api/channels/13/mentions", Some(&cookie)))
                .await
                .0,
            StatusCode::NOT_FOUND
        );
    }

    #[tokio::test]
    async fn custom_emoji_are_the_servers_own_unless_there_is_nitro() {
        use yapfast_discord::ready::Emoji;
        let emoji = |id: &str, name: &str, available| Emoji {
            id: id.into(),
            name: name.into(),
            animated: name == "dance",
            available,
        };
        let build = |premium: u8| {
            let mut snapshot = sample();
            Arc::make_mut(&mut snapshot.servers[0].server).emojis = Arc::new(vec![
                emoji("100", "wave", true),
                emoji("101", "dance", true),
                emoji("102", "gone", false),
            ]);
            let mut other = snapshot.servers[0].clone();
            let server = Arc::make_mut(&mut other.server);
            server.id = "2".into();
            server.name = "Other".into();
            server.emojis = Arc::new(vec![emoji("200", "cat", true)]);
            snapshot.servers.push(other);
            crate::testkit::with_premium(snapshot, premium)
        };
        let (app, _, cookie) = app_with(build(0));
        let (status, out) = json_of(&app, get("/api/channels/12/emojis", Some(&cookie))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(
            out,
            json!({"sets": [{"name": "Server", "emojis": [["100", "wave", 0], ["101", "dance", 1]]}]}),
            "its own, the ones it can use"
        );
        let (_, dm) = json_of(&app, get("/api/channels/21/emojis", Some(&cookie))).await;
        assert_eq!(dm, json!({"sets": []}), "a DM without Nitro has none");
        let (app, _, cookie) = app_with(build(2));
        let (_, out) = json_of(&app, get("/api/channels/12/emojis", Some(&cookie))).await;
        let names: Vec<_> = out["sets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            ["Server", "Other"],
            "with Nitro everyone's, this server's first"
        );
        let (_, dm) = json_of(&app, get("/api/channels/21/emojis", Some(&cookie))).await;
        assert_eq!(dm["sets"].as_array().unwrap().len(), 2);
    }

    #[tokio::test]
    async fn stickers_list_by_server_then_packs_and_send_by_id() {
        use yapfast_discord::stickers::Sticker;
        let sticker = |id: &str, name: &str, format, unavailable| Sticker {
            id: id.into(),
            name: name.into(),
            format,
            unavailable,
            tags: "wave".into(),
        };
        let build = |premium: u8| {
            let mut snapshot = sample();
            Arc::make_mut(&mut snapshot.servers[0].server).stickers = Arc::new(vec![
                sticker("300", "Hi", 1, false),
                sticker("301", "Gone", 1, true),
            ]);
            let mut other = snapshot.servers[0].clone();
            let server = Arc::make_mut(&mut other.server);
            server.id = "2".into();
            server.name = "Other".into();
            server.stickers = Arc::new(vec![sticker("400", "Cat", 3, false)]);
            snapshot.servers.push(other);
            crate::testkit::with_premium(snapshot, premium)
        };
        let (app, backend, cookie) = app_with(build(0));
        assert_eq!(
            backend.pack_asks(),
            0,
            "nothing is asked until the picker opens"
        );
        let (status, out) = json_of(&app, get("/api/channels/12/stickers", Some(&cookie))).await;
        assert_eq!(status, StatusCode::OK);
        let names = |out: &Value| -> Vec<String> {
            out["sets"]
                .as_array()
                .unwrap()
                .iter()
                .map(|set| set["name"].as_str().unwrap().to_owned())
                .collect()
        };
        assert_eq!(names(&out), ["Server", "Wumpus"], "its own, then Discord's");
        assert_eq!(
            out["sets"][0]["stickers"],
            json!([["300", "Hi", 1, "wave"]]),
            "one the boosts no longer cover is left out"
        );
        assert_eq!(backend.pack_asks(), 1);
        let (app, _, cookie) = app_with(build(2));
        let (_, out) = json_of(&app, get("/api/channels/12/stickers", Some(&cookie))).await;
        assert_eq!(
            names(&out),
            ["Server", "Other", "Wumpus"],
            "Nitro: every server's"
        );
        let (status, _) = json_of(&app, get("/api/channels/999/stickers", Some(&cookie))).await;
        assert_eq!(status, StatusCode::NOT_FOUND);

        // Sending: by id, as a reply when asked, never anything but an id.
        let (app, backend, cookie) = setup();
        let url = "/api/channels/12/sticker";
        let sent = |body: Value| post(url, &cookie, Some(ORIGIN), body);
        let (status, _, _) = run(&app, sent(json!({"sticker": "300"}))).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        let (status, ..) = run(&app, sent(json!({"sticker": "300", "reply_to": "55"}))).await;
        assert_eq!(status, StatusCode::NO_CONTENT);
        assert_eq!(
            backend.stickers_sent(),
            [
                ("1".into(), "12".into(), "300".into(), None),
                ("1".into(), "12".into(), "300".into(), Some("55".into())),
            ]
        );
        for body in [
            json!({"sticker": "abc"}),
            json!({"sticker": ""}),
            json!({"sticker": "300", "reply_to": "x"}),
        ] {
            let (status, ..) = run(&app, sent(body.clone())).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{body}");
        }
        let (status, ..) = run(
            &app,
            post(
                "/api/channels/16/sticker",
                &cookie,
                Some(ORIGIN),
                json!({"sticker": "300"}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN, "a read-only channel");
        backend.fail_sends();
        let (status, ..) = run(&app, sent(json!({"sticker": "300"}))).await;
        assert_eq!(
            status,
            StatusCode::BAD_GATEWAY,
            "what Discord said comes back"
        );
    }

    #[tokio::test]
    async fn a_sticker_is_a_picture_by_its_id_and_a_lottie_one_a_still_or_its_file() {
        let (app, backend, cookie) = setup();
        let (status, headers, _) = run(&app, get("/img?k=300&f=1&s=160", Some(&cookie))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "image/png");
        let (status, ..) = run(&app, get("/img?k=300&f=3&s=96", Some(&cookie))).await;
        assert_eq!(status, StatusCode::OK);
        // Moving, for a GIF's click.
        run(&app, get("/img?k=301&f=4&s=160&a=1", Some(&cookie))).await;
        assert_eq!(
            backend.picture_calls(),
            [
                "https://media.discordapp.net/stickers/300.webp?size=160",
                "https://cdn.discordapp.com/stickers/300.png?size=96",
                "https://media.discordapp.net/stickers/301.webp?size=160&animated=true",
            ]
        );
        // The same picture twice is one fetch.
        run(&app, get("/img?k=300&f=1&s=160", Some(&cookie))).await;
        assert_eq!(backend.picture_calls().len(), 3);
        for bad in [
            "/img?k=abc&f=1&s=160",
            "/img?k=300&f=1&s=161",
            "/img?k=300&f=1",
            "/img?k=300&f=9&s=160",
            "/img?k=300&f=1&j=1",
        ] {
            let (status, ..) = run(&app, get(bad, Some(&cookie))).await;
            assert_eq!(status, StatusCode::BAD_REQUEST, "{bad}");
        }
        // The animation file is JSON, and nothing else passes for one.
        let (status, headers, _) = run(&app, get("/img?k=302&f=3&j=1", Some(&cookie))).await;
        assert_eq!(
            status,
            StatusCode::NOT_FOUND,
            "the stand-in CDN sends a PNG"
        );
        assert!(headers.get(header::CONTENT_TYPE).is_none());
    }

    #[tokio::test]
    async fn the_page_brings_the_last_channels_messages_along() {
        let (app, backend, cookie) = setup();
        backend.set_history(
            "12",
            vec![crate::testkit::message(1, "12", "Bob", "hello </script>")],
        );
        let page = |cookie: &str| {
            Request::get("/")
                .header(header::COOKIE, cookie)
                .header(header::ACCEPT_ENCODING, "identity")
                .body(Body::empty())
                .unwrap()
        };
        let (status, headers, body) = run(&app, page(&cookie)).await;
        let plain = String::from_utf8(body).unwrap();
        assert_eq!(status, StatusCode::OK);
        assert!(
            !plain.contains("id=\"fm\""),
            "no cookie for a channel, no messages"
        );
        assert!(
            headers.get(header::ETAG).is_some(),
            "the plain page keeps its tag"
        );

        let (_, headers, body) = run(&app, page(&format!("{cookie}; yl=12"))).await;
        let html = String::from_utf8(body).unwrap();
        let data = html
            .split("id=\"fm\">")
            .nth(1)
            .unwrap()
            .split("</script>")
            .next()
            .unwrap();
        let first: Value = serde_json::from_str(data).unwrap();
        assert_eq!(first["c"], "12");
        assert_eq!(
            first["r"]["messages"][0]["text"], "hello </script>",
            "escaped, and whole again"
        );
        assert!(headers.get(header::ETAG).is_none(), "made for this request");
        assert!(
            html.find("id=\"fm\"").unwrap() < html.rfind("\n<script>").unwrap(),
            "ahead of the page's script"
        );
        assert!(
            headers[header::CONTENT_SECURITY_POLICY]
                .to_str()
                .unwrap()
                .contains("default-src 'none'")
        );

        // A channel this account cannot see, or no id at all: the plain page.
        for yl in ["999", "13", "x", ""] {
            let (_, _, body) = run(&app, page(&format!("{cookie}; yl={yl}"))).await;
            assert!(
                !String::from_utf8(body).unwrap().contains("id=\"fm\""),
                "{yl}"
            );
        }
        // The same data as the messages route gives.
        let (_, api) = json_of(&app, get("/api/channels/12/messages", Some(&cookie))).await;
        assert_eq!(first["r"], api);
    }

    #[tokio::test]
    async fn the_sticker_picker_is_a_file_of_its_own_kept_for_good() {
        let (app, _, cookie) = setup();
        for asset in [&page::STICKERS_JS, &page::STICKERS_CSS, &page::LOTTIE_JS] {
            let path = format!("/stickers/{}", asset.name);
            let request = Request::get(&path)
                .header(header::COOKIE, &cookie)
                .header(header::ACCEPT_ENCODING, "br")
                .body(Body::empty())
                .unwrap();
            let (status, headers, body) = run(&app, request).await;
            assert_eq!(status, StatusCode::OK, "{path}");
            assert_eq!(headers[header::CONTENT_ENCODING], "br");
            assert!(
                headers[header::CACHE_CONTROL]
                    .to_str()
                    .unwrap()
                    .contains("immutable")
            );
            assert_eq!(body, asset.brotli);
            let (status, ..) = run(&app, get(&path, None)).await;
            assert_eq!(status, StatusCode::NOT_FOUND, "behind the gate");
        }
        let (status, ..) = run(&app, get("/stickers/0000000000000000.js", Some(&cookie))).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn the_emoji_list_is_a_file_of_its_own_kept_for_good() {
        let (app, _, cookie) = setup();
        let path = format!("/emoji/{}", page::EMOJI.name);
        let request = |encoding: Option<&str>, cookie: Option<&str>| {
            let mut request = Request::get(&path);
            if let Some(encoding) = encoding {
                request = request.header(header::ACCEPT_ENCODING, encoding);
            }
            if let Some(cookie) = cookie {
                request = request.header(header::COOKIE, cookie);
            }
            request.body(Body::empty()).unwrap()
        };
        let (status, headers, bytes) = run(&app, request(Some("br"), Some(&cookie))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_ENCODING], "br");
        assert_eq!(headers[header::CONTENT_TYPE], "application/json");
        assert_eq!(
            headers[header::CACHE_CONTROL],
            "private, max-age=31536000, immutable"
        );
        let mut plain = Vec::new();
        std::io::Read::read_to_end(&mut brotli::Decompressor::new(&bytes[..], 4096), &mut plain)
            .unwrap();
        let groups: Value = serde_json::from_slice(&plain).unwrap();
        assert_eq!(groups.as_array().unwrap().len(), 8);
        assert!(plain.starts_with(b"[[\"People\""));
        let text = String::from_utf8(plain).unwrap();
        assert!(
            text.contains("\u{1f44d} +1 thumbsup|thumbs up"),
            "shortcodes and the Unicode name"
        );
        assert!(!text.contains("\u{1f3fb}"), "no skin tones");
        let (_, headers, gz) = run(&app, request(Some("gzip"), Some(&cookie))).await;
        assert_eq!(headers[header::CONTENT_ENCODING], "gzip");
        assert!(gz.len() < 30 * 1024, "{} bytes gzipped", gz.len());
        let (_, headers, raw) = run(&app, request(None, Some(&cookie))).await;
        assert!(!headers.contains_key(header::CONTENT_ENCODING));
        assert_eq!(raw, text.as_bytes());
        assert_eq!(
            run(&app, request(None, None)).await.0,
            StatusCode::NOT_FOUND,
            "the gate"
        );
        let (status, ..) = run(&app, get("/emoji/0000000000000000.json", Some(&cookie))).await;
        assert_eq!(status, StatusCode::NOT_FOUND, "only the one name");
        // The script that loads it names it; the page holds none of it.
        assert!(String::from_utf8_lossy(page::CHAT_JS.raw).contains(&path));
        assert!(!page::HTML.contains("thumbsup"));
    }

    #[cfg(feature = "calls")]
    #[tokio::test]
    async fn the_call_loads_only_on_join_and_its_socket_needs_a_call() {
        let (app, _, cookie) = setup();
        let js = format!("/calls/{}", page::CALLS_JS.name);
        let css = format!("/calls/{}", page::CALLS_CSS.name);
        let worklet = format!("/calls/{}", page::WORKLET_JS.name);
        // The page names the call's script, which names the rest.
        assert!(
            page::HTML.contains(&js)
                && !page::HTML.contains(&css)
                && !page::HTML.contains(&worklet)
        );
        let script = String::from_utf8_lossy(page::CALLS_JS.raw).into_owned();
        assert!(script.contains(&css) && script.contains(&worklet) && !script.contains("{{"));
        for path in [&js, &css, &worklet] {
            let (status, headers, _) = run(&app, get(path, Some(&cookie))).await;
            assert_eq!(status, StatusCode::OK, "{path}");
            assert_eq!(
                headers[header::CACHE_CONTROL],
                "private, max-age=31536000, immutable"
            );
            assert_eq!(
                run(&app, get(path, None)).await.0,
                StatusCode::NOT_FOUND,
                "the gate"
            );
        }
        // The stand-in backend joins no calls: no socket, and no call listed.
        let (address, _, served_cookie) = serve().await;
        let mut request = handshake(&address, Some(&served_cookie), None);
        *request.uri_mut() = format!("ws://{address}/calls/ws").parse().unwrap();
        match connect_async(request).await {
            Err(tungstenite::Error::Http(response)) => {
                assert_eq!(response.status(), StatusCode::NOT_FOUND)
            }
            other => panic!("expected a 404, got {:?}", other.map(|_| ())),
        }
        let (_, lists) = json_of(&app, get("/api/lists", Some(&cookie))).await;
        assert!(lists.get("call").is_none());
    }

    #[tokio::test]
    async fn the_chat_script_and_style_load_on_first_use_and_are_kept_for_good() {
        let (app, _, cookie) = setup();
        let js = format!("/chat/{}", page::CHAT_JS.name);
        let css = format!("/chat/{}", page::CHAT_CSS.name);
        // The page names the script, which names the style; neither is in it.
        assert!(page::HTML.contains(&js), "the page names the script");
        assert!(!page::HTML.contains(&css) && !page::HTML.contains("psearch"));
        let script = String::from_utf8_lossy(page::CHAT_JS.raw).into_owned();
        assert!(script.contains(&css) && !script.contains("{{"));
        let request = |path: &str, encoding: &str, cookie: Option<&str>| {
            let mut request = Request::get(path).header(header::ACCEPT_ENCODING, encoding);
            if let Some(cookie) = cookie {
                request = request.header(header::COOKIE, cookie);
            }
            request.body(Body::empty()).unwrap()
        };
        for (path, kind) in [(&js, "text/javascript"), (&css, "text/css")] {
            let (status, headers, bytes) =
                run(&app, request(path, "br, gzip", Some(&cookie))).await;
            assert_eq!(status, StatusCode::OK, "{path}");
            assert!(
                headers[header::CONTENT_TYPE]
                    .to_str()
                    .unwrap()
                    .starts_with(kind)
            );
            assert_eq!(headers[header::CONTENT_ENCODING], "br");
            assert_eq!(
                headers[header::CACHE_CONTROL],
                "private, max-age=31536000, immutable"
            );
            assert_eq!(headers[header::X_CONTENT_TYPE_OPTIONS], "nosniff");
            assert!(!bytes.is_empty());
            assert_eq!(
                run(&app, request(path, "br", None)).await.0,
                StatusCode::NOT_FOUND,
                "the gate"
            );
        }
        let (_, headers, raw) = run(&app, request(&js, "identity", Some(&cookie))).await;
        assert!(!headers.contains_key(header::CONTENT_ENCODING));
        assert_eq!(raw, page::CHAT_JS.raw);
        let (status, ..) = run(&app, request("/chat/nope.js", "br", Some(&cookie))).await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }

    #[tokio::test]
    async fn a_custom_emoji_is_a_picture_by_its_id() {
        let (app, backend, cookie) = setup();
        let (status, headers, _) = run(&app, get("/img?e=1234&s=32", Some(&cookie))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(headers[header::CONTENT_TYPE], "image/png");
        assert_eq!(
            backend.picture_calls(),
            ["https://cdn.discordapp.com/emojis/1234.webp?size=32"]
        );
        for bad in [
            "/img?e=abc&s=32",
            "/img?e=1234&s=33",
            "/img?e=1&u=https%3A%2F%2Fcdn.discordapp.com%2Fa.png&s=32",
            "/img?s=32",
            "/img?e=1234&w=100&h=100",
        ] {
            assert_eq!(
                run(&app, get(bad, Some(&cookie))).await.0,
                StatusCode::BAD_REQUEST,
                "{bad}"
            );
        }
    }

    #[tokio::test]
    async fn reactions_and_typing_reach_the_page_for_the_open_channel_only() {
        let (address, backend, cookie) = serve().await;
        let own = format!("http://{address}");
        let (mut socket, _) = connect_async(handshake(&address, Some(&cookie), Some(&own)))
            .await
            .unwrap();
        assert_eq!(next(&mut socket).await["t"], "hello");
        let reaction = |channel: &str, key: &str, emoji: &str, me, added| Live::Reaction {
            channel: channel.into(),
            message: THEIRS.into(),
            key: key.into(),
            emoji: emoji.into(),
            me,
            added,
        };
        let typing = |channel: &str, user: &str| Live::Typing {
            guild: Some("1".into()),
            channel: channel.into(),
            user: user.into(),
            name: "Bob".into(),
        };
        backend.emit(reaction("12", "\u{1f44d}", "\u{1f44d}", false, true));
        socket
            .send(tungstenite::Message::text(
                json!({"op": "view", "channel": "12"}).to_string(),
            ))
            .await
            .unwrap();
        for _ in 0..50 {
            if !backend.focused().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        backend.emit(reaction("15", "\u{1f44d}", "\u{1f44d}", false, true));
        backend.emit(typing("15", "7"));
        backend.emit(reaction("12", ":pog:", "pog:55", true, true));
        let event = next(&mut socket).await;
        assert_eq!(
            event,
            json!({"t": "react", "channel": "12", "message": THEIRS, "key": ":pog:", "api": "pog:55", "me": true, "added": true})
        );
        backend.emit(typing("12", "7"));
        assert_eq!(
            next(&mut socket).await,
            json!({"t": "typing", "channel": "12", "user": "7", "name": "Bob"})
        );
        backend.emit(Live::ReactionsCleared {
            channel: "12".into(),
            message: THEIRS.into(),
            key: Some(":pog:".into()),
        });
        assert_eq!(
            next(&mut socket).await,
            json!({"t": "reactclear", "channel": "12", "message": THEIRS, "key": ":pog:"})
        );
        assert!(
            silent(&mut socket, 200).await,
            "nothing from the other channel came"
        );
    }

    #[test]
    fn emoji_ids_and_names_are_told_apart() {
        for good in [
            "\u{1f44d}",
            "\u{1f1fa}\u{1f1f8}",
            "1\u{fe0f}\u{20e3}",
            "pog:55",
            "a_b:1",
        ] {
            assert!(emoji_ok(good), "{good}");
        }
        for bad in [
            "",
            "a",
            "abc",
            "1",
            "x:y",
            ":55",
            "a:",
            "a:5:6",
            "a/b\u{1f44d}",
            "\n\u{1f44d}",
            &"\u{1f44d}".repeat(20),
            "p:1",
        ] {
            assert!(!emoji_ok(bad), "{bad:?}");
        }
    }

    #[test]
    fn file_names_lose_their_paths() {
        assert_eq!(file_name("a.png"), "a.png");
        assert_eq!(file_name("../../etc/passwd"), "passwd");
        assert_eq!(file_name("C:\\x\\y.txt"), "y.txt");
        assert_eq!(file_name("  "), "file");
        assert_eq!(file_name("a\nb.txt"), "ab.txt");
        assert_eq!(file_name(&"x".repeat(300)), "file");
    }

    /// The app with a data folder of its own, for the settings panel.
    fn panel_setup(name: &str) -> (Router, FakeBackend, String, Auth, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("yaplite-panel-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let backend = FakeBackend::new(sample());
        let auth = Auth::new(SECRET, vec![]).unwrap();
        std::fs::write(dir.join("secret"), SECRET).unwrap();
        let cookie = auth.set_cookie(false).split(';').next().unwrap().to_owned();
        let at = Where {
            data_dir: Some(dir.clone()),
            secret_file: Some(dir.join("secret")),
            local: "127.0.0.1:1".into(),
            cloudflared: "yaplite-no-such-program".into(),
            ..Where::default()
        };
        let app = router_full(
            backend.clone(),
            auth.clone(),
            images::Cache::default(),
            at,
            vec!["serve".into()],
            Extras::default(),
        );
        (app, backend, cookie, auth, dir)
    }

    fn put(path: &str, cookie: &str, body: Value) -> Request<Body> {
        let mut request = post(path, cookie, Some("http://yaplite.test"), body);
        *request.method_mut() = Method::PUT;
        request
    }

    #[tokio::test]
    async fn custom_css_is_linked_after_the_page_only_when_set() {
        let (app, _, cookie, _, dir) = panel_setup("css");
        let (_, _, page) = run(&app, get("/", Some(&cookie))).await;
        assert!(!String::from_utf8_lossy(&page).contains("/custom.css"));
        assert_eq!(
            run(&app, get("/custom.css", Some(&cookie))).await.0,
            StatusCode::NOT_FOUND
        );
        let body = json!({ "css": "body { background: #123456 }" });
        let (status, answer) = json_of(&app, put("/api/settings/css", &cookie, body.clone())).await;
        assert_eq!(status, StatusCode::OK);
        let version = answer["v"].as_str().unwrap().to_owned();
        assert_eq!(
            std::fs::read_to_string(dir.join("custom.css")).unwrap(),
            "body { background: #123456 }"
        );
        let (status, headers, page) = run(&app, get("/", Some(&cookie))).await;
        assert_eq!(status, StatusCode::OK);
        let page = String::from_utf8(page).unwrap();
        let link = format!("<link rel=\"stylesheet\" href=\"/custom.css?v={version}\">");
        let at = page.find(&link).expect("the stylesheet is linked");
        assert!(
            at > page.find("</style>").unwrap(),
            "after the page's own style"
        );
        assert!(
            headers[header::CONTENT_SECURITY_POLICY]
                .to_str()
                .unwrap()
                .contains("style-src 'self'")
        );
        // Its tag differs from the plain page's, and an unchanged page is a 304.
        let etag = headers[header::ETAG].to_str().unwrap().to_owned();
        assert_ne!(etag, page::ETAG);
        let mut again = get("/", Some(&cookie));
        again
            .headers_mut()
            .insert(header::IF_NONE_MATCH, etag.parse().unwrap());
        assert_eq!(run(&app, again).await.0, StatusCode::NOT_MODIFIED);
        let (status, headers, css) = run(&app, get("/custom.css", Some(&cookie))).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(css, b"body { background: #123456 }");
        assert!(
            headers[header::CONTENT_TYPE]
                .to_str()
                .unwrap()
                .starts_with("text/css")
        );
        // Without the cookie it is a bare 404 like the rest.
        assert_eq!(
            run(&app, get("/custom.css", None)).await.0,
            StatusCode::NOT_FOUND
        );
        // Posts need the site's own origin.
        let mut no_origin = put("/api/settings/css", &cookie, body);
        no_origin.headers_mut().remove(header::ORIGIN);
        assert_eq!(run(&app, no_origin).await.0, StatusCode::NOT_FOUND);
        // Too big, and then taken away.
        let big = json!({ "css": "a".repeat(extras::CSS_MAX + 1) });
        assert_eq!(
            run(&app, put("/api/settings/css", &cookie, big)).await.0,
            StatusCode::BAD_REQUEST
        );
        let (_, answer) = json_of(
            &app,
            put("/api/settings/css", &cookie, json!({ "css": "" })),
        )
        .await;
        assert!(answer["v"].is_null());
        assert_eq!(
            run(&app, get("/custom.css", Some(&cookie))).await.0,
            StatusCode::NOT_FOUND
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn the_status_goes_through_the_backend() {
        let (app, backend, cookie, _, dir) = panel_setup("status");
        let post_status = |status: &str, text: &str| {
            post(
                "/api/status",
                &cookie,
                Some("http://yaplite.test"),
                json!({ "status": status, "text": text }),
            )
        };
        let (status, _) = json_of(&app, post_status("dnd", " out walking ")).await;
        assert_eq!(status, StatusCode::OK);
        let snap = backend.snap();
        assert_eq!(snap.presence, "dnd");
        assert_eq!(snap.custom_status.as_ref().unwrap().text, "out walking");
        let (_, shown) = json_of(&app, get("/api/settings", Some(&cookie))).await;
        assert_eq!(
            (shown["status"].as_str(), shown["text"].as_str()),
            (Some("dnd"), Some("out walking"))
        );
        assert_eq!(
            run(&app, post_status("busy", "")).await.0,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            run(&app, post_status("idle", &"x".repeat(129))).await.0,
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            run(&app, post_status("idle", "refuse")).await.0,
            StatusCode::BAD_GATEWAY
        );
        json_of(&app, post_status("online", "")).await;
        assert!(backend.snap().custom_status.is_none());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn logging_out_other_browsers_changes_the_secret_and_keeps_this_one() {
        let (app, _, cookie, auth, dir) = panel_setup("others");
        let (status, headers, _) = run(
            &app,
            post(
                "/api/access/others",
                &cookie,
                Some("http://yaplite.test"),
                json!({}),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        let fresh = headers[header::SET_COOKIE]
            .to_str()
            .unwrap()
            .split(';')
            .next()
            .unwrap()
            .to_owned();
        assert_ne!(fresh, cookie);
        // The old cookie and the old link are dead, the new cookie works.
        assert_eq!(
            run(&app, get("/api/lists", Some(&cookie))).await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            run(&app, get(&format!("/login?key={SECRET}"), None))
                .await
                .0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            run(&app, get("/api/lists", Some(&fresh))).await.0,
            StatusCode::OK
        );
        let kept = std::fs::read_to_string(dir.join("secret")).unwrap();
        assert_eq!(kept.len(), 64);
        assert_ne!(kept, SECRET);
        assert_eq!(auth.secret(), kept);
        let (status, ..) = run(&app, get(&format!("/login?key={kept}"), None)).await;
        assert_eq!(status, StatusCode::OK);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn the_phone_button_says_how_to_install_what_is_missing() {
        let (app, _, cookie, ..) = panel_setup("phone");
        let (_, shown) = json_of(&app, get("/api/settings", Some(&cookie))).await;
        assert_eq!(shown["phone"]["state"], "off");
        assert_eq!(shown["phone"]["installed"], false);
        let (status, answer) = json_of(
            &app,
            post(
                "/api/phone",
                &cookie,
                Some("http://yaplite.test"),
                json!({ "on": true }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::FAILED_DEPENDENCY);
        assert!(answer["error"].as_str().unwrap().contains("cloudflared"));
        let (status, answer) = json_of(
            &app,
            post(
                "/api/phone",
                &cookie,
                Some("http://yaplite.test"),
                json!({ "on": false }),
            ),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(answer["state"], "off");
    }

    #[test]
    fn the_core_page_has_no_settings_in_it() {
        // They load when the panel opens.
        for needle in [
            "Custom CSS",
            "Notifications",
            "Log out other browsers",
            "id=\"keys\"",
        ] {
            assert!(!page::HTML.contains(needle), "{needle}");
        }
        assert!(page::HTML.contains("id=\"set-btn\""));
    }

    #[tokio::test]
    async fn the_panel_loads_on_first_use_and_is_kept_for_good() {
        let (app, _, cookie) = setup();
        let js = format!("/settings/{}", page::SETTINGS_JS.name);
        assert!(page::HTML.contains(&js), "the page names the script");
        let (status, headers, body) = run(&app, get(&js, Some(&cookie))).await;
        assert_eq!(status, StatusCode::OK);
        assert!(
            headers[header::CACHE_CONTROL]
                .to_str()
                .unwrap()
                .contains("immutable")
        );
        assert!(!body.is_empty());
        let css = format!("/settings/{}", page::SETTINGS_CSS.name);
        assert_eq!(run(&app, get(&css, Some(&cookie))).await.0, StatusCode::OK);
        assert_eq!(
            run(&app, get("/settings/nope.js", Some(&cookie))).await.0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(run(&app, get(&js, None)).await.0, StatusCode::NOT_FOUND);
    }
}
