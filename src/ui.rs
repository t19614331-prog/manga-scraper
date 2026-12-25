use crate::config::{self, AccountConfig};
use crate::discord_rpc::DiscordRpcManager;
use crate::scraper::{self, VerifiedManga, YuriGardenScraper};
use eframe::egui::{self, Color32, RichText, Rounding, Stroke, Vec2};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;

const BG_WIN: Color32 = Color32::from_rgb(0xF0, 0xF0, 0xF0);
const BG_WHITE: Color32 = Color32::from_rgb(0xFF, 0xFF, 0xFF);
const BG_BTN: Color32 = Color32::from_rgb(0xE1, 0xE1, 0xE1);
const BG_BTN_HOVER: Color32 = Color32::from_rgb(0xE5, 0xF1, 0xFB);
const BG_BTN_ACTIVE: Color32 = Color32::from_rgb(0xCC, 0xE4, 0xF7);
const BG_COVER: Color32 = Color32::from_rgb(0xDC, 0xDC, 0xDC);
const BORDER_GRP: Color32 = Color32::from_rgb(0xB4, 0xB4, 0xB4);
const BORDER_CTRL: Color32 = Color32::from_rgb(0x7A, 0x7A, 0x7A);
const BORDER_BTN: Color32 = Color32::from_rgb(0xAD, 0xAD, 0xAD);
const TXT_BLK: Color32 = Color32::from_rgb(0x11, 0x11, 0x11);
const TXT_DIM: Color32 = Color32::from_rgb(0x55, 0x55, 0x55);
const TXT_ERR: Color32 = Color32::from_rgb(0xB0, 0x00, 0x20);
const TXT_OK: Color32 = Color32::from_rgb(0x00, 0x6B, 0x1F);
const CLR_SEL: Color32 = Color32::from_rgb(0x00, 0x78, 0xD7);
const CLR_PROG: Color32 = Color32::from_rgb(0x06, 0xB0, 0x25);

#[derive(PartialEq, Eq, Clone, Copy)]
enum DownloadMode {
    Selected,
    All,
}

enum WorkerEvent {
    LoginChecked(Result<AccountConfig, String>),
    VerifySuccess(VerifiedManga),
    VerifyFailed(String),
    CoverLoaded(egui::ColorImage),
    Log(String),
    Progress(f32),
    DownloadFinished,
}

pub struct YuriGardenApp {
    rt: Arc<tokio::runtime::Runtime>,
    rpc: DiscordRpcManager,
    tx: Sender<WorkerEvent>,
    rx: Receiver<WorkerEvent>,

    url_input: String,
    out_dir: String,
    dl_mode: DownloadMode,
    selected_chap_idx: usize,

    account: Option<AccountConfig>,
    show_login: bool,
    login_email: String,
    login_password: String,
    login_error: String,
    is_logging_in: bool,

    is_verifying: bool,
    is_downloading: bool,
    verify_status: String,
    verify_status_color: Color32,

    verified_data: Option<VerifiedManga>,
    cover_texture: Option<egui::TextureHandle>,

    progress: f32,
    log_lines: Vec<String>,
    stop_flag: Arc<AtomicBool>,
}

impl YuriGardenApp {
    pub fn new(cc: &eframe::CreationContext<'_>, rt: Arc<tokio::runtime::Runtime>) -> Self {
        configure_fonts(&cc.egui_ctx);
        configure_theme(&cc.egui_ctx);

        let rpc = DiscordRpcManager::new();
        rpc.connect_in_background();

        let (tx, rx) = mpsc::channel();
        let default_out = std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("manga_downloads")
            .to_string_lossy()
            .to_string();

        let account = config::load_account();
        let show_login = account.is_none();
        let login_email = account.as_ref().map(|a| a.email.clone()).unwrap_or_default();

        Self {
            rt,
            rpc,
            tx,
            rx,
            url_input: "https://yurigarden.moe/comic/67/12333".to_string(),
            out_dir: default_out,
            dl_mode: DownloadMode::Selected,
            selected_chap_idx: 0,
            account,
            show_login,
            login_email,
            login_password: String::new(),
            login_error: String::new(),
            is_logging_in: false,
            is_verifying: false,
            is_downloading: false,
            verify_status: "Ready.".to_string(),
            verify_status_color: TXT_DIM,
            verified_data: None,
            cover_texture: None,
            progress: 0.0,
            log_lines: Vec::new(),
            stop_flag: Arc::new(AtomicBool::new(false)),
        }
    }

    fn save_login(&mut self) {
        let email = self.login_email.trim().to_string();
        let password = self.login_password.clone();
        if email.is_empty() || password.is_empty() {
            self.login_error = "Chua nhap email hoac mat khau.".to_string();
            return;
        }
        let acc = AccountConfig { email, password };
        self.is_logging_in = true;
        self.login_error = "Dang xac thuc...".to_string();

        let tx = self.tx.clone();
        self.rt.spawn(async move {
            let res = scraper::verify_login(&acc).await.map(|()| acc);
            let _ = tx.send(WorkerEvent::LoginChecked(res));
        });
    }

    fn start_verify(&mut self) {
        let Some(account) = self.account.clone() else {
            self.show_login = true;
            return;
        };
        let url = self.url_input.trim().to_string();
        if url.is_empty() {
            self.verify_status = "Chua nhap link.".to_string();
            self.verify_status_color = TXT_ERR;
            return;
        }
        self.is_verifying = true;
        self.verify_status = "Dang kiem tra...".to_string();
        self.verify_status_color = TXT_DIM;

        let tx = self.tx.clone();
        self.rt.spawn(async move {
            match scraper::verify_manga(&url, &account).await {
                Ok(data) => {
                    let cover = data.cover_url.clone();
                    let _ = tx.send(WorkerEvent::VerifySuccess(data));
                    if !cover.is_empty() {
                        if let Ok(bytes) = scraper::fetch_cover_bytes(&cover).await {
                            if let Ok(img) = image::load_from_memory(&bytes) {
                                let rgba = img.to_rgba8();
                                let size = [rgba.width() as usize, rgba.height() as usize];
                                let color_img =
                                    egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
                                let _ = tx.send(WorkerEvent::CoverLoaded(color_img));
                            }
                        }
                    }
                }
                Err(err) => {
                    let _ = tx.send(WorkerEvent::VerifyFailed(err));
                }
            }
        });
    }

    fn start_download(&mut self) {
        let Some(account) = self.account.clone() else {
            self.show_login = true;
            return;
        };
        let Some(data) = self.verified_data.clone() else {
            return;
        };
        if data.chapters.is_empty() {
            return;
        }

        self.is_downloading = true;
        self.stop_flag.store(false, Ordering::Relaxed);
        self.progress = 0.0;
        self.log_lines.clear();

        let mode = self.dl_mode;
        let selected_idx = self.selected_chap_idx.min(data.chapters.len() - 1);
        let out_dir = PathBuf::from(self.out_dir.trim());
        let tx = self.tx.clone();
        let rpc = self.rpc.clone();
        let stop_flag = self.stop_flag.clone();

        self.rt.spawn(async move {
            let log_fn = {
                let tx = tx.clone();
                move |msg: String| {
                    let _ = tx.send(WorkerEvent::Log(msg));
                }
            };

            log_fn("[*] start download (32 workers)".to_string());

            let mut scraper = match YuriGardenScraper::new(out_dir, 32, &account) {
                Ok(s) => s,
                Err(e) => {
                    log_fn(format!("[!] {e}"));
                    let _ = tx.send(WorkerEvent::DownloadFinished);
                    return;
                }
            };

            if let Err(e) = scraper.init_session(&log_fn).await {
                log_fn(format!("[!] {e}"));
                let _ = tx.send(WorkerEvent::DownloadFinished);
                return;
            }

            let comic_id = data.comic_id;
            let manga_title = data.title.clone();

            match mode {
                DownloadMode::Selected => {
                    let target = &data.chapters[selected_idx];
                    let chap_label = format!("Chapter {}", target.order);
                    rpc.update_downloading_realtime(&manga_title, &chap_label, "Dang tai...", true);
                    let _ = tx.send(WorkerEvent::Progress(0.25));

                    let rpc_cb = rpc.clone();
                    let title_cb = manga_title.clone();
                    let chap_cb = chap_label.clone();
                    let tx_cb = tx.clone();
                    let _ = scraper
                        .scrape_chapter(
                            comic_id,
                            target.id,
                            Some(&target.order),
                            Some(&target.name),
                            3,
                            &stop_flag,
                            &log_fn,
                            move |done, total| {
                                let page_str = format!("Trang {done}/{total}");
                                rpc_cb.update_downloading_realtime(
                                    &title_cb,
                                    &chap_cb,
                                    &page_str,
                                    false,
                                );
                                if total > 0 {
                                    let _ = tx_cb
                                        .send(WorkerEvent::Progress(done as f32 / total as f32));
                                }
                            },
                        )
                        .await;
                    let _ = tx.send(WorkerEvent::Progress(1.0));
                }
                DownloadMode::All => {
                    let total_chaps = data.chapters.len();
                    let mut failed = Vec::new();

                    for (idx0, c) in data.chapters.iter().enumerate() {
                        if stop_flag.load(Ordering::Relaxed) {
                            log_fn("[!] stopped.".to_string());
                            break;
                        }
                        let idx = idx0 + 1;
                        let chap_label = format!("Chap {idx}/{total_chaps}");
                        rpc.update_downloading_realtime(
                            &manga_title,
                            &chap_label,
                            "Dang tai...",
                            true,
                        );
                        log_fn(format!("--- chap {idx}/{total_chaps} (id={}) ---", c.id));

                        let rpc_cb = rpc.clone();
                        let title_cb = manga_title.clone();
                        let chap_cb = chap_label.clone();
                        let res = scraper
                            .scrape_chapter(
                                comic_id,
                                c.id,
                                Some(&c.order),
                                Some(&c.name),
                                3,
                                &stop_flag,
                                &log_fn,
                                move |done, total| {
                                    let page_str = format!("Trang {done}/{total}");
                                    rpc_cb.update_downloading_realtime(
                                        &title_cb,
                                        &chap_cb,
                                        &page_str,
                                        false,
                                    );
                                },
                            )
                            .await;
                        if matches!(res, Ok(0) | Err(_)) {
                            failed.push(c.clone());
                        }
                        let _ = tx.send(WorkerEvent::Progress(idx as f32 / total_chaps as f32));
                    }

                    if !failed.is_empty() && !stop_flag.load(Ordering::Relaxed) {
                        log_fn(format!("[*] retry {} failed chapter(s)", failed.len()));
                        let f_total = failed.len();
                        for (idx0, c) in failed.iter().enumerate() {
                            if stop_flag.load(Ordering::Relaxed) {
                                break;
                            }
                            let idx = idx0 + 1;
                            let chap_label = format!("Retry {idx}/{f_total}");
                            rpc.update_downloading_realtime(
                                &manga_title,
                                &chap_label,
                                "Dang tai...",
                                true,
                            );
                            log_fn(format!("--- retry {idx}/{f_total} (id={}) ---", c.id));
                            let rpc_cb = rpc.clone();
                            let title_cb = manga_title.clone();
                            let chap_cb = chap_label.clone();
                            let _ = scraper
                                .scrape_chapter(
                                    comic_id,
                                    c.id,
                                    Some(&c.order),
                                    Some(&c.name),
                                    3,
                                    &stop_flag,
                                    &log_fn,
                                    move |done, total| {
                                        let page_str = format!("Trang {done}/{total}");
                                        rpc_cb.update_downloading_realtime(
                                            &title_cb,
                                            &chap_cb,
                                            &page_str,
                                            false,
                                        );
                                    },
                                )
                                .await;
                        }
                    }
                }
            }

            scraper.close_session().await;
            log_fn("[*] done.".to_string());
            rpc.update_manga_selected(&manga_title, data.chapters.len());
            let _ = tx.send(WorkerEvent::DownloadFinished);
        });
    }

    fn drain_events(&mut self, ctx: &egui::Context) {
        while let Ok(evt) = self.rx.try_recv() {
            match evt {
                WorkerEvent::LoginChecked(res) => {
                    self.is_logging_in = false;
                    match res {
                        Ok(acc) => match config::save_account(&acc) {
                            Ok(()) => {
                                self.account = Some(acc);
                                self.show_login = false;
                                self.login_error.clear();
                                self.verify_status = "Login OK - da luu config.json".to_string();
                                self.verify_status_color = TXT_OK;
                            }
                            Err(e) => {
                                self.login_error = e;
                            }
                        },
                        Err(e) => {
                            self.login_error = e;
                        }
                    }
                }
                WorkerEvent::VerifySuccess(data) => {
                    self.is_verifying = false;
                    self.verify_status = format!("OK ({} chapters)", data.chapters.len());
                    self.verify_status_color = TXT_OK;
                    self.rpc
                        .update_manga_selected(&data.title, data.chapters.len());

                    let mut idx = 0;
                    if let Some(target_id) = data.target_chap_id {
                        if let Some(found) = data.chapters.iter().position(|c| c.id == target_id) {
                            idx = found;
                        }
                    }
                    self.selected_chap_idx = idx;
                    self.cover_texture = None;
                    self.verified_data = Some(data);
                }
                WorkerEvent::VerifyFailed(err) => {
                    self.is_verifying = false;
                    self.verify_status = format!("Err: {err}");
                    self.verify_status_color = TXT_ERR;
                }
                WorkerEvent::CoverLoaded(color_img) => {
                    self.cover_texture =
                        Some(ctx.load_texture("cover", color_img, egui::TextureOptions::LINEAR));
                }
                WorkerEvent::Log(msg) => {
                    self.log_lines.push(msg);
                    if self.log_lines.len() > 2000 {
                        self.log_lines.drain(0..500);
                    }
                }
                WorkerEvent::Progress(p) => {
                    self.progress = p.clamp(0.0, 1.0);
                }
                WorkerEvent::DownloadFinished => {
                    self.is_downloading = false;
                }
            }
        }
    }
}

impl eframe::App for YuriGardenApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_events(ctx);
        if self.is_logging_in || self.is_verifying || self.is_downloading {
            ctx.request_repaint_after(std::time::Duration::from_millis(80));
        }

        let panel_frame = egui::Frame::none()
            .fill(BG_WIN)
            .inner_margin(egui::Margin::same(10.0));

        egui::CentralPanel::default()
            .frame(panel_frame)
            .show(ctx, |ui| {
                if self.show_login {
                    ui.add_space(60.0);
                    ui.vertical_centered(|ui| {
                        group_box().show(ui, |ui| {
                            ui.set_width(340.0);
                            ui.label(
                                RichText::new("Tài khoản YuriGarden")
                                    .color(TXT_BLK)
                                    .size(13.0)
                                    .strong(),
                            );
                            ui.add_space(4.0);
                            ui.label(
                                RichText::new("Lần đầu chạy: nhập account để lưu vào config.json")
                                    .color(TXT_DIM)
                                    .size(11.5),
                            );
                            ui.add_space(10.0);

                            ui.horizontal(|ui| {
                                ui.add_sized([72.0, 22.0], egui::Label::new("Email:"));
                                ui.add_sized(
                                    [240.0, 22.0],
                                    egui::TextEdit::singleline(&mut self.login_email),
                                );
                            });
                            ui.add_space(6.0);
                            ui.horizontal(|ui| {
                                ui.add_sized([72.0, 22.0], egui::Label::new("Mật khẩu:"));
                                ui.add_sized(
                                    [240.0, 22.0],
                                    egui::TextEdit::singleline(&mut self.login_password)
                                        .password(true),
                                );
                            });

                            if !self.login_error.is_empty() {
                                ui.add_space(6.0);
                                let err_color = if self.is_logging_in { TXT_DIM } else { TXT_ERR };
                                ui.label(
                                    RichText::new(&self.login_error)
                                        .color(err_color)
                                        .size(11.5),
                                );
                            }

                            ui.add_space(10.0);
                            ui.horizontal(|ui| {
                                let save_btn = egui::Button::new(
                                    RichText::new(if self.is_logging_in {
                                        "..."
                                    } else {
                                        "Đăng nhập"
                                    })
                                    .color(TXT_BLK)
                                    .size(12.0),
                                )
                                .rounding(Rounding::ZERO)
                                .min_size(Vec2::new(84.0, 26.0));
                                if ui.add_enabled(!self.is_logging_in, save_btn).clicked() {
                                    self.save_login();
                                }
                                if self.account.is_some() {
                                    let cancel_btn = egui::Button::new(
                                        RichText::new("Hủy").color(TXT_BLK).size(12.0),
                                    )
                                    .rounding(Rounding::ZERO)
                                    .min_size(Vec2::new(64.0, 26.0));
                                    if ui.add_enabled(!self.is_logging_in, cancel_btn).clicked() {
                                        self.show_login = false;
                                        self.login_error.clear();
                                    }
                                }
                            });
                        });
                    });
                    return;
                }

                ui.horizontal(|ui| {
                    ui.label(RichText::new("Link:").color(TXT_BLK).size(12.5));
                    let edit_w = (ui.available_width() - 96.0).max(180.0);
                    ui.add_sized(
                        [edit_w, 24.0],
                        egui::TextEdit::singleline(&mut self.url_input),
                    );
                    let btn = egui::Button::new(
                        RichText::new(if self.is_verifying { "..." } else { "Kiểm tra" })
                            .color(TXT_BLK)
                            .size(12.0),
                    )
                    .rounding(Rounding::ZERO)
                    .min_size(Vec2::new(82.0, 24.0));
                    if ui
                        .add_enabled(!self.is_verifying && !self.is_downloading, btn)
                        .clicked()
                    {
                        self.start_verify();
                    }
                });

                ui.add_space(3.0);
                ui.label(
                    RichText::new(&self.verify_status)
                        .color(self.verify_status_color)
                        .size(11.5),
                );

                ui.add_space(8.0);
                ui.separator();
                ui.add_space(8.0);

                let avail_h = (ui.available_height() - 24.0).max(300.0);
                ui.horizontal_top(|ui| {
                    ui.allocate_ui_with_layout(
                        Vec2::new(196.0, avail_h),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            group_box().show(ui, |ui| {
                                ui.set_min_width(178.0);
                                ui.set_min_height((avail_h - 16.0).max(260.0));
                                ui.label(
                                    RichText::new("Thông tin").color(TXT_BLK).size(12.0).strong(),
                                );
                                ui.add_space(6.0);

                                egui::Frame::none()
                                    .fill(BG_COVER)
                                    .stroke(Stroke::new(1.0_f32, BORDER_CTRL))
                                    .rounding(Rounding::ZERO)
                                    .show(ui, |ui| {
                                        let box_size = Vec2::new(140.0, 196.0);
                                        if let Some(tex) = &self.cover_texture {
                                            let size = tex.size_vec2();
                                            let scale = (box_size.x / size.x)
                                                .min(box_size.y / size.y)
                                                .min(1.0);
                                            ui.image((tex.id(), size * scale));
                                        } else {
                                            ui.allocate_ui_with_layout(
                                                box_size,
                                                egui::Layout::centered_and_justified(
                                                    egui::Direction::TopDown,
                                                ),
                                                |ui| {
                                                    ui.label(
                                                        RichText::new("no cover")
                                                            .color(TXT_DIM)
                                                            .size(11.0),
                                                    );
                                                },
                                            );
                                        }
                                    });

                                ui.add_space(8.0);
                                if let Some(data) = &self.verified_data {
                                    ui.label(
                                        RichText::new(&data.title).color(TXT_BLK).size(12.0),
                                    );
                                    ui.add_space(4.0);
                                    ui.label(
                                        RichText::new(format!("ID: {}", data.comic_id))
                                            .color(TXT_DIM)
                                            .size(11.5),
                                    );
                                    ui.label(
                                        RichText::new(format!("Chap: {}", data.chapters.len()))
                                            .color(TXT_DIM)
                                            .size(11.5),
                                    );
                                } else {
                                    ui.label(RichText::new("--").color(TXT_DIM).size(11.5));
                                }
                            });
                        },
                    );

                    ui.add_space(8.0);

                    let right_w = ui.available_width();
                    ui.allocate_ui_with_layout(
                        Vec2::new(right_w, avail_h),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            group_box().show(ui, |ui| {
                                ui.set_min_width((right_w - 18.0).max(260.0));
                                ui.set_min_height((avail_h - 16.0).max(260.0));

                                ui.horizontal(|ui| {
                                    ui.radio_value(
                                        &mut self.dl_mode,
                                        DownloadMode::Selected,
                                        "1 chương",
                                    );
                                    ui.radio_value(
                                        &mut self.dl_mode,
                                        DownloadMode::All,
                                        "Tất cả",
                                    );
                                });

                                ui.add_space(4.0);
                                let combo_enabled = self.dl_mode == DownloadMode::Selected
                                    && self
                                        .verified_data
                                        .as_ref()
                                        .is_some_and(|d| !d.chapters.is_empty());
                                ui.add_enabled_ui(combo_enabled, |ui| {
                                    let current_label = self
                                        .verified_data
                                        .as_ref()
                                        .and_then(|d| d.chapters.get(self.selected_chap_idx))
                                        .map(|c| c.display.as_str())
                                        .unwrap_or("-");
                                    egui::ComboBox::from_id_salt("chap_combo")
                                        .width((ui.available_width() - 4.0).max(160.0))
                                        .selected_text(current_label)
                                        .show_ui(ui, |ui| {
                                            if let Some(data) = &self.verified_data {
                                                for (i, c) in data.chapters.iter().enumerate() {
                                                    ui.selectable_value(
                                                        &mut self.selected_chap_idx,
                                                        i,
                                                        &c.display,
                                                    );
                                                }
                                            }
                                        });
                                });

                                ui.add_space(8.0);
                                ui.horizontal(|ui| {
                                    ui.label(RichText::new("Lưu vào:").color(TXT_BLK).size(12.0));
                                    let dir_w = (ui.available_width() - 80.0).max(120.0);
                                    ui.add_sized(
                                        [dir_w, 22.0],
                                        egui::TextEdit::singleline(&mut self.out_dir),
                                    );
                                    let browse_btn = egui::Button::new(
                                        RichText::new("Browse").color(TXT_BLK).size(12.0),
                                    )
                                    .rounding(Rounding::ZERO)
                                    .min_size(Vec2::new(66.0, 22.0));
                                    if ui.add(browse_btn).clicked() {
                                        if let Some(folder) = rfd::FileDialog::new()
                                            .set_directory(&self.out_dir)
                                            .pick_folder()
                                        {
                                            self.out_dir = folder.to_string_lossy().to_string();
                                        }
                                    }
                                });

                                ui.add_space(8.0);
                                ui.horizontal(|ui| {
                                    let can_dl = !self.is_downloading
                                        && !self.is_verifying
                                        && self
                                            .verified_data
                                            .as_ref()
                                            .is_some_and(|d| !d.chapters.is_empty());
                                    let dl_btn = egui::Button::new(
                                        RichText::new("Tải về").color(TXT_BLK).size(12.5),
                                    )
                                    .rounding(Rounding::ZERO)
                                    .min_size(Vec2::new(110.0, 28.0));
                                    if ui.add_enabled(can_dl, dl_btn).clicked() {
                                        self.start_download();
                                    }

                                    let stop_btn = egui::Button::new(
                                        RichText::new("Dừng").color(TXT_BLK).size(12.5),
                                    )
                                    .rounding(Rounding::ZERO)
                                    .min_size(Vec2::new(72.0, 28.0));
                                    if ui.add_enabled(self.is_downloading, stop_btn).clicked() {
                                        self.stop_flag.store(true, Ordering::Relaxed);
                                        self.log_lines.push("[!] stopping...".to_string());
                                    }

                                    ui.add_space(6.0);
                                    let bar = egui::ProgressBar::new(self.progress)
                                        .fill(CLR_PROG)
                                        .rounding(Rounding::ZERO)
                                        .desired_height(18.0);
                                    ui.add(bar);
                                });

                                ui.add_space(8.0);
                                ui.label(RichText::new("Log:").color(TXT_DIM).size(11.5));
                                ui.add_space(2.0);

                                let log_h = ui.available_height().max(100.0);
                                egui::Frame::none()
                                    .fill(BG_WHITE)
                                    .stroke(Stroke::new(1.0_f32, BORDER_CTRL))
                                    .rounding(Rounding::ZERO)
                                    .inner_margin(egui::Margin::same(6.0))
                                    .show(ui, |ui| {
                                        ui.set_min_height((log_h - 12.0).max(80.0));
                                        egui::ScrollArea::vertical()
                                            .auto_shrink([false, false])
                                            .stick_to_bottom(true)
                                            .show(ui, |ui| {
                                                let text = self.log_lines.join("\n");
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(text)
                                                            .monospace()
                                                            .color(TXT_BLK)
                                                            .size(11.5),
                                                    )
                                                    .wrap(),
                                                );
                                            });
                                    });
                            });
                        },
                    );
                });

                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{:.0}%{}",
                            self.progress * 100.0,
                            if self.is_downloading { " - busy" } else { "" }
                        ))
                        .color(TXT_DIM)
                        .size(11.0),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .add_enabled(
                                !self.is_downloading && !self.is_verifying,
                                egui::Button::new(
                                    RichText::new("Đổi acc").color(TXT_BLK).size(11.0),
                                )
                                .rounding(Rounding::ZERO)
                                .min_size(Vec2::new(60.0, 18.0)),
                            )
                            .clicked()
                        {
                            if let Some(acc) = &self.account {
                                self.login_email = acc.email.clone();
                                self.login_password = acc.password.clone();
                            }
                            self.login_error.clear();
                            self.show_login = true;
                        }
                        if let Some(acc) = &self.account {
                            ui.label(
                                RichText::new(&acc.email).color(TXT_DIM).size(11.0),
                            );
                        }
                    });
                });
            });
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.rpc.close();
    }
}

fn group_box() -> egui::Frame {
    egui::Frame::none()
        .fill(BG_WIN)
        .stroke(Stroke::new(1.0_f32, BORDER_GRP))
        .rounding(Rounding::ZERO)
        .inner_margin(egui::Margin::same(8.0))
}

fn configure_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::light();
    visuals.window_fill = BG_WIN;
    visuals.panel_fill = BG_WIN;
    visuals.faint_bg_color = BG_COVER;
    visuals.extreme_bg_color = BG_WHITE;
    visuals.override_text_color = Some(TXT_BLK);
    visuals.window_rounding = Rounding::ZERO;
    visuals.menu_rounding = Rounding::ZERO;

    visuals.widgets.noninteractive.bg_fill = BG_WIN;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, BORDER_GRP);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TXT_BLK);
    visuals.widgets.noninteractive.rounding = Rounding::ZERO;

    visuals.widgets.inactive.bg_fill = BG_BTN;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, BORDER_BTN);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TXT_BLK);
    visuals.widgets.inactive.rounding = Rounding::ZERO;

    visuals.widgets.hovered.bg_fill = BG_BTN_HOVER;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, CLR_SEL);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TXT_BLK);
    visuals.widgets.hovered.rounding = Rounding::ZERO;

    visuals.widgets.active.bg_fill = BG_BTN_ACTIVE;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, CLR_SEL);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, TXT_BLK);
    visuals.widgets.active.rounding = Rounding::ZERO;

    visuals.selection.bg_fill = CLR_SEL;
    visuals.selection.stroke = Stroke::new(1.0_f32, BG_WHITE);
    ctx.set_visuals(visuals);
}

fn configure_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let candidates = [
        r"C:\Windows\Fonts\tahoma.ttf",
        r"C:\Windows\Fonts\segoeui.ttf",
        r"C:\Windows\Fonts\arial.ttf",
    ];
    for path in candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("vn_ui".to_string(), egui::FontData::from_owned(bytes));
            if let Some(list) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
                list.insert(0, "vn_ui".to_string());
            }
            break;
        }
    }
    let mono_candidates = [r"C:\Windows\Fonts\consola.ttf"];
    for path in mono_candidates {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("vn_mono".to_string(), egui::FontData::from_owned(bytes));
            if let Some(list) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
                list.insert(0, "vn_mono".to_string());
            }
            break;
        }
    }
    ctx.set_fonts(fonts);
}
