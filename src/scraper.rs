use crate::cdp::CdpSession;
use crate::config::{self, AccountConfig};
use crate::descrambler;
use regex::Regex;
use reqwest::header::{HeaderMap, HeaderValue, ACCEPT, AUTHORIZATION, ORIGIN, REFERER, USER_AGENT};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::Semaphore;

#[derive(Clone, Debug)]
pub struct ChapterInfo {
    pub id: i64,
    pub order: String,
    pub name: String,
    pub display: String,
}

#[derive(Clone, Debug)]
pub struct VerifiedManga {
    pub comic_id: i64,
    pub target_chap_id: Option<i64>,
    pub title: String,
    pub cover_url: String,
    pub chapters: Vec<ChapterInfo>,
}

#[derive(Clone, Debug)]
struct PageItem {
    url: String,
    key: String,
}

pub fn parse_manga_url(url_str: &str) -> (Option<i64>, Option<i64>) {
    let s = url_str.trim();
    if let Ok(re) = Regex::new(r"/comic/(\d+)(?:/(\d+))?") {
        if let Some(caps) = re.captures(s) {
            let comic_id = caps.get(1).and_then(|m| m.as_str().parse::<i64>().ok());
            let chap_id = caps.get(2).and_then(|m| m.as_str().parse::<i64>().ok());
            return (comic_id, chap_id);
        }
    }
    if let Ok(id) = s.parse::<i64>() {
        return (Some(id), None);
    }
    (None, None)
}

fn sanitize_filename(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-'))
        .collect::<String>()
        .trim()
        .replace(' ', "_")
}

fn build_http_client(user_agent: &str) -> Result<reqwest::Client, String> {
    let mut headers = HeaderMap::new();
    if let Ok(ua) = HeaderValue::from_str(user_agent) {
        headers.insert(USER_AGENT, ua);
    }
    reqwest::Client::builder()
        .default_headers(headers)
        .pool_max_idle_per_host(50)
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| format!("Lỗi tạo HTTP client: {e}"))
}

async fn login_with_cdp(
    cdp: &mut CdpSession,
    email: &str,
    password: &str,
) -> Result<Option<String>, String> {
    let base_url = config::base_url();

    cdp.navigate(&format!("{base_url}/login")).await?;

    for _ in 0..40 {
        let ready = cdp
            .eval_json("Boolean(document.querySelector(\"input[name='email']\"))")
            .await
            .unwrap_or(Value::Bool(false));
        if ready.as_bool() == Some(true) {
            break;
        }
        cdp.pump_events(150).await;
    }

    let email_json = serde_json::to_string(&email).unwrap_or_default();
    let pass_json = serde_json::to_string(&password).unwrap_or_default();
    let fill_js = format!(
        r#"(() => {{
            const e = document.querySelector("input[name='email']");
            const p = document.querySelector("input[name='password']");
            const b = document.querySelector("button[type='submit']");
            if (!e || !p) return false;
            const setVal = (el, val) => {{
                const setter = Object.getOwnPropertyDescriptor(window.HTMLInputElement.prototype, 'value').set;
                setter.call(el, val);
                el.dispatchEvent(new Event('input', {{ bubbles: true }}));
                el.dispatchEvent(new Event('change', {{ bubbles: true }}));
            }};
            setVal(e, {email_json});
            setVal(p, {pass_json});
            if (b) b.click();
            return true;
        }})()"#
    );
    let _ = cdp.eval_json(&fill_js).await;

    for _ in 0..50 {
        let maybe_tok = {
            let guard = cdp.auth_token.lock().await;
            guard.clone()
        };
        if let Some(tok) = maybe_tok {
            cdp.set_extra_headers(json!({ "Authorization": format!("Bearer {tok}") }))
                .await;
            return Ok(Some(tok));
        }
        cdp.pump_events(100).await;
    }

    Ok(None)
}

pub async fn verify_login(account: &AccountConfig) -> Result<(), String> {
    let ua = config::default_user_agent();
    let mut cdp = CdpSession::launch(&ua, "").await?;
    let res = login_with_cdp(&mut cdp, &account.email, &account.password).await;
    cdp.close().await;
    match res {
        Ok(Some(_)) => Ok(()),
        Ok(None) => Err("Sai email/mat khau hoac khong lay duoc token.".to_string()),
        Err(e) => Err(e),
    }
}

pub async fn verify_manga(url_str: &str, account: &AccountConfig) -> Result<VerifiedManga, String> {
    let (Some(comic_id), target_chap_id) = parse_manga_url(url_str) else {
        return Err(
            "Đường dẫn không hợp lệ. Vui lòng thử lại (ví dụ: https://yurigarden.moe/comic/67)"
                .to_string(),
        );
    };

    let ua = config::default_user_agent();
    let base_url = config::base_url();
    let api_url = config::api_url();
    let cdn_prefix = config::cdn_url_prefix();

    let mut cdp = CdpSession::launch(&ua, "").await?;
    let token_res = login_with_cdp(&mut cdp, &account.email, &account.password).await;
    let token = token_res.unwrap_or(None).unwrap_or_default();

    cdp.navigate(&format!("{base_url}/comic/{comic_id}")).await?;
    cdp.pump_events(800).await;

    let fetch_comic_js = format!(
        r#"(async () => {{
            try {{
                const res = await fetch('{api_url}/comics/{comic_id}', {{
                    headers: {{ 'Authorization': 'Bearer {token}' }}
                }});
                if (res.ok) return await res.json();
            }} catch(e) {{}}
            return null;
        }})()"#
    );
    let fetch_chaps_js = format!(
        r#"(async () => {{
            try {{
                const res = await fetch('{api_url}/chapters/comic/{comic_id}', {{
                    headers: {{ 'Authorization': 'Bearer {token}' }}
                }});
                if (res.ok) return await res.json();
            }} catch(e) {{}}
            return [];
        }})()"#
    );

    let comic_info = cdp.eval_json(&fetch_comic_js).await.unwrap_or(Value::Null);
    let raw_chaps = cdp
        .eval_json(&fetch_chaps_js)
        .await
        .unwrap_or_else(|_| json!([]));

    cdp.close().await;

    let mut manga_title = String::new();
    let mut cover_url = String::new();
    if let Some(obj) = comic_info.as_object() {
        if let Some(t) = obj.get("title").and_then(Value::as_str) {
            manga_title = t.trim().to_string();
        }
        let thumb = obj
            .get("thumbnail")
            .or_else(|| obj.get("cover"))
            .and_then(Value::as_str);
        if let Some(th) = thumb {
            if th.starts_with("http") {
                cover_url = th.to_string();
            } else {
                cover_url = format!("{cdn_prefix}{th}");
            }
        }
    }

    let mut chapters_list: Vec<(f64, ChapterInfo)> = Vec::new();
    if let Some(arr) = raw_chaps.as_array() {
        for c in arr {
            let Some(c_id) = c.get("id").and_then(Value::as_i64) else {
                continue;
            };
            let order_val = c.get("order");
            let order_str = match order_val {
                Some(Value::String(s)) => s.clone(),
                Some(Value::Number(n)) => n.to_string(),
                _ => c_id.to_string(),
            };
            let order_num = order_str.parse::<f64>().unwrap_or(999_999.0);
            let c_name = c
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let display = if c_name.is_empty() {
                format!("Chapter {order_str}")
            } else {
                format!("Chapter {order_str}: {c_name}")
            };
            chapters_list.push((
                order_num,
                ChapterInfo {
                    id: c_id,
                    order: order_str,
                    name: c_name,
                    display,
                },
            ));
        }
    }
    chapters_list.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

    Ok(VerifiedManga {
        comic_id,
        target_chap_id,
        title: if manga_title.is_empty() {
            format!("Comic #{comic_id}")
        } else {
            manga_title
        },
        cover_url,
        chapters: chapters_list.into_iter().map(|(_, info)| info).collect(),
    })
}

pub async fn fetch_cover_bytes(cover_url: &str) -> Result<Vec<u8>, String> {
    let ua = config::default_user_agent();
    let base_url = config::base_url();
    let client = build_http_client(&ua)?;
    let res = client
        .get(cover_url)
        .header(REFERER, format!("{base_url}/"))
        .header(ORIGIN, base_url)
        .send()
        .await
        .map_err(|e| format!("fetch cover failed: {e}"))?;
    if !res.status().is_success() {
        return Err(format!("cover status {}", res.status()));
    }
    let bytes = res.bytes().await.map_err(|e| format!("cover bytes: {e}"))?;
    if bytes.len() <= 1000 {
        return Err("cover too small".to_string());
    }
    Ok(bytes.to_vec())
}

pub struct YuriGardenScraper {
    base_url: String,
    api_url: String,
    cdn_prefix: String,
    user_agent: String,
    email: String,
    password: String,
    output_dir: PathBuf,
    max_workers: usize,
    http: reqwest::Client,
    auth_token: Option<String>,
    cdp: Option<CdpSession>,
}

impl YuriGardenScraper {
    pub fn new(output_dir: PathBuf, max_workers: usize, account: &AccountConfig) -> Result<Self, String> {
        let user_agent = config::default_user_agent();
        let http = build_http_client(&user_agent)?;
        std::fs::create_dir_all(&output_dir)
            .map_err(|e| format!("Không tạo được thư mục lưu: {e}"))?;
        Ok(Self {
            base_url: config::base_url(),
            api_url: config::api_url(),
            cdn_prefix: config::cdn_url_prefix(),
            user_agent,
            email: account.email.clone(),
            password: account.password.clone(),
            output_dir,
            max_workers,
            http,
            auth_token: None,
            cdp: None,
        })
    }

    pub async fn init_session(&mut self, log: &impl Fn(String)) -> Result<(), String> {
        if self.cdp.is_some() {
            return Ok(());
        }
        log("[+] Đang kết nối và khởi tạo phiên làm việc YuriGarden...".to_string());
        let mut cdp = CdpSession::launch(&self.user_agent, &config::hook_js()).await?;
        self.auth_token = login_with_cdp(&mut cdp, &self.email, &self.password)
            .await
            .unwrap_or(None);
        self.cdp = Some(cdp);
        log("[+] Khởi tạo phiên kết nối thành công.".to_string());
        Ok(())
    }

    pub async fn close_session(&mut self) {
        if let Some(cdp) = self.cdp.take() {
            cdp.close().await;
        }
    }

    fn api_headers(&self) -> HeaderMap {
        let mut headers = HeaderMap::new();
        if let Ok(v) = HeaderValue::from_str(&self.base_url) {
            headers.insert(ORIGIN, v);
        }
        if let Ok(v) = HeaderValue::from_str(&format!("{}/", self.base_url)) {
            headers.insert(REFERER, v);
        }
        if let Ok(v) = HeaderValue::from_str(&config::app_origin_header()) {
            headers.insert("X-App-Origin", v);
        }
        headers.insert("X-Custom-Lang", HeaderValue::from_static("vi"));
        headers.insert(ACCEPT, HeaderValue::from_static("application/json"));
        if let Some(tok) = &self.auth_token {
            if let Ok(v) = HeaderValue::from_str(&format!("Bearer {tok}")) {
                headers.insert(AUTHORIZATION, v);
            }
        }
        headers
    }

    pub async fn scrape_chapter(
        &mut self,
        comic_id: i64,
        chapter_id: i64,
        chap_order: Option<&str>,
        chap_name: Option<&str>,
        max_retries: usize,
        stop_flag: &AtomicBool,
        log: &impl Fn(String),
        on_page_progress: impl Fn(usize, usize) + Send + Sync + 'static,
    ) -> Result<usize, String> {
        self.init_session(log).await?;

        log(format!("chap id={chapter_id} comic={comic_id}"));

        let mut comic_title = format!("Comic_{comic_id}");
        let mut resolved_order = chap_order.unwrap_or("").to_string();
        let mut resolved_name = chap_name.unwrap_or("").to_string();
        let headers = self.api_headers();

        if resolved_order.is_empty() {
            resolved_order = chapter_id.to_string();
            if let Ok(res) = self
                .http
                .get(format!("{}/chapters/{chapter_id}", self.api_url))
                .headers(headers.clone())
                .timeout(Duration::from_secs(10))
                .send()
                .await
            {
                if let Ok(cdata) = res.json::<Value>().await {
                    if let Some(ord) = cdata.get("order") {
                        resolved_order = match ord {
                            Value::String(s) => s.clone(),
                            Value::Number(n) => n.to_string(),
                            _ => resolved_order,
                        };
                    }
                    if resolved_name.is_empty() {
                        resolved_name = cdata
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                    }
                }
            }
        }

        if let Ok(res) = self
            .http
            .get(format!("{}/comics/{comic_id}", self.api_url))
            .headers(headers)
            .timeout(Duration::from_secs(10))
            .send()
            .await
        {
            if let Ok(cdata) = res.json::<Value>().await {
                if let Some(t) = cdata.get("title").and_then(Value::as_str) {
                    comic_title = t.to_string();
                }
            }
        }

        let reader_url = format!("{}/comic/{comic_id}/{chapter_id}", self.base_url);
        log(format!("open {reader_url}"));

        let mut pages: Vec<PageItem> = Vec::new();
        let cdp = self
            .cdp
            .as_mut()
            .ok_or_else(|| "Phiên trình duyệt chưa sẵn sàng".to_string())?;

        for retry in 1..=max_retries {
            if stop_flag.load(Ordering::Relaxed) {
                return Ok(0);
            }
            if retry > 1 {
                log(format!("retry {retry}/{max_retries} chap {chapter_id}"));
            }
            let _ = cdp.eval_json("window.capturedDecryptedPages = null;").await;
            let _ = cdp.navigate(&reader_url).await;

            for step in 0..60 {
                if stop_flag.load(Ordering::Relaxed) {
                    return Ok(0);
                }
                let val = cdp
                    .eval_json("window.capturedDecryptedPages")
                    .await
                    .unwrap_or(Value::Null);
                if let Some(arr) = val.as_array() {
                    if arr.len() > 1 {
                        pages = arr
                            .iter()
                            .filter_map(|item| {
                                let url = item.get("url").and_then(Value::as_str)?.to_string();
                                let key = item
                                    .get("key")
                                    .and_then(Value::as_str)
                                    .unwrap_or("")
                                    .to_string();
                                Some(PageItem { url, key })
                            })
                            .collect();
                        log(format!(
                            "pages={} ({:.2}s)",
                            pages.len(),
                            (step as f32) * 0.05
                        ));
                        break;
                    }
                }
                cdp.pump_events(50).await;
            }

            if pages.len() > 1 {
                break;
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        }

        if pages.is_empty() {
            log(format!("no pages for chap {chapter_id}"));
            return Ok(0);
        }

        let safe_comic = sanitize_filename(&comic_title);
        let safe_chap = sanitize_filename(&resolved_name);
        let folder_name = if safe_chap.is_empty() {
            format!("{safe_comic}/Chapter_{resolved_order}")
        } else {
            format!("{safe_comic}/Chapter_{resolved_order}_{safe_chap}")
        };
        let save_dir = self.output_dir.join(&folder_name);
        std::fs::create_dir_all(&save_dir)
            .map_err(|e| format!("Không tạo được thư mục chapter: {e}"))?;

        let total = pages.len();
        log(format!("downloading {total} pages ({} threads)", self.max_workers));

        let start = Instant::now();
        let sem = Arc::new(Semaphore::new(self.max_workers));
        let done_count = Arc::new(AtomicUsize::new(0));
        let cb = Arc::new(on_page_progress);
        let referer = format!("{}/comic/{comic_id}/{chapter_id}", self.base_url);

        let mut handles = Vec::with_capacity(total);
        for (i, page) in pages.into_iter().enumerate() {
            let idx = i + 1;
            let http = self.http.clone();
            let cdn_prefix = self.cdn_prefix.clone();
            let referer = referer.clone();
            let save_dir = save_dir.clone();
            let sem = sem.clone();
            let done_count = done_count.clone();
            let cb = cb.clone();

            handles.push(tokio::spawn(async move {
                let _permit = sem.acquire().await.ok()?;
                let img_url = if page.url.starts_with("http") {
                    page.url
                } else {
                    format!("{cdn_prefix}{}", page.url.replace("_credit", ""))
                };
                let perm = descrambler::parse_slice_key(if page.key.is_empty() {
                    None
                } else {
                    Some(page.key.as_str())
                });

                for _attempt in 0..3 {
                    let res = http
                        .get(&img_url)
                        .header(REFERER, &referer)
                        .header(
                            ACCEPT,
                            "image/avif,image/webp,image/apng,image/svg+xml,image/*,*/*;q=0.8",
                        )
                        .timeout(Duration::from_secs(12))
                        .send()
                        .await;
                    if let Ok(resp) = res {
                        if resp.status().is_success() {
                            if let Ok(raw) = resp.bytes().await {
                                if raw.len() > 1000 {
                                    let ext = extract_extension(&img_url);
                                    let file_name = format!("page_{idx:03}.{ext}");
                                    let file_path = save_dir.join(&file_name);

                                    let data_to_write = if let Some(p) = perm.clone() {
                                        let raw_vec = raw.to_vec();
                                        tokio::task::spawn_blocking(move || {
                                            descrambler::descramble_image_to_jpeg(&raw_vec, &p)
                                                .unwrap_or(raw_vec)
                                        })
                                        .await
                                        .unwrap_or_else(|_| raw.to_vec())
                                    } else {
                                        raw.to_vec()
                                    };

                                    let size_kb = data_to_write.len() / 1024;
                                    if tokio::fs::write(&file_path, &data_to_write).await.is_ok() {
                                        let done = done_count.fetch_add(1, Ordering::Relaxed) + 1;
                                        cb(done, total);
                                        return Some((idx, file_name, size_kb));
                                    }
                                }
                            }
                        }
                    }
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
                None
            }));
        }

        let mut downloaded = 0usize;
        for h in handles {
            if let Ok(Some((idx, file_name, size_kb))) = h.await {
                downloaded += 1;
                log(format!("  [{idx:02}/{total}] {file_name} ({size_kb} KB)"));
            }
        }

        let elapsed = start.elapsed().as_secs_f32();
        log(format!("done {downloaded}/{total} ({elapsed:.1}s) -> {folder_name}"));
        Ok(downloaded)
    }
}

fn extract_extension(url: &str) -> &str {
    let without_query = url.split('?').next().unwrap_or(url);
    if let Some(ext) = Path::new(without_query).extension().and_then(|s| s.to_str()) {
        if !ext.is_empty() && ext.len() <= 4 && !ext.contains('/') {
            return ext;
        }
    }
    "jpeg"
}
