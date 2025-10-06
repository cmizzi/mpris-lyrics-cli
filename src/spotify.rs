use std::sync::OnceLock;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::anyhow;
use anyhow::{Context, Result};
use hmac::{Hmac, Mac};
use reqwest::StatusCode;
use reqwest::header::{ACCEPT, ACCEPT_LANGUAGE, HeaderMap, HeaderValue};
use serde::{Deserialize, Serialize};
use sha1::Sha1;
use tokio::sync::{Mutex, OnceCell};
use uuid::Uuid;

use crate::playback::PlaybackState;

type HmacSha1 = Hmac<Sha1>;

const SECRET_CIPHER_BYTES: [u8; 17] = [
    12, 56, 76, 33, 88, 44, 88, 33, 78, 78, 11, 66, 22, 22, 55, 69, 54,
];

fn totp_secret_bytes() -> &'static [u8] {
    static SECRET: OnceLock<Vec<u8>> = OnceLock::new();
    SECRET.get_or_init(|| {
        let digits = SECRET_CIPHER_BYTES
            .iter()
            .enumerate()
            .map(|(idx, &value)| {
                let salt = ((idx % 33) as u8) + 9;
                (value ^ salt).to_string()
            })
            .collect::<String>();

        let ascii_bytes = digits.into_bytes();
        let hex_string = ascii_bytes
            .iter()
            .map(|byte| format!("{:02x}", byte))
            .collect::<String>();

        hex_to_bytes(&hex_string)
    })
}

fn hex_to_bytes(hex: &str) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(hex.len() / 2);
    let mut chars = hex.as_bytes().chunks_exact(2);
    while let Some(chunk) = chars.next() {
        let value = u8::from_str_radix(std::str::from_utf8(chunk).unwrap(), 16).unwrap();
        bytes.push(value);
    }
    bytes
}

pub struct SpotifyClient {
    http: reqwest::Client,
    sp_dc: String,
    sp_key: Option<String>,
    raw_cookie: Option<String>,
    device_id: String,
    access_token: Mutex<Option<TimedToken>>,
    client_token: Mutex<Option<TimedToken>>,
    endpoints: Endpoints,
    prefetched_home: OnceCell<()>,
}

impl SpotifyClient {
    pub fn with_cookies(sp_dc: String, sp_key: Option<String>) -> Result<Self> {
        Self::with_cookie_bundle(sp_dc, sp_key, None)
    }

    pub fn with_cookie_bundle(
        sp_dc: String,
        sp_key: Option<String>,
        raw_cookie: Option<String>,
    ) -> Result<Self> {
        Self::with_endpoints(sp_dc, sp_key, raw_cookie, Endpoints::default())
    }

    fn with_endpoints(
        sp_dc: String,
        sp_key: Option<String>,
        raw_cookie: Option<String>,
        endpoints: Endpoints,
    ) -> Result<Self> {
        if sp_dc.trim().is_empty() {
            return Err(anyhow!("sp_dc cookie value must not be empty"));
        }

        let mut default_headers = HeaderMap::new();
        default_headers.insert(
            ACCEPT,
            HeaderValue::from_static("application/json, text/plain, */*"),
        );
        default_headers.insert(ACCEPT_LANGUAGE, HeaderValue::from_static("en-US,en;q=0.9"));

        let http = reqwest::Client::builder()
            .default_headers(default_headers)
            .user_agent("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/123.0.0.0 Safari/537.36")
            .build()
            .context("failed to build HTTP client")?;

        Ok(Self {
            http,
            sp_dc,
            sp_key,
            raw_cookie,
            device_id: Uuid::new_v4().to_string(),
            access_token: Mutex::new(None),
            client_token: Mutex::new(None),
            endpoints,
            prefetched_home: OnceCell::new(),
        })
    }

    pub async fn current_playback(&self) -> Result<Option<PlaybackState>> {
        let token = self.access_token().await?;

        let res = self
            .http
            .get(self.endpoints.currently_playing())
            .bearer_auth(&token)
            .send()
            .await
            .context("failed to query current playback")?;

        match res.status() {
            StatusCode::NO_CONTENT => Ok(None),
            StatusCode::OK => {
                let payload: CurrentlyPlayingResponse = res
                    .json()
                    .await
                    .context("failed to parse playback response")?;
                Ok(Some(playback_from_response(payload)))
            }
            StatusCode::UNAUTHORIZED => {
                // token likely expired - clear and retry once
                self.invalidate_access_token().await;
                let token = self.access_token().await?;
                let retry = self
                    .http
                    .get(self.endpoints.currently_playing())
                    .bearer_auth(&token)
                    .send()
                    .await
                    .context("failed to query current playback")?;
                if retry.status() == StatusCode::NO_CONTENT {
                    return Ok(None);
                }
                if !retry.status().is_success() {
                    return Err(anyhow!(
                        "unexpected status {} from playback endpoint",
                        retry.status()
                    ));
                }
                let payload: CurrentlyPlayingResponse = retry
                    .json()
                    .await
                    .context("failed to parse playback response")?;
                Ok(Some(playback_from_response(payload)))
            }
            status => Err(anyhow!(
                "unexpected status {} from playback endpoint",
                status
            )),
        }
    }

    pub async fn lyrics(&self, track_id: &str) -> Result<Option<LyricResponse>> {
        let token = self.access_token().await?;
        let client_token = self.client_token().await?;

        let res = self
            .http
            .get(self.endpoints.lyrics_url(track_id))
            .bearer_auth(&token)
            .header("client-token", &client_token)
            .header("app-platform", "WebPlayer")
            .header("spotify-app-version", "1.2.31.0")
            .send()
            .await
            .context("failed to fetch lyrics")?;

        if res.status() == StatusCode::NOT_FOUND {
            return Ok(None);
        }

        if !res.status().is_success() {
            return Err(anyhow!(
                "unexpected status {} from lyrics endpoint",
                res.status()
            ));
        }

        let payload: LyricsPayload = res
            .json()
            .await
            .context("failed to parse lyrics response")?;

        Ok(payload.lyrics)
    }

    async fn access_token(&self) -> Result<String> {
        if let Some(token) = self.cached_access_token().await {
            return Ok(token);
        }

        let fresh = self.fetch_access_token().await?;
        let clone = fresh.value.clone();
        let mut guard = self.access_token.lock().await;
        *guard = Some(fresh);
        Ok(clone)
    }

    async fn client_token(&self) -> Result<String> {
        if let Some(token) = self.cached_client_token().await {
            return Ok(token);
        }

        let fresh = self.fetch_client_token().await?;
        let clone = fresh.value.clone();
        let mut guard = self.client_token.lock().await;
        *guard = Some(fresh);
        Ok(clone)
    }

    async fn cached_access_token(&self) -> Option<String> {
        let guard = self.access_token.lock().await;
        guard
            .as_ref()
            .and_then(|token| token.as_valid_string(Instant::now()))
    }

    async fn cached_client_token(&self) -> Option<String> {
        let guard = self.client_token.lock().await;
        guard
            .as_ref()
            .and_then(|token| token.as_valid_string(Instant::now()))
    }

    async fn invalidate_access_token(&self) {
        let mut guard = self.access_token.lock().await;
        *guard = None;
    }

    async fn fetch_access_token(&self) -> Result<TimedToken> {
        self.ensure_home_prefetched().await?;

        let (totp_code, ts_seconds) = self.generate_totp().await?;
        let ts_string = ts_seconds.to_string();

        let res = self
            .http
            .get(self.endpoints.access_token())
            .query(&[
                ("reason", "transport"),
                ("productType", "web_player"),
                ("totp", totp_code.as_str()),
                ("totpVer", "5"),
                ("ts", ts_string.as_str()),
            ])
            .header(reqwest::header::COOKIE, self.cookie_header())
            .header("app-platform", "WebPlayer")
            .header("spotify-app-version", "1.2.31.0")
            .header(reqwest::header::REFERER, "https://open.spotify.com/")
            .header("origin", "https://open.spotify.com")
            .header("sec-fetch-site", "same-origin")
            .header("sec-fetch-mode", "cors")
            .header("sec-fetch-dest", "empty")
            .header(
                "sec-ch-ua",
                "\"Not/A)Brand\";v=99, \"Google Chrome\";v=124, \"Chromium\";v=124",
            )
            .header("sec-ch-ua-mobile", "?0")
            .header("sec-ch-ua-platform", "\"Linux\"")
            .header("dnt", "1")
            .send()
            .await
            .context("failed to request Spotify access token")?;

        if res.status() == StatusCode::FORBIDDEN {
            return Err(anyhow!(
                "access token request returned 403 Forbidden; Spotify rejected the provided cookie/TOTP combination. Copy a fresh Cookie header (including sp_dc and sp_key if present) from a logged-in browser and try again"
            ));
        }

        if !res.status().is_success() {
            return Err(anyhow!(
                "access token request failed with status {}",
                res.status()
            ));
        }

        let payload: AccessTokenResponse = res
            .json()
            .await
            .context("failed to parse access token response")?;

        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        let expiry_ms = payload.access_token_expiration_timestamp_ms - now;
        let expires_at = Instant::now()
            + if expiry_ms > 0 {
                Duration::from_millis(expiry_ms as u64)
            } else {
                Duration::from_secs(0)
            };

        Ok(TimedToken {
            value: payload.access_token,
            expires_at,
        })
    }

    async fn fetch_client_token(&self) -> Result<TimedToken> {
        let access_token = self.access_token().await?;

        let body = ClientTokenRequest {
            client_data: ClientTokenClientData {
                client_version: "1.2.31.0".to_string(),
                client_id: "d8a5ed958d274c2e8ee717e6a4b0971d".to_string(),
                device_id: self.device_id.clone(),
                platform: "web".to_string(),
                app: "web-player".to_string(),
            },
        };

        let res = self
            .http
            .post(self.endpoints.client_token())
            .bearer_auth(&access_token)
            .json(&body)
            .send()
            .await
            .context("failed to request client token")?;

        if !res.status().is_success() {
            return Err(anyhow!(
                "client token request failed with status {}",
                res.status()
            ));
        }

        let payload: ClientTokenResponse = res
            .json()
            .await
            .context("failed to parse client token response")?;

        let expires_at = Instant::now() + Duration::from_secs(payload.granted_token.expires_in);

        Ok(TimedToken {
            value: payload.granted_token.token,
            expires_at,
        })
    }
}

#[derive(Clone)]
struct Endpoints {
    currently_playing: String,
    lyrics_base: String,
    access_token: String,
    client_token: String,
    home: String,
    server_time: String,
}

impl Endpoints {
    fn currently_playing(&self) -> &str {
        &self.currently_playing
    }

    fn lyrics_url(&self, track_id: &str) -> String {
        format!(
            "{}/{}?format=json&market=from_token",
            self.lyrics_base, track_id
        )
    }

    fn access_token(&self) -> &str {
        &self.access_token
    }

    fn client_token(&self) -> &str {
        &self.client_token
    }

    fn home(&self) -> &str {
        &self.home
    }

    fn server_time(&self) -> &str {
        &self.server_time
    }
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            currently_playing: "https://api.spotify.com/v1/me/player/currently-playing".to_string(),
            lyrics_base: "https://spclient.wg.spotify.com/color-lyrics/v2/track".to_string(),
            access_token: "https://open.spotify.com/get_access_token".to_string(),
            client_token: "https://clienttoken.spotify.com/v1/clienttoken".to_string(),
            home: "https://open.spotify.com".to_string(),
            server_time: "https://open.spotify.com/server-time".to_string(),
        }
    }
}

#[cfg(test)]
impl Endpoints {
    fn from_base(base: &str) -> Self {
        let trimmed = base.trim_end_matches('/');
        Self {
            currently_playing: format!("{}/v1/me/player/currently-playing", trimmed),
            lyrics_base: format!("{}/color-lyrics/v2/track", trimmed),
            access_token: format!("{}/get_access_token", trimmed),
            client_token: format!("{}/clienttoken", trimmed),
            home: trimmed.to_string(),
            server_time: format!("{}/server-time", trimmed),
        }
    }
}

impl SpotifyClient {
    async fn ensure_home_prefetched(&self) -> Result<()> {
        self.prefetched_home
            .get_or_try_init(|| async {
                let res = self
                    .http
                    .get(self.endpoints.home())
                    .header(reqwest::header::COOKIE, self.cookie_header())
                    .header("app-platform", "WebPlayer")
                    .header("spotify-app-version", "1.2.31.0")
                    .header(reqwest::header::REFERER, "https://open.spotify.com/")
                    .header("origin", "https://open.spotify.com")
                    .header("sec-fetch-site", "same-origin")
                    .header("sec-fetch-mode", "navigate")
                    .header("sec-fetch-dest", "document")
                    .header(
                        "sec-ch-ua",
                        "\"Not/A)Brand\";v=99, \"Google Chrome\";v=124, \"Chromium\";v=124",
                    )
                    .header("sec-ch-ua-mobile", "?0")
                    .header("sec-ch-ua-platform", "\"Linux\"")
                    .header("dnt", "1")
                    .send()
                    .await
                    .context("failed to load Spotify home page")?;

                if !res.status().is_success() {
                    return Err(anyhow!(
                        "failed to preload Spotify home page (status {})",
                        res.status()
                    ));
                }

                Ok(())
            })
            .await
            .map(|_| ())
    }

    async fn generate_totp(&self) -> Result<(String, i64)> {
        let response = self
            .http
            .get(self.endpoints.server_time())
            .header(reqwest::header::COOKIE, self.cookie_header())
            .header("app-platform", "WebPlayer")
            .header("spotify-app-version", "1.2.31.0")
            .header(reqwest::header::REFERER, "https://open.spotify.com/")
            .header("origin", "https://open.spotify.com")
            .header("sec-fetch-site", "same-origin")
            .header("sec-fetch-mode", "cors")
            .header("sec-fetch-dest", "empty")
            .header(
                "sec-ch-ua",
                "\"Not/A)Brand\";v=99, \"Google Chrome\";v=124, \"Chromium\";v=124",
            )
            .header("sec-ch-ua-mobile", "?0")
            .header("sec-ch-ua-platform", "\"Linux\"")
            .header("dnt", "1")
            .send()
            .await
            .context("failed to request Spotify server time")?;

        if !response.status().is_success() {
            return Err(anyhow!(
                "server time request failed with status {}",
                response.status()
            ));
        }

        let payload: ServerTimeResponse = response
            .json()
            .await
            .context("failed to parse server time response")?;

        let server_seconds = payload.server_time as u64;
        let timestamp = payload.server_time;

        let key = totp_secret_bytes();
        let counter = server_seconds / 30;
        let mut mac =
            HmacSha1::new_from_slice(key).context("failed to initialize HMAC for Spotify TOTP")?;
        mac.update(&counter.to_be_bytes());
        let mac_bytes = mac.finalize().into_bytes();
        let offset = (mac_bytes[mac_bytes.len() - 1] & 0x0f) as usize;
        if offset + 4 > mac_bytes.len() {
            return Err(anyhow!("invalid TOTP offset"));
        }

        let binary = ((u32::from(mac_bytes[offset]) & 0x7f) << 24)
            | (u32::from(mac_bytes[offset + 1]) << 16)
            | (u32::from(mac_bytes[offset + 2]) << 8)
            | u32::from(mac_bytes[offset + 3]);
        let code = binary % 1_000_000;

        Ok((format!("{:06}", code), timestamp))
    }

    fn cookie_header(&self) -> String {
        if let Some(raw) = &self.raw_cookie {
            return raw.clone();
        }

        match &self.sp_key {
            Some(sp_key) if !sp_key.is_empty() => {
                format!("sp_dc={}; sp_key={}", self.sp_dc, sp_key)
            }
            _ => format!("sp_dc={}", self.sp_dc),
        }
    }
}

fn playback_from_response(value: CurrentlyPlayingResponse) -> PlaybackState {
    let item = value.item;
    PlaybackState {
        track_id: Some(item.id),
        track_name: item.name,
        artists: item.artists.into_iter().map(|a| a.name).collect(),
        album_name: item.album.map(|a| a.name),
        progress_ms: value.progress_ms.unwrap_or_default(),
        duration_ms: item.duration_ms,
        is_playing: value.is_playing,
    }
}

#[derive(Debug, Deserialize)]
struct CurrentlyPlayingResponse {
    #[serde(default)]
    pub progress_ms: Option<u64>,
    pub is_playing: bool,
    pub item: Track,
}

#[derive(Debug, Deserialize)]
struct Track {
    pub id: String,
    pub name: String,
    pub duration_ms: u64,
    #[serde(default)]
    pub album: Option<Album>,
    pub artists: Vec<Artist>,
}

#[derive(Debug, Deserialize)]
struct Album {
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Deserialize)]
struct Artist {
    pub name: String,
}

#[derive(Debug, Deserialize)]
struct AccessTokenResponse {
    #[serde(rename = "accessToken")]
    pub access_token: String,
    #[serde(rename = "accessTokenExpirationTimestampMs")]
    pub access_token_expiration_timestamp_ms: i64,
}

#[derive(Debug, Deserialize)]
struct ServerTimeResponse {
    #[serde(rename = "serverTime")]
    pub server_time: i64,
}

#[derive(Debug, Deserialize)]
struct LyricsPayload {
    pub lyrics: Option<LyricResponse>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricResponse {
    pub sync_type: String,
    pub lines: Vec<LyricLine>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LyricLine {
    pub start_time_ms: Option<u64>,
    #[serde(default)]
    pub words: String,
    #[serde(default)]
    pub end_time_ms: Option<u64>,
}

#[derive(Debug, Deserialize)]
struct ClientTokenResponse {
    #[serde(rename = "granted_token")]
    pub granted_token: GrantedToken,
}

#[derive(Debug, Deserialize)]
struct GrantedToken {
    pub token: String,
    pub expires_in: u64,
}

#[derive(Debug, Serialize)]
struct ClientTokenRequest {
    #[serde(rename = "client_data")]
    pub client_data: ClientTokenClientData,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "snake_case")]
struct ClientTokenClientData {
    pub client_version: String,
    pub client_id: String,
    pub device_id: String,
    pub platform: String,
    pub app: String,
}

#[derive(Clone)]
struct TimedToken {
    value: String,
    expires_at: Instant,
}

impl TimedToken {
    fn as_valid_string(&self, now: Instant) -> Option<String> {
        if now + Duration::from_secs(30) < self.expires_at {
            Some(self.value.clone())
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::time::{Duration as StdDuration, SystemTime};
    use wiremock::matchers::{method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    fn future_expiration_ms(offset: StdDuration) -> i64 {
        let base = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis() as i64;
        base + offset.as_millis() as i64
    }

    fn test_client(server: &MockServer) -> SpotifyClient {
        SpotifyClient::with_endpoints(
            "cookie-value".to_string(),
            None,
            None,
            Endpoints::from_base(&server.uri()),
        )
        .expect("client")
    }

    #[tokio::test]
    async fn current_playback_parses_response() {
        let server = MockServer::start().await;
        let _home = Mock::given(method("GET"))
            .and(path("/"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount_as_scoped(&server)
            .await;

        let _server_time = Mock::given(method("GET"))
            .and(path("/server-time"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "serverTime": 1_700_000_000
            })))
            .expect(1)
            .mount_as_scoped(&server)
            .await;

        let _access = Mock::given(method("GET"))
            .and(path("/get_access_token"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({
                    "accessToken": "access-token",
                    "accessTokenExpirationTimestampMs": future_expiration_ms(StdDuration::from_secs(3600)),
                })),
            )
            .expect(1)
            .mount_as_scoped(&server)
            .await;

        let _playback = Mock::given(method("GET"))
            .and(path("/v1/me/player/currently-playing"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "is_playing": true,
                "progress_ms": 42000,
                "item": {
                    "id": "track123",
                    "name": "Test Track",
                    "duration_ms": 185000,
                    "artists": [
                        {"name": "Artist One"},
                        {"name": "Artist Two"}
                    ]
                }
            })))
            .expect(1)
            .mount_as_scoped(&server)
            .await;

        let client = test_client(&server);
        let playback = client
            .current_playback()
            .await
            .expect("playback request")
            .expect("payload");

        assert_eq!(playback.track_id.as_deref(), Some("track123"));
        assert_eq!(playback.track_name, "Test Track");
        assert_eq!(playback.artists, vec!["Artist One", "Artist Two"]);
        assert_eq!(playback.progress_ms, 42000);
        assert!(playback.is_playing);
    }

    #[tokio::test]
    async fn lyrics_returns_line_synced_payload() {
        let server = MockServer::start().await;
        let _home = Mock::given(method("GET"))
            .and(path("/"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount_as_scoped(&server)
            .await;

        let _server_time = Mock::given(method("GET"))
            .and(path("/server-time"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "serverTime": 1_700_000_000
            })))
            .expect(1)
            .mount_as_scoped(&server)
            .await;

        let _access = Mock::given(method("GET"))
            .and(path("/get_access_token"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({
                    "accessToken": "access-token",
                    "accessTokenExpirationTimestampMs": future_expiration_ms(StdDuration::from_secs(3600)),
                })),
            )
            .expect(1)
            .mount_as_scoped(&server)
            .await;

        let _client_token = Mock::given(method("POST"))
            .and(path("/clienttoken"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "granted_token": {
                    "token": "client-token",
                    "expires_in": 3600
                }
            })))
            .expect(1)
            .mount_as_scoped(&server)
            .await;

        let track_id = "track123";
        let _lyrics = Mock::given(method("GET"))
            .and(path(format!("/color-lyrics/v2/track/{track_id}")))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "lyrics": {
                    "syncType": "LINE_SYNCED",
                    "lines": [
                        {"startTimeMs": 0, "endTimeMs": 5000, "words": "Hello"},
                        {"startTimeMs": 5000, "endTimeMs": 10000, "words": "World"}
                    ]
                }
            })))
            .expect(1)
            .mount_as_scoped(&server)
            .await;

        let client = test_client(&server);
        let lyrics = client
            .lyrics(track_id)
            .await
            .expect("lyrics request")
            .expect("lyrics body");

        assert_eq!(lyrics.sync_type, "LINE_SYNCED");
        assert_eq!(lyrics.lines.len(), 2);
        assert_eq!(lyrics.lines[0].words, "Hello");
        assert_eq!(lyrics.lines[0].start_time_ms, Some(0));
        assert_eq!(lyrics.lines[1].words, "World");
        assert_eq!(lyrics.lines[1].start_time_ms, Some(5000));
    }

    #[tokio::test]
    async fn lyrics_returns_none_for_missing_track() {
        let server = MockServer::start().await;
        let _home = Mock::given(method("GET"))
            .and(path("/"))
            .respond_with(ResponseTemplate::new(200))
            .expect(1)
            .mount_as_scoped(&server)
            .await;

        let _server_time = Mock::given(method("GET"))
            .and(path("/server-time"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "serverTime": 1_700_000_000
            })))
            .expect(1)
            .mount_as_scoped(&server)
            .await;

        let _access = Mock::given(method("GET"))
            .and(path("/get_access_token"))
            .respond_with(
                ResponseTemplate::new(200).set_body_json(json!({
                    "accessToken": "access-token",
                    "accessTokenExpirationTimestampMs": future_expiration_ms(StdDuration::from_secs(3600)),
                })),
            )
            .expect(1)
            .mount_as_scoped(&server)
            .await;

        let _client_token = Mock::given(method("POST"))
            .and(path("/clienttoken"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "granted_token": {
                    "token": "client-token",
                    "expires_in": 3600
                }
            })))
            .expect(1)
            .mount_as_scoped(&server)
            .await;

        let track_id = "track123";
        let _lyrics = Mock::given(method("GET"))
            .and(path(format!("/color-lyrics/v2/track/{track_id}")))
            .respond_with(ResponseTemplate::new(404))
            .expect(1)
            .mount_as_scoped(&server)
            .await;

        let client = test_client(&server);
        let lyrics = client.lyrics(track_id).await.expect("lyrics request");

        assert!(lyrics.is_none());
    }
}
