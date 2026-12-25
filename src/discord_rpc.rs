use crate::config;
use discord_rich_presence::{activity, DiscordIpc, DiscordIpcClient};
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let count = s.chars().count();
    if count <= max_chars {
        s.to_string()
    } else {
        let prefix: String = s.chars().take(max_chars.saturating_sub(3)).collect();
        format!("{prefix}...")
    }
}

struct Inner {
    client: Option<DiscordIpcClient>,
    connected: bool,
    start_time: i64,
    last_update: Option<Instant>,
}

#[derive(Clone)]
pub struct DiscordRpcManager {
    inner: Arc<Mutex<Inner>>,
}

impl DiscordRpcManager {
    pub fn new() -> Self {
        let start_time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);

        Self {
            inner: Arc::new(Mutex::new(Inner {
                client: None,
                connected: false,
                start_time,
                last_update: None,
            })),
        }
    }

    pub fn connect_in_background(&self) {
        let this = self.clone();
        std::thread::spawn(move || {
            let client_id = config::discord_client_id();
            let Ok(mut client) = DiscordIpcClient::new(&client_id) else {
                return;
            };
            if client.connect().is_ok() {
                if let Ok(mut guard) = this.inner.lock() {
                    guard.client = Some(client);
                    guard.connected = true;
                }
                this.update_idle("Đang chọn truyện tải");
            }
        });
    }

    fn set_activity(&self, details: String, state: String) {
        if let Ok(mut guard) = self.inner.lock() {
            if !guard.connected {
                return;
            }
            let start = guard.start_time;
            if let Some(client) = guard.client.as_mut() {
                let assets = activity::Assets::new()
                    .large_image("logo")
                    .large_text("YuriGarden Downloader");
                let timestamps = activity::Timestamps::new().start(start);
                let payload = activity::Activity::new()
                    .details(&details)
                    .state(&state)
                    .assets(assets)
                    .timestamps(timestamps);
                let _ = client.set_activity(payload);
            }
        }
    }

    pub fn update_idle(&self, status_msg: &str) {
        self.set_activity(
            "YuriGarden Downloader".to_string(),
            status_msg.to_string(),
        );
    }

    pub fn update_manga_selected(&self, manga_title: &str, total_chaps: usize) {
        let disp = truncate_chars(manga_title, 30);
        self.set_activity(
            disp,
            format!("Danh sách: {total_chaps} chương"),
        );
    }

    pub fn update_downloading_realtime(
        &self,
        manga_title: &str,
        chap_info_str: &str,
        page_str: &str,
        force: bool,
    ) {
        let should_send = if let Ok(mut guard) = self.inner.lock() {
            if !guard.connected {
                false
            } else if !force {
                match guard.last_update {
                    Some(prev) if prev.elapsed().as_millis() < 1000 => false,
                    _ => {
                        guard.last_update = Some(Instant::now());
                        true
                    }
                }
            } else {
                guard.last_update = Some(Instant::now());
                true
            }
        } else {
            false
        };

        if !should_send {
            return;
        }

        let disp = truncate_chars(manga_title, 28);
        let state = if page_str.is_empty() {
            chap_info_str.to_string()
        } else {
            format!("{chap_info_str} ({page_str})")
        };
        self.set_activity(disp, state);
    }

    pub fn close(&self) {
        if let Ok(mut guard) = self.inner.lock() {
            if let Some(mut client) = guard.client.take() {
                let _ = client.close();
            }
            guard.connected = false;
        }
    }
}
