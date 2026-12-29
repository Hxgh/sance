#![allow(dead_code)]
use sha2::{Digest, Sha256};
pub fn translation_input_hash(text: &str) -> String {
    format!("{:x}", Sha256::digest(text.as_bytes()))
}
pub fn config_profile_hash(cfg: &TranslateConfig) -> String {
    translation_input_hash(&serde_json::to_string(cfg).expect("serializable translation config"))
}
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CustomTranslateKind {
    #[default]
    None,
    OpenAiCompatible,
    Deepl,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TranslatePriority {
    #[default]
    Auto,
    PreferMymemory,
    PreferCustom,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct TranslateProviderStatus {
    pub id: String,
    pub cooldown_secs: u64,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct TranslateConfig {
    pub free_chain_enabled: bool,
    pub custom_kind: CustomTranslateKind,
    pub custom_endpoint: String,
    #[serde(default)]
    pub libre_endpoint: String,
    #[serde(default)]
    pub target_lang: String,
    #[serde(default)]
    pub priority: TranslatePriority,
    #[serde(default)]
    pub custom_model: String,
    pub has_custom_key: bool,
}

impl TranslateConfig {
    pub fn default_keyless() -> Self {
        Self {
            free_chain_enabled: true,
            custom_kind: CustomTranslateKind::None,
            custom_endpoint: String::new(),
            has_custom_key: false,
            ..Default::default()
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct TranslateRequest {
    pub text: String,
    pub source_lang: Option<String>,
    pub target_lang: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[allow(dead_code)]
pub struct TranslateResponse {
    pub text: String,
    pub provider: String,
    pub cached: bool,
}

fn loopback(url: &reqwest::Url) -> bool {
    matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"))
}
pub fn validate_endpoint(endpoint: &str) -> Result<String, String> {
    let s = endpoint.trim();
    let invalid = || "invalid_endpoint".to_string();
    let url = reqwest::Url::parse(s).map_err(|_| invalid())?;
    let authority = s
        .split_once("://")
        .ok_or_else(invalid)?
        .1
        .split(['/', '?', '#'])
        .next()
        .ok_or_else(invalid)?;
    if authority.is_empty()
        || authority.contains('@')
        || s.contains('\\')
        || s.chars().any(char::is_control)
        || url.fragment().is_some()
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(invalid());
    }
    if url.scheme() == "http" {
        let raw = authority
            .strip_suffix(&format!(
                ":{}",
                url.port_or_known_default().unwrap_or_default()
            ))
            .unwrap_or(authority);
        if !loopback(&url) || !raw.eq_ignore_ascii_case(url.host_str().unwrap_or_default()) {
            return Err(invalid());
        }
    } else if url.scheme() != "https" {
        return Err(invalid());
    }
    Ok(url.to_string())
}
use reqwest::{Client, RequestBuilder, Url};
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

pub fn detect_source_and_target(
    text: &str,
    configured_target: &str,
    ui_locale: &str,
) -> (String, String) {
    let letters = text.chars().filter(|c| c.is_alphabetic()).count();
    let han = text
        .chars()
        .filter(|c| matches!(c,'㐀'..='鿿'|'豈'..='﫿'))
        .count();
    let chinese = han > 0 && han * 4 >= letters;
    let source = if chinese { "zh-CN" } else { "en" };
    let target = match configured_target.trim() {
        "" | "auto" if chinese => "en",
        "" | "auto"
            if ui_locale.is_empty()
                || ui_locale.starts_with("en")
                || ui_locale.starts_with("zh") =>
        {
            "zh-CN"
        }
        "" | "auto" => ui_locale,
        other => other,
    };
    (source.into(), target.into())
}
fn chunks_max(mut text: &str, max_bytes: usize) -> Vec<&str> {
    let mut out = Vec::new();
    while text.len() > max_bytes {
        let mut end = max_bytes;
        while !text.is_char_boundary(end) {
            end -= 1
        }
        if let Some((i, c)) = text[..end]
            .rmatch_indices(['\n', '。', '！', '？', '.', '!', '?', ' '])
            .next()
        {
            end = i + c.len()
        }
        out.push(&text[..end]);
        text = &text[end..];
    }
    if !text.is_empty() {
        out.push(text)
    }
    out
}
fn chunks(text: &str) -> Vec<&str> {
    chunks_max(text, 500)
}

#[derive(Default)]
struct CircuitState {
    failures: u8,
    until: Option<Instant>,
}
pub struct TranslateEngine {
    normal: Client,
    local: Client,
    circuits: Mutex<HashMap<String, CircuitState>>,
    google: String,
    mymemory: String,
}
#[derive(Debug)]
enum Failure {
    Network,
    Cooldown(u64),
    Invalid,
}
impl TranslateEngine {
    pub fn new() -> Result<Self, String> {
        let mut roots = rustls::RootCertStore {
            roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
        };
        let _ = roots.add_parsable_certificates(rustls_native_certs::load_native_certs().certs);
        #[allow(deprecated)]
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .map_err(|e| e.to_string())?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let builder = || {
            Client::builder()
                .use_preconfigured_tls(tls.clone())
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(Duration::from_secs(3))
                .timeout(Duration::from_secs(8))
        };
        Ok(Self {
            normal: builder().build().map_err(|e| e.to_string())?,
            local: builder().no_proxy().build().map_err(|e| e.to_string())?,
            circuits: Mutex::default(),
            google: "https://translate.googleapis.com/translate_a/single".into(),
            mymemory: "https://api.mymemory.translated.net/get".into(),
        })
    }
    fn client(&self, url: &Url) -> &Client {
        if loopback(url) {
            &self.local
        } else {
            &self.normal
        }
    }
    fn available(&self, name: &str) -> bool {
        self.circuits
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(name)
            .and_then(|s| s.until)
            .is_none_or(|t| t <= Instant::now())
    }
    fn record(&self, name: &str, failure: Option<&Failure>) {
        let mut map = self.circuits.lock().unwrap_or_else(|e| e.into_inner());
        let state = map.entry(name.into()).or_default();
        if state.until.is_some_and(|t| t > Instant::now()) {
            return;
        }
        let seconds = match failure {
            Some(Failure::Cooldown(secs)) => *secs,
            Some(Failure::Network) => {
                state.failures += 1;
                if state.failures < 3 {
                    return;
                }
                120
            }
            _ => {
                *state = CircuitState::default();
                return;
            }
        };
        state.failures = 0;
        state.until = Instant::now()
            .checked_add(Duration::from_secs(seconds.max(1)))
            .or_else(|| Some(Instant::now() + Duration::from_secs(900)));
    }
    async fn send(request: RequestBuilder) -> Result<Value, Failure> {
        let mut res = request.send().await.map_err(|_| Failure::Network)?;
        let status = res.status();
        let retry = res
            .headers()
            .get("retry-after")
            .and_then(|v| v.to_str().ok()?.parse().ok())
            .unwrap_or(900);
        if matches!(status.as_u16(), 403 | 429 | 456)
            || res
                .headers()
                .get("content-type")
                .is_some_and(|v| v.as_bytes().starts_with(b"text/html"))
        {
            return Err(Failure::Cooldown(retry));
        }
        let mut body = Vec::new();
        while let Some(chunk) = res.chunk().await.map_err(|_| Failure::Network)? {
            if body.len() + chunk.len() > 2_097_152 {
                return Err(Failure::Invalid);
            }
            body.extend_from_slice(&chunk);
        }
        let raw = String::from_utf8_lossy(&body);
        if raw.trim_start().starts_with('<') {
            return Err(Failure::Cooldown(retry));
        }
        let val: Value = serde_json::from_slice(&body).map_err(|_| Failure::Invalid)?;
        let msg = format!(
            "{} {} {}",
            val["error"], val["responseDetails"], val["message"]
        )
        .to_lowercase();
        if val["quotaFinished"] == true
            || matches!(val["responseStatus"].as_u64(), Some(403 | 429 | 456))
            || [
                "quota",
                "rate limit",
                "too many requests",
                "captcha",
                "daily limit",
            ]
            .iter()
            .any(|m| msg.contains(m))
        {
            return Err(Failure::Cooldown(retry));
        }
        if !status.is_success() {
            return Err(Failure::Invalid);
        }
        Ok(val)
    }
    async fn provider(
        &self,
        name: &str,
        cfg: &TranslateConfig,
        req: &TranslateRequest,
        key: Option<&str>,
    ) -> Result<String, Failure> {
        let source = req.source_lang.as_deref().unwrap_or("auto");
        let target = &req.target_lang;
        let endpoint = match name {
            "google" => &self.google,
            "mymemory" => &self.mymemory,
            "libretranslate" => &cfg.libre_endpoint,
            _ => &cfg.custom_endpoint,
        };
        let mut url = Url::parse(&validate_endpoint(endpoint).map_err(|_| Failure::Invalid)?)
            .map_err(|_| Failure::Invalid)?;
        let client = self.client(&url);
        if name == "google" {
            let sl = if source.is_empty() { "auto" } else { source };
            let mut text = String::new();
            for chunk in chunks_max(&req.text, 1600) {
                let mut part = url.clone();
                part.query_pairs_mut()
                    .append_pair("client", "gtx")
                    .append_pair("sl", sl)
                    .append_pair("tl", target)
                    .append_pair("dt", "t")
                    .append_pair("q", chunk);
                let data = Self::send(client.get(part)).await?;
                let segments = data
                    .as_array()
                    .and_then(|arr| arr.first())
                    .and_then(Value::as_array)
                    .ok_or(Failure::Invalid)?;
                let mut part_text = String::new();
                for seg in segments {
                    if let Some(s) = seg
                        .as_array()
                        .and_then(|a| a.first())
                        .and_then(Value::as_str)
                    {
                        part_text.push_str(s);
                    }
                }
                if part_text.trim().is_empty() {
                    return Err(Failure::Invalid);
                }
                text.push_str(&part_text);
            }
            return Ok(text);
        }
        if name == "mymemory" {
            if source.is_empty() || source == "auto" {
                return Err(Failure::Invalid);
            }
            let mut text = String::new();
            for chunk in chunks(&req.text) {
                let mut part = url.clone();
                part.query_pairs_mut()
                    .append_pair("q", chunk)
                    .append_pair("langpair", &format!("{source}|{target}"));
                let data = Self::send(client.get(part)).await?;
                if data["responseStatus"].as_u64().is_some_and(|v| v != 200) {
                    return Err(Failure::Invalid);
                }
                let translated = data["responseData"]["translatedText"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .ok_or(Failure::Invalid)?;
                if translated
                    .to_ascii_uppercase()
                    .starts_with("MYMEMORY WARNING:")
                {
                    return Err(Failure::Cooldown(900));
                }
                text.push_str(translated)
            }
            return Ok(text);
        }
        let path = url.path().trim_end_matches('/');
        let suffix = match name {
            "libretranslate" => "/translate",
            "deepl" if path.ends_with("/v2") => "/translate",
            "deepl" => "/v2/translate",
            _ if path.is_empty() => "/v1/chat/completions",
            _ => "/chat/completions",
        };
        if !path.ends_with(suffix) {
            url.set_path(&format!("{path}{suffix}"))
        }
        let post = client.post(url);
        let (request, pointer) = match name {
            "libretranslate" => {
                let body = json!({
                    "q": req.text,
                    "source": source.split('-').next(),
                    "target": target.split('-').next(),
                    "format": "text"
                });
                (post.json(&body), "/translatedText")
            }
            "deepl" => {
                let auth = format!("DeepL-Auth-Key {}", key.ok_or(Failure::Invalid)?);
                let lang = if target.starts_with("zh") {
                    "ZH".into()
                } else {
                    target.to_ascii_uppercase()
                };
                let body = json!({"text": [req.text], "target_lang": lang});
                (
                    post.header("Authorization", auth).json(&body),
                    "/translations/0/text",
                )
            }
            _ => {
                let model = if cfg.custom_model.trim().is_empty() {
                    "gpt-4o-mini"
                } else {
                    cfg.custom_model.trim()
                };
                let body = json!({
                    "model": model,
                    "messages": [
                        {"role": "system", "content": format!("Translate into {target}. Return only the translation.")},
                        {"role": "user", "content": req.text}
                    ]
                });
                (
                    post.bearer_auth(key.ok_or(Failure::Invalid)?).json(&body),
                    "/choices/0/message/content",
                )
            }
        };
        Self::send(request)
            .await?
            .pointer(pointer)
            .and_then(Value::as_str)
            .filter(|s| !s.trim().is_empty())
            .map(str::to_owned)
            .ok_or(Failure::Invalid)
    }
    fn ordered_providers(cfg: &TranslateConfig, has_key: bool) -> Vec<&'static str> {
        let custom = if has_key {
            match cfg.custom_kind {
                CustomTranslateKind::OpenAiCompatible => Some("openai_compatible"),
                CustomTranslateKind::Deepl => Some("deepl"),
                CustomTranslateKind::None => None,
            }
        } else {
            None
        };
        let mut free = Vec::new();
        if cfg.free_chain_enabled {
            match cfg.priority {
                TranslatePriority::PreferMymemory => {
                    free.push("mymemory");
                    free.push("google");
                }
                _ => {
                    free.push("google");
                    free.push("mymemory");
                }
            }
            if !cfg.libre_endpoint.is_empty() {
                free.push("libretranslate");
            }
        }
        let mut providers = Vec::new();
        if cfg.priority == TranslatePriority::PreferCustom {
            if let Some(c) = custom {
                providers.push(c);
            }
            providers.extend(free);
        } else {
            providers.extend(free);
            if let Some(c) = custom {
                providers.push(c);
            }
        }
        providers
    }
    pub fn chain_status(&self, cfg: &TranslateConfig) -> Vec<TranslateProviderStatus> {
        let now = Instant::now();
        let circuits = self.circuits.lock().unwrap_or_else(|e| e.into_inner());
        Self::ordered_providers(cfg, cfg.has_custom_key)
            .into_iter()
            .map(|id| {
                let cooldown_secs = circuits
                    .get(id)
                    .and_then(|s| s.until)
                    .and_then(|t| t.checked_duration_since(now))
                    .map(|d| d.as_secs())
                    .unwrap_or(0);
                TranslateProviderStatus {
                    id: id.into(),
                    cooldown_secs,
                }
            })
            .collect()
    }
    pub async fn translate(
        &self,
        cfg: &TranslateConfig,
        req: &TranslateRequest,
        key: Option<&str>,
        exclude_providers: &[String],
    ) -> Result<TranslateResponse, String> {
        if req.text.trim().is_empty() || req.target_lang.is_empty() {
            return Err("invalid_translation_request".into());
        }
        let providers = Self::ordered_providers(cfg, key.is_some_and(|v| !v.is_empty()));
        for provider in providers {
            if exclude_providers.iter().any(|s| s == provider) || !self.available(provider) {
                continue;
            }
            let result = self.provider(provider, cfg, req, key).await;
            self.record(provider, result.as_ref().err());
            if let Ok(text) = result {
                return Ok(TranslateResponse {
                    text,
                    provider: provider.into(),
                    cached: false,
                });
            }
        }
        Err("translation_unavailable".into())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    #[test]
    fn default_config_uses_keyless_chain() {
        let cfg = TranslateConfig::default_keyless();
        assert!(cfg.free_chain_enabled);
        assert_eq!(cfg.custom_kind, CustomTranslateKind::None);
        assert!(!cfg.has_custom_key);
        assert_eq!(detect_source_and_target("你好", "auto", "zh-CN").1, "en");
        assert_eq!(detect_source_and_target("Hello", "", "en").1, "zh-CN");
        for bad in [
            "http://localhost.invalid",
            "http://localhost@evil.test",
            "http://127.1",
            "http://2130706433",
            "https://a@b.test",
            "https://@b.test",
            "https://a.test/#x",
            "file:///tmp",
        ] {
            assert!(validate_endpoint(bad).is_err(), "{bad}")
        }
        for good in [
            "https://example.com",
            "http://localhost:123",
            "http://[::1]:123",
            "http://127.0.0.1",
        ] {
            assert!(validate_endpoint(good).is_ok())
        }
    }
    async fn fixture(
        status: u16,
        body: &'static str,
        count: usize,
    ) -> (String, tokio::task::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let task = tokio::spawn(async move {
            let mut requests = vec![];
            for _ in 0..count {
                let (mut sock, _) = listener.accept().await.unwrap();
                let mut buffer = vec![0; 8192];
                let mut size = 0;
                loop {
                    let n = sock.read(&mut buffer[size..]).await.unwrap();
                    assert!(n > 0);
                    size += n;
                    let raw = String::from_utf8_lossy(&buffer[..size]);
                    if let Some((headers, data)) = raw.split_once("\r\n\r\n") {
                        let len = headers
                            .lines()
                            .find_map(|h| {
                                h.to_lowercase()
                                    .strip_prefix("content-length: ")?
                                    .parse::<usize>()
                                    .ok()
                            })
                            .unwrap_or_default();
                        if data.len() >= len {
                            requests.push(raw.into_owned());
                            break;
                        }
                    }
                }
                sock.write_all(format!("HTTP/1.1 {status} Test\r\nRetry-After: 90\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len()).as_bytes()).await.unwrap();
            }
            requests
        });
        (url, task)
    }
    fn request() -> TranslateRequest {
        TranslateRequest {
            text: "hello".into(),
            source_lang: Some("en".into()),
            target_lang: "zh-CN".into(),
        }
    }
    #[tokio::test]
    async fn google_gtx_parses_segments_and_falls_back_to_mymemory() {
        let mut engine = TranslateEngine::new().unwrap();
        let (g_url, g_task) = fixture(
            200,
            r#"[[["开放人工智能 | ","OpenAI | ",null,null,3],["研究与部署","Research & Deployment",null,null,3]],null,"en"]"#,
            1,
        )
        .await;
        engine.google = g_url;
        engine.mymemory = "http://localhost:1".into();
        let res = engine
            .translate(&TranslateConfig::default_keyless(), &request(), None, &[])
            .await
            .unwrap();
        assert_eq!(res.provider, "google");
        assert_eq!(res.text, "开放人工智能 | 研究与部署");
        assert_eq!(g_task.await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn chunked() {
        let mut engine = TranslateEngine::new().unwrap();
        engine.google = "http://localhost:1".into();
        let (url, task) = fixture(200, r#"{"responseData":{"translatedText":"OK"}}"#, 2).await;
        engine.mymemory = url;
        let mut req = request();
        req.text = "文".repeat(200);
        assert_eq!(
            engine
                .translate(
                    &TranslateConfig::default_keyless(),
                    &req,
                    None,
                    &["google".into()]
                )
                .await
                .unwrap()
                .text,
            "OKOK"
        );
        let mut combined = String::new();
        for raw in task.await.unwrap() {
            let url = Url::parse(&format!(
                "http://localhost{}",
                raw.split_whitespace().nth(1).unwrap()
            ))
            .unwrap();
            let pairs: HashMap<_, _> = url.query_pairs().collect();
            assert!(pairs["q"].len() <= 500);
            combined.push_str(&pairs["q"]);
        }
        assert_eq!(combined, req.text)
    }
    #[tokio::test]
    async fn breaker() {
        for (status, body) in [
            (429, ""),
            (200, "<html>challenge</html>"),
            (200, r#"{"quotaFinished":true}"#),
        ] {
            let mut engine = TranslateEngine::new().unwrap();
            engine.google = "http://localhost:1".into();
            let (url, task) = fixture(status, body, 1).await;
            engine.mymemory = url;
            let cfg = TranslateConfig::default_keyless();
            assert!(
                engine
                    .translate(&cfg, &request(), None, &["google".into()])
                    .await
                    .is_err()
            );
            task.await.unwrap();
            assert!(!engine.available("mymemory"));
            assert!(
                engine
                    .translate(&cfg, &request(), None, &["google".into()])
                    .await
                    .is_err()
            );
            assert!(!engine.available("mymemory"));
        }
    }
    #[tokio::test]
    async fn fallback_after_rate_limit() {
        let mut engine = TranslateEngine::new().unwrap();
        engine.google = "http://localhost:1".into();
        let (url, limited) = fixture(429, "", 1).await;
        engine.mymemory = url;
        let (url, success) = fixture(200, r#"{"translatedText":"fallback"}"#, 2).await;
        let cfg = TranslateConfig {
            libre_endpoint: url,
            ..TranslateConfig::default_keyless()
        };
        for _ in 0..2 {
            let result = engine
                .translate(&cfg, &request(), None, &["google".into()])
                .await
                .unwrap();
            assert_eq!(result.provider, "libretranslate");
            assert_eq!(result.text, "fallback");
        }
        assert_eq!(limited.await.unwrap().len(), 1);
        assert_eq!(success.await.unwrap().len(), 2);
        assert!(!engine.available("mymemory"));
    }

    #[tokio::test]
    async fn providers() {
        let mut engine = TranslateEngine::new().unwrap();
        engine.google = "http://localhost:1".into();
        engine.mymemory = "http://localhost:1".into();
        let (url, task) = fixture(200, r#"{"translatedText":"ok"}"#, 1).await;
        let mut cfg = TranslateConfig {
            libre_endpoint: url,
            ..TranslateConfig::default_keyless()
        };
        assert_eq!(
            engine
                .translate(
                    &cfg,
                    &request(),
                    None,
                    &["google".into(), "mymemory".into()]
                )
                .await
                .unwrap()
                .provider,
            "libretranslate"
        );
        assert!(!engine.circuits.lock().unwrap().contains_key("mymemory"));
        assert!(task.await.unwrap()[0].starts_with("POST /translate "));
        cfg.free_chain_enabled = false;
        for (kind, body, path, auth) in [
            (
                CustomTranslateKind::OpenAiCompatible,
                r#"{"choices":[{"message":{"content":"ok"}}]}"#,
                "/v1/chat/completions",
                "Bearer",
            ),
            (
                CustomTranslateKind::Deepl,
                r#"{"translations":[{"text":"ok"}]}"#,
                "/v2/translate",
                "DeepL-Auth-Key",
            ),
        ] {
            let (url, task) = fixture(200, body, 1).await;
            cfg.custom_endpoint = url;
            cfg.custom_kind = kind;
            assert_eq!(
                engine
                    .translate(&cfg, &request(), Some("fixture"), &[])
                    .await
                    .unwrap()
                    .text,
                "ok"
            );
            let requests = task.await.unwrap();
            assert!(requests[0].starts_with(&format!("POST {path} ")));
            assert!(requests[0].contains(&format!("{auth} fixture")));
            if kind == CustomTranslateKind::OpenAiCompatible {
                assert!(requests[0].contains("\"model\":\"gpt-4o-mini\""));
            }
        }
        let encoded = serde_json::to_value(TranslateConfig {
            custom_model: "  my-model  ".into(),
            ..TranslateConfig::default_keyless()
        })
        .unwrap();
        assert_eq!(encoded["custom_model"], "  my-model  ");
        let (url, task) = fixture(200, r#"{"choices":[{"message":{"content":"ok"}}]}"#, 1).await;
        cfg.custom_kind = CustomTranslateKind::OpenAiCompatible;
        cfg.custom_endpoint = url;
        cfg.custom_model = "  my-model  ".into();
        engine
            .translate(&cfg, &request(), Some("fixture"), &[])
            .await
            .unwrap();
        assert!(task.await.unwrap()[0].contains("\"model\":\"my-model\""));
        for _ in 0..3 {
            engine.record("mymemory", Some(&Failure::Network))
        }
        assert!(!engine.available("mymemory"))
    }
}
