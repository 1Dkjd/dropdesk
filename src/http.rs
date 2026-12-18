//! Thin blocking HTTP wrapper over ureq (Windows SChannel for TLS: no extra TLS library in the binary).

use serde_json::Value;
use std::time::Duration;

pub type Headers = Vec<(String, String)>;

pub struct Resp {
    pub status: u16,
    pub body: String,
    pub cookies: Vec<String>,
}

impl Resp {
    pub fn json(&self) -> Option<Value> {
        serde_json::from_str(&self.body).ok()
    }
}

pub enum Body<'a> {
    None,
    Json(&'a Value),
    Form(&'a [(&'a str, &'a str)]),
}

#[derive(Clone)]
pub struct Http {
    agent: ureq::Agent,
}

impl Default for Http {
    fn default() -> Self {
        Self::new()
    }
}

impl Http {
    pub fn new() -> Self {
        let b = ureq::AgentBuilder::new()
            .timeout_connect(Duration::from_secs(10))
            .timeout(Duration::from_secs(30))
            .max_idle_connections(4)
            .max_idle_connections_per_host(2);
        Http { agent: b.build() }
    }

    pub fn get(&self, url: &str, h: &Headers) -> Result<Resp, String> {
        self.send(self.agent.get(url), h, Body::None)
    }

    /// Raw body bytes (images), capped so a bad URL can't eat memory.
    pub fn get_bytes(&self, url: &str) -> Result<Vec<u8>, String> {
        use std::io::Read;
        let resp = self.agent.get(url).call().map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        resp.into_reader().take(4 * 1024 * 1024).read_to_end(&mut buf).map_err(|e| e.to_string())?;
        Ok(buf)
    }

    /// A larger download (an update), with a long timeout and a size cap.
    pub fn download(&self, url: &str, cap: u64) -> Result<Vec<u8>, String> {
        use std::io::Read;
        let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout(Duration::from_secs(300)).build();
        let resp = agent.get(url).set("User-Agent", "dropdesk").call().map_err(|e| e.to_string())?;
        let mut buf = Vec::new();
        resp.into_reader().take(cap + 1).read_to_end(&mut buf).map_err(|e| e.to_string())?;
        if buf.len() as u64 > cap {
            return Err("download too large".into());
        }
        Ok(buf)
    }

    /// POST for secret URLs (webhooks): the address and body are never logged and errors are reduced to a
    /// status code, because ureq's own messages repeat the URL.
    pub fn post_quiet(&self, url: &str, body: &Value) -> Result<u16, String> {
        let host = url.trim_start_matches("https://").trim_start_matches("http://").split('/').next().unwrap_or("").to_string();
        let r = match self.agent.post(url).send_json(body.clone()) {
            Ok(resp) => Ok(resp.status()),
            Err(ureq::Error::Status(c, _)) => Err(format!("HTTP {c}")),
            Err(_) => Err("network error".to_string()),
        };
        crate::dlog!("POST {host}/<webhook> -> {}", match &r { Ok(s) => s.to_string(), Err(e) => e.clone() });
        r
    }

    pub fn head(&self, url: &str, h: &Headers) -> Result<Resp, String> {
        self.send(self.agent.head(url), h, Body::None)
    }

    pub fn post(&self, url: &str, h: &Headers, body: Body) -> Result<Resp, String> {
        self.send(self.agent.post(url), h, body)
    }

    fn send(&self, mut req: ureq::Request, h: &Headers, body: Body) -> Result<Resp, String> {
        for (k, v) in h {
            req = req.set(k, v);
        }
        let what = format!("{} {}{}", req.method(), short_url(req.url()), describe(&body));
        let secret = req.url().contains("/oauth2/");
        let t0 = std::time::Instant::now();
        let r = match body {
            Body::None => req.call(),
            Body::Json(v) => req.send_json(v),
            Body::Form(f) => req.send_form(f),
        };
        let res = match r {
            Ok(resp) => finish(resp),
            // 4xx/5xx still carry a body we want (e.g. `authorization_pending`)
            Err(ureq::Error::Status(_, resp)) => finish(resp),
            Err(e) => Err(e.to_string()),
        };
        let ms = t0.elapsed().as_millis();
        match &res {
            // short bodies are usually an error message; log them (never from auth endpoints)
            Ok(r) if r.status < 400 && r.body.len() < 400 && !secret => crate::dlog!("{what} -> {} {ms}ms {}B {}", r.status, r.body.len(), r.body),
            Ok(r) if r.status < 400 => crate::dlog!("{what} -> {} {ms}ms {}B", r.status, r.body.len()),
            Ok(r) => {
                let b: String = if secret { String::new() } else { r.body.chars().take(200).collect() };
                crate::dlog!("{what} -> {} {ms}ms {}B {b}", r.status, r.body.len())
            }
            Err(e) => crate::dlog!("{what} -> FAILED {ms}ms {e}"),
        }
        res
    }
}

fn finish(resp: ureq::Response) -> Result<Resp, String> {
    let status = resp.status();
    let cookies = resp.all("set-cookie").iter().map(|s| s.to_string()).collect();
    let body = resp.into_string().map_err(|e| e.to_string())?;
    Ok(Resp { status, body, cookies })
}

pub fn hdr(pairs: &[(&str, &str)]) -> Headers {
    pairs.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// Host and path only: query strings can carry tokens.
fn short_url(u: &str) -> String {
    // stream playlist/segment paths carry signed tokens, so keep only a short prefix
    let u = u.trim_start_matches("https://").trim_start_matches("http://").split('?').next().unwrap_or("");
    if u.chars().count() > 48 { format!("{}...", u.chars().take(40).collect::<String>()) } else { u.to_string() }
}

/// For GraphQL posts: which operations, so a batch of 20 reads as "VideoPlayerStreamInfoOverlayChannel x20".
fn describe(b: &Body) -> String {
    let Body::Json(v) = b else { return String::new() };
    let ops: Vec<&str> = match v {
        serde_json::Value::Array(a) => a.iter().filter_map(|o| o["operationName"].as_str()).collect(),
        o => o["operationName"].as_str().into_iter().collect(),
    };
    let Some(first) = ops.first() else { return String::new() };
    if ops.len() > 1 { format!(" [{first} x{}]", ops.len()) } else { format!(" [{first}]") }
}
