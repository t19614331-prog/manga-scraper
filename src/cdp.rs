use futures_util::{SinkExt, StreamExt};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::net::TcpStream;
use tokio::process::{Child, Command};
use tokio::sync::Mutex;
use tokio_tungstenite::{connect_async, tungstenite::Message, MaybeTlsStream, WebSocketStream};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

pub fn find_browser_executable() -> Option<PathBuf> {
    let mut candidates: Vec<PathBuf> = Vec::new();

    if let Ok(pf) = std::env::var("PROGRAMFILES") {
        candidates.push(Path::new(&pf).join(r"Google\Chrome\Application\chrome.exe"));
        candidates.push(Path::new(&pf).join(r"Microsoft\Edge\Application\msedge.exe"));
        candidates.push(Path::new(&pf).join(r"BraveSoftware\Brave-Browser\Application\brave.exe"));
    }
    if let Ok(pfx86) = std::env::var("PROGRAMFILES(X86)") {
        candidates.push(Path::new(&pfx86).join(r"Google\Chrome\Application\chrome.exe"));
        candidates.push(Path::new(&pfx86).join(r"Microsoft\Edge\Application\msedge.exe"));
        candidates.push(Path::new(&pfx86).join(r"BraveSoftware\Brave-Browser\Application\brave.exe"));
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        candidates.push(Path::new(&local).join(r"Google\Chrome\Application\chrome.exe"));
        candidates.push(Path::new(&local).join(r"Microsoft\Edge\Application\msedge.exe"));
        candidates.push(Path::new(&local).join(r"BraveSoftware\Brave-Browser\Application\brave.exe"));

        let pw_dir = Path::new(&local).join("ms-playwright");
        if let Ok(entries) = std::fs::read_dir(pw_dir) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().to_string();
                if name.starts_with("chromium-") {
                    candidates.push(entry.path().join(r"chrome-win\chrome.exe"));
                    candidates.push(entry.path().join(r"chrome-win64\chrome.exe"));
                }
            }
        }
    }

    candidates.into_iter().find(|p| p.exists())
}

pub struct CdpSession {
    child: Child,
    ws: WebSocketStream<MaybeTlsStream<TcpStream>>,
    next_id: u64,
    user_data_dir: PathBuf,
    pub auth_token: Arc<Mutex<Option<String>>>,
}

impl CdpSession {
    pub async fn launch(user_agent: &str, hook_js: &str) -> Result<Self, String> {
        let exe = find_browser_executable().ok_or_else(|| {
            "Không tìm thấy trình duyệt Chrome/Edge/Chromium trên máy. Vui lòng cài Google Chrome hoặc Microsoft Edge.".to_string()
        })?;

        let user_data_dir = std::env::temp_dir().join(format!(
            "yurigarden_cdp_{}_{}",
            std::process::id(),
            chrono::Utc::now().timestamp_millis()
        ));
        let _ = std::fs::create_dir_all(&user_data_dir);

        let mut cmd = Command::new(&exe);
        cmd.args([
            "--headless=new",
            "--remote-debugging-port=0",
            "--disable-blink-features=AutomationControlled",
            "--no-sandbox",
            "--disable-web-security",
            "--allow-running-insecure-content",
            "--disable-gpu",
            "--disable-dev-shm-usage",
            "--window-size=1280,900",
            "--no-first-run",
            "--no-default-browser-check",
        ])
        .arg(format!("--user-data-dir={}", user_data_dir.display()))
        .arg(format!("--user-agent={user_agent}"))
        .arg("about:blank")
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let mut child = cmd
            .spawn()
            .map_err(|e| format!("Không khởi chạy được trình duyệt ({}): {e}", exe.display()))?;

        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| "Không đọc được stderr của trình duyệt".to_string())?;

        let port = tokio::time::timeout(Duration::from_secs(15), async {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(pos) = line.find("ws://127.0.0.1:") {
                    let rest = &line[pos + "ws://127.0.0.1:".len()..];
                    if let Some(slash) = rest.find('/') {
                        if let Ok(p) = rest[..slash].parse::<u16>() {
                            return Ok(p);
                        }
                    }
                }
            }
            Err("Trình duyệt đóng trước khi mở cổng DevTools".to_string())
        })
        .await
        .map_err(|_| "Hết thời gian chờ trình duyệt khởi động".to_string())??;

        let http = reqwest::Client::new();
        let list_url = format!("http://127.0.0.1:{port}/json/list");
        let mut page_ws_url: Option<String> = None;

        for _ in 0..30 {
            if let Ok(res) = http.get(&list_url).send().await {
                if let Ok(list) = res.json::<Value>().await {
                    if let Some(arr) = list.as_array() {
                        if let Some(target) = arr
                            .iter()
                            .find(|t| t.get("type").and_then(Value::as_str) == Some("page"))
                        {
                            if let Some(ws_url) =
                                target.get("webSocketDebuggerUrl").and_then(Value::as_str)
                            {
                                page_ws_url = Some(ws_url.to_string());
                                break;
                            }
                        }
                    }
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        let ws_url = page_ws_url.ok_or_else(|| "Không lấy được WebSocket CDP URL".to_string())?;
        let (ws, _) = connect_async(&ws_url)
            .await
            .map_err(|e| format!("Kết nối CDP WebSocket thất bại: {e}"))?;

        let mut session = Self {
            child,
            ws,
            next_id: 1,
            user_data_dir,
            auth_token: Arc::new(Mutex::new(None)),
        };

        let _ = session.send_cmd("Page.enable", json!({})).await;
        let _ = session.send_cmd("Runtime.enable", json!({})).await;
        let _ = session.send_cmd("Network.enable", json!({})).await;

        let _ = session
            .send_cmd(
                "Page.addScriptToEvaluateOnNewDocument",
                json!({ "source": "Object.defineProperty(navigator, 'webdriver', { get: () => undefined });" }),
            )
            .await;

        if !hook_js.is_empty() {
            let _ = session
                .send_cmd(
                    "Page.addScriptToEvaluateOnNewDocument",
                    json!({ "source": hook_js }),
                )
                .await;
        }

        Ok(session)
    }

    async fn handle_event(&self, msg: &Value) {
        let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
        if method == "Network.requestWillBeSent" {
            if let Some(headers) = msg
                .pointer("/params/request/headers")
                .and_then(Value::as_object)
            {
                for (k, v) in headers {
                    if k.eq_ignore_ascii_case("authorization") {
                        if let Some(val) = v.as_str() {
                            if let Some(tok) = val.strip_prefix("Bearer ") {
                                let t = tok.trim();
                                if !t.is_empty() && t != "undefined" && t.len() > 20 {
                                    let mut guard = self.auth_token.lock().await;
                                    *guard = Some(t.to_string());
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    pub async fn send_cmd(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let payload = json!({
            "id": id,
            "method": method,
            "params": params,
        });

        self.ws
            .send(Message::Text(payload.to_string()))
            .await
            .map_err(|e| format!("CDP send error ({method}): {e}"))?;

        tokio::time::timeout(Duration::from_secs(20), async {
            while let Some(frame) = self.ws.next().await {
                let msg = frame.map_err(|e| format!("CDP recv error: {e}"))?;
                if let Message::Text(text) = msg {
                    if let Ok(val) = serde_json::from_str::<Value>(&text) {
                        if val.get("id").and_then(Value::as_u64) == Some(id) {
                            if let Some(err) = val.get("error") {
                                return Err(format!("CDP error ({method}): {err}"));
                            }
                            return Ok(val.get("result").cloned().unwrap_or(Value::Null));
                        } else {
                            self.handle_event(&val).await;
                        }
                    }
                }
            }
            Err("CDP WebSocket đã đóng".to_string())
        })
        .await
        .map_err(|_| format!("CDP timeout ({method})"))?
    }

    pub async fn pump_events(&mut self, wait_ms: u64) {
        let deadline = tokio::time::Instant::now() + Duration::from_millis(wait_ms);
        loop {
            let now = tokio::time::Instant::now();
            if now >= deadline {
                break;
            }
            let remaining = deadline - now;
            match tokio::time::timeout(remaining, self.ws.next()).await {
                Ok(Some(Ok(Message::Text(text)))) => {
                    if let Ok(val) = serde_json::from_str::<Value>(&text) {
                        self.handle_event(&val).await;
                    }
                }
                _ => break,
            }
        }
    }

    pub async fn navigate(&mut self, url: &str) -> Result<(), String> {
        let _ = self.send_cmd("Page.navigate", json!({ "url": url })).await?;
        Ok(())
    }

    pub async fn eval_json(&mut self, expression: &str) -> Result<Value, String> {
        let res = self
            .send_cmd(
                "Runtime.evaluate",
                json!({
                    "expression": expression,
                    "awaitPromise": true,
                    "returnByValue": true,
                }),
            )
            .await?;

        Ok(res
            .pointer("/result/value")
            .cloned()
            .unwrap_or(Value::Null))
    }

    pub async fn set_extra_headers(&mut self, headers: Value) {
        let _ = self
            .send_cmd("Network.setExtraHTTPHeaders", json!({ "headers": headers }))
            .await;
    }

    pub async fn close(mut self) {
        let _ = self.child.kill().await;
        let _ = self.child.wait().await;
        let _ = std::fs::remove_dir_all(&self.user_data_dir);
    }
}

impl Drop for CdpSession {
    fn drop(&mut self) {
        let _ = self.child.start_kill();
    }
}
