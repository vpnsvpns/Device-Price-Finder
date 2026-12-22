#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod browser;
mod filter;
mod geo;
mod markets;
mod models;
mod verify;
mod webview_host;

use eframe::egui;
use models::{
    AvitoCategory, AvitoCondition, AvitoScope, DeliveryCostFilter, DeliveryPreference,
    FastDeliveryMaxDays, GeoLocation, Marketplace, Offer, SearchConfig,
};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};
use std::time::Duration;

enum WorkerMsg {
    LocationResolved(GeoLocation),
    Progress(f32, String),
    SingleDeviceDone(String, Vec<Offer>, Vec<String>),
    Finished(String),
}

type ImgCache = Arc<Mutex<HashMap<String, Option<egui::TextureHandle>>>>;
type ImgLoading = Arc<Mutex<HashSet<String>>>;

#[derive(Clone, Serialize, Deserialize)]
struct SavedSettings {
    address_input: String,
    location: GeoLocation,
    avito_scope: AvitoScope,
    avito_condition: AvitoCondition,
    avito_category: AvitoCategory,
    min_seller_rating: f32,
}

fn settings_file_path() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("HOME"))?;
    Some(
        std::path::PathBuf::from(base)
            .join("device-price-finder")
            .join("settings.json"),
    )
}

fn load_saved_settings() -> Option<SavedSettings> {
    let path = settings_file_path()?;
    let txt = std::fs::read_to_string(path).ok()?;
    serde_json::from_str(&txt).ok()
}

struct AppState {
    rt: tokio::runtime::Runtime,
    client: Client,

    // Маркетплейсы
    use_wb: bool,
    use_ozon: bool,
    use_ali: bool,
    use_ym: bool,
    use_avito: bool,
    avito_scope: AvitoScope,
    avito_condition: AvitoCondition,
    avito_category: AvitoCategory,

    // Гео
    address_input: String,
    location: GeoLocation,
    geo_busy: bool,

    // Сортировки и фильтры
    delivery_pref: DeliveryPreference,
    fast_delivery_max: FastDeliveryMaxDays,
    delivery_cost_mode: u8,
    delivery_cost_max_input: String,
    min_deal_discount_pct: u32,
    hide_ali_combo: bool,
    allow_no_reviews: bool,
    min_seller_rating: f32,

    // Поиск девайса
    device_query: String,
    is_scanning: bool,
    scan_progress: f32,
    status_line: String,
    search_abort: Option<tokio::task::AbortHandle>,

    // Результаты
    offers: Vec<Offer>,
    warnings: Vec<String>,

    // Кеш загруженных фото карточек и иконки площадок
    img_cache: ImgCache,
    img_loading: ImgLoading,
    img_sem: Arc<tokio::sync::Semaphore>,
    mp_icons: HashMap<Marketplace, egui::TextureHandle>,
    app_icon_tex: Option<egui::TextureHandle>,
    last_saved_settings: String,

    inbox: Arc<Mutex<Vec<WorkerMsg>>>,
}

impl AppState {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        setup_fonts(&cc.egui_ctx);
        setup_style(&cc.egui_ctx);

        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("tokio runtime");

        let mp_icons = load_mp_icons(&cc.egui_ctx);
        let app_icon_tex = load_tex_from_png(&cc.egui_ctx, "app_title_icon", include_bytes!("../assets/app.png"));

        let client = Client::builder()
            .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
            .timeout(Duration::from_secs(20))
            .build()
            .expect("reqwest client");

        let inbox = Arc::new(Mutex::new(Vec::new()));

        let saved = load_saved_settings();
        let default_loc = GeoLocation {
            query: "Москва".to_string(),
            display_name: "Москва (по умолчанию)".to_string(),
            lat: 55.7558,
            lon: 37.6173,
            wb_dest: -1257786,
            nearest_pvz: None,
            ym_region_id: 213,
            avito_slug: "moskva".to_string(),
        };

        let mut state = Self {
            rt,
            client,
            use_wb: true,
            use_ozon: true,
            use_ali: true,
            use_ym: true,
            use_avito: true,
            avito_scope: saved.as_ref().map(|s| s.avito_scope).unwrap_or(AvitoScope::MyCity),
            avito_condition: saved.as_ref().map(|s| s.avito_condition).unwrap_or(AvitoCondition::Any),
            avito_category: saved.as_ref().map(|s| s.avito_category).unwrap_or(AvitoCategory::All),
            address_input: saved
                .as_ref()
                .map(|s| s.address_input.clone())
                .unwrap_or_else(|| "Москва".to_string()),
            location: saved.as_ref().map(|s| s.location.clone()).unwrap_or(default_loc),
            geo_busy: false,
            delivery_pref: DeliveryPreference::DoesNotMatter,
            fast_delivery_max: FastDeliveryMaxDays::Any,
            delivery_cost_mode: 0,
            delivery_cost_max_input: "200".to_string(),
            min_deal_discount_pct: 30,
            hide_ali_combo: false,
            allow_no_reviews: false,
            min_seller_rating: saved.as_ref().map(|s| s.min_seller_rating).unwrap_or(4.3),
            device_query: String::new(),
            is_scanning: false,
            scan_progress: 0.0,
            status_line: "Выберите маркетплейсы и введите название товара.".to_string(),
            search_abort: None,
            offers: Vec::new(),
            warnings: Vec::new(),
            img_cache: Arc::new(Mutex::new(HashMap::new())),
            img_loading: Arc::new(Mutex::new(HashSet::new())),
            img_sem: Arc::new(tokio::sync::Semaphore::new(8)),
            mp_icons,
            app_icon_tex,
            last_saved_settings: String::new(),
            inbox,
        };
        state.last_saved_settings = serde_json::to_string(&state.snapshot_settings()).unwrap_or_default();
        state
    }

    fn snapshot_settings(&self) -> SavedSettings {
        SavedSettings {
            address_input: self.address_input.clone(),
            location: self.location.clone(),
            avito_scope: self.avito_scope,
            avito_condition: self.avito_condition,
            avito_category: self.avito_category,
            min_seller_rating: self.min_seller_rating,
        }
    }

    fn save_settings_if_changed(&mut self) {
        if let Ok(cur) = serde_json::to_string(&self.snapshot_settings()) {
            if cur != self.last_saved_settings {
                self.last_saved_settings = cur.clone();
                if let Some(path) = settings_file_path() {
                    if let Some(parent) = path.parent() {
                        let _ = std::fs::create_dir_all(parent);
                    }
                    let _ = std::fs::write(path, cur);
                }
            }
        }
    }

    fn selected_marketplaces(&self) -> Vec<Marketplace> {
        let mut out = Vec::new();
        if self.use_wb {
            out.push(Marketplace::Wildberries);
        }
        if self.use_ozon {
            out.push(Marketplace::Ozon);
        }
        if self.use_ali {
            out.push(Marketplace::AliExpress);
        }
        if self.use_ym {
            out.push(Marketplace::YandexMarket);
        }
        if self.use_avito {
            out.push(Marketplace::Avito);
        }
        out
    }

    fn build_config(&self) -> SearchConfig {
        let delivery_cost_filter = match self.delivery_cost_mode {
            1 => DeliveryCostFilter::FreeOnly,
            2 => DeliveryCostFilter::MaxRub(
                self.delivery_cost_max_input.trim().parse::<u64>().unwrap_or(200),
            ),
            _ => DeliveryCostFilter::Any,
        };
        SearchConfig {
            marketplaces: self.selected_marketplaces(),
            location: self.location.clone(),
            delivery_pref: self.delivery_pref,
            fast_delivery_max: self.fast_delivery_max,
            delivery_cost_filter,
            avito_scope: self.avito_scope,
            avito_condition: self.avito_condition,
            avito_category: self.avito_category,
            only_great_deals: false,
            min_deal_discount_pct: self.min_deal_discount_pct,
            hide_ali_combo: self.hide_ali_combo,
            min_seller_rating: self.min_seller_rating,
            allow_no_reviews: self.allow_no_reviews,
            min_product_rating: 4.0,
        }
    }

    fn resolve_geo(&mut self, ctx: egui::Context) {
        if self.geo_busy || self.address_input.trim().is_empty() {
            return;
        }
        self.geo_busy = true;
        self.status_line = "Определяю координаты и ближайший пункт доставки...".to_string();
        let client = self.client.clone();
        let query = self.address_input.clone();
        let inbox = self.inbox.clone();
        self.rt.spawn(async move {
            match geo::resolve_location(&client, &query).await {
                Ok((loc, _)) => {
                    inbox.lock().unwrap_or_else(|e| e.into_inner()).push(WorkerMsg::LocationResolved(loc));
                }
                Err(e) => {
                    inbox
                        .lock()
                        .unwrap()
                        .push(WorkerMsg::Finished(format!("Ошибка гео: {e}")));
                }
            }
            ctx.request_repaint();
        });
    }

    fn search_device(&mut self, ctx: egui::Context) {
        let query = self.device_query.trim().to_string();
        if query.is_empty() || self.is_scanning {
            return;
        }
        let cfg = self.build_config();
        if cfg.marketplaces.is_empty() {
            self.status_line = "Выберите хотя бы один маркетплейс!".to_string();
            return;
        }

        self.is_scanning = true;
        self.scan_progress = 0.05;
        self.offers.clear();
        self.warnings.clear();
        self.status_line = format!("Запуск фонового движка для «{query}»...");

        let client = self.client.clone();
        let inbox = self.inbox.clone();
        let handle = self.rt.spawn(async move {
            webview_host::hide_window();
            let push_prog = |p: f32, msg: String| {
                inbox.lock().unwrap_or_else(|e| e.into_inner()).push(WorkerMsg::Progress(p, msg));
                ctx.request_repaint();
            };
            if !browser::is_browser_ready(&client).await {
                push_prog(0.08, "Запуск лёгкого фонового движка...".to_string());
                webview_host::ensure_started();
                for _ in 0..30 {
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    if browser::is_browser_ready(&client).await {
                        break;
                    }
                }
            }
            let (raw_offers, mut warnings) =
                markets::search_all_with_progress(&client, &query, &cfg, |idx, total, mp| {
                    let p = 0.15 + 0.55 * (idx as f32 - 0.5) / (total as f32);
                    push_prog(p, format!("Поиск на {mp} ({idx}/{total})..."));
                })
                .await;
            push_prog(0.75, "Фильтрация и сортировка предложений...".to_string());
            let filtered = filter::filter_and_sort(&query, None, None, raw_offers, &cfg);
            push_prog(0.84, "Проверка цен и наличия топ-карточек...".to_string());
            let (verified, verify_warnings) =
                verify::verify_top_offers(&client, &query, None, filtered, &cfg, 3).await;
            warnings.extend(verify_warnings);
            push_prog(0.95, "Завершение и выгрузка фонового движка...".to_string());
            let final_offers = filter::annotate_and_filter_deals(verified, None, &cfg);
            let has_captcha = warnings.iter().any(|w| {
                let lw = w.to_lowercase();
                lw.contains("капч") || lw.contains("проверку") || lw.contains("captcha")
            });
            if has_captcha {
                webview_host::show_window();
            } else {
                webview_host::hide_window();
                webview_host::shutdown_if_hidden();
            }
            inbox
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .push(WorkerMsg::SingleDeviceDone(query, final_offers, warnings));
            ctx.request_repaint();
        });
        self.search_abort = Some(handle.abort_handle());
    }

    fn cancel_search(&mut self) {
        if let Some(h) = self.search_abort.take() {
            h.abort();
        }
        self.is_scanning = false;
        self.scan_progress = 0.0;
        self.status_line = "Поиск отменён.".to_string();
        webview_host::hide_window();
        webview_host::shutdown_if_hidden();
    }

    fn ensure_image(&self, ctx: &egui::Context, raw_url: &str) -> Option<egui::TextureHandle> {
        let url = if raw_url.starts_with("//") {
            format!("https:{raw_url}")
        } else {
            raw_url.to_string()
        };
        if url.is_empty() || !is_safe_public_http_url(&url) {
            return None;
        }

        if let Some(entry) = self.img_cache.lock().unwrap_or_else(|e| e.into_inner()).get(&url) {
            return entry.clone();
        }

        {
            let mut loading = self.img_loading.lock().unwrap_or_else(|e| e.into_inner());
            if loading.contains(&url) {
                return None;
            }
            loading.insert(url.clone());
        }

        let client = self.client.clone();
        let cache = self.img_cache.clone();
        let loading = self.img_loading.clone();
        let sem = self.img_sem.clone();
        let ctx_c = ctx.clone();

        self.rt.spawn(async move {
            let _permit = sem.acquire_owned().await;
            let mut loaded: Option<egui::TextureHandle> = None;
            let mut permanent_fail = false;

            for attempt in 0..2 {
                if attempt > 0 {
                    tokio::time::sleep(Duration::from_millis(350)).await;
                }
                let resp = match client
                    .get(&url)
                    .header("Accept", "image/webp,image/png,image/jpeg,*/*;q=0.8")
                    .header("Accept-Language", "ru-RU,ru;q=0.9,en;q=0.8")
                    .timeout(Duration::from_secs(10))
                    .send()
                    .await
                {
                    Ok(r) => r,
                    Err(_) => continue,
                };
                if resp.status().as_u16() == 404 || resp.status().as_u16() == 410 {
                    permanent_fail = true;
                    break;
                }
                if !resp.status().is_success() {
                    continue;
                }
                if resp.content_length().map(|l| l > 8 * 1024 * 1024).unwrap_or(false) {
                    permanent_fail = true;
                    break;
                }
                if let Ok(bytes) = resp.bytes().await {
                    if bytes.len() > 8 * 1024 * 1024 {
                        permanent_fail = true;
                        break;
                    }
                    if let Ok(dyn_img) = image::load_from_memory(&bytes) {
                        let resized = dyn_img
                            .resize(144, 144, image::imageops::FilterType::Triangle)
                            .to_rgba8();
                        let mut canvas = image::RgbaImage::from_pixel(
                            144,
                            144,
                            image::Rgba([20, 20, 32, 255]),
                        );
                        let x_off = ((144 - resized.width()) / 2) as i64;
                        let y_off = ((144 - resized.height()) / 2) as i64;
                        image::imageops::overlay(&mut canvas, &resized, x_off, y_off);
                        let color_img =
                            egui::ColorImage::from_rgba_unmultiplied([144, 144], canvas.as_raw());
                        loaded = Some(ctx_c.load_texture(
                            url.clone(),
                            color_img,
                            egui::TextureOptions::LINEAR,
                        ));
                        break;
                    } else {
                        permanent_fail = true;
                        break;
                    }
                }
            }

            if loaded.is_some() || permanent_fail {
                cache.lock().unwrap_or_else(|e| e.into_inner()).insert(url.clone(), loaded);
            }
            loading.lock().unwrap_or_else(|e| e.into_inner()).remove(&url);
            ctx_c.request_repaint();
        });

        None
    }

    fn drain_inbox(&mut self) {
        let msgs: Vec<WorkerMsg> = self.inbox.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect();
        for msg in msgs {
            match msg {
                WorkerMsg::LocationResolved(loc) => {
                    self.geo_busy = false;
                    self.status_line = format!("Локация: {}", loc.display_name);
                    self.location = loc;
                }
                WorkerMsg::Progress(p, msg) => {
                    self.scan_progress = p.clamp(0.0, 1.0);
                    self.status_line = msg;
                }
                WorkerMsg::SingleDeviceDone(query, offers, warnings) => {
                    self.is_scanning = false;
                    self.scan_progress = 1.0;
                    let count = offers.len();
                    self.offers = offers;
                    self.warnings = warnings;
                    self.status_line = format!("Поиск «{query}» завершён: найдено предложений — {count}");
                }
                WorkerMsg::Finished(text) => {
                    self.is_scanning = false;
                    self.geo_busy = false;
                    self.status_line = text;
                }
            }
        }
    }
}

impl eframe::App for AppState {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_inbox();
        self.save_settings_if_changed();
        handle_borderless_resize(ctx);
        draw_custom_titlebar(ctx, self.app_icon_tex.as_ref());
        let is_max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        if !is_max {
            let rect = ctx.screen_rect();
            ctx.layer_painter(egui::LayerId::new(
                egui::Order::Foreground,
                egui::Id::new("win_border"),
            ))
            .rect_stroke(
                rect.shrink(0.5),
                0.0,
                egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(58, 58, 72)),
            );
        }

        egui::SidePanel::left("controls")
            .resizable(false)
            .exact_width(310.0)
            .frame(
                egui::Frame::side_top_panel(&ctx.style())
                    .fill(egui::Color32::from_rgb(6, 6, 8))
                    .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(36, 36, 46)))
                    .inner_margin(egui::Margin::symmetric(14.0, 10.0)),
            )
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                    .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        ui.label(
                            egui::RichText::new("●")
                                .size(13.0)
                                .color(egui::Color32::from_rgb(250, 250, 252)),
                        );
                        ui.label(
                            egui::RichText::new("Device Price")
                                .strong()
                                .size(17.0)
                                .color(egui::Color32::from_rgb(248, 248, 252)),
                        );
                        ui.label(
                            egui::RichText::new("Finder")
                                .strong()
                                .size(17.0)
                                .color(egui::Color32::from_rgb(175, 175, 188)),
                        );
                    });
                    ui.add_space(6.0);

                    // 1. Маркетплейсы
                    ui.group(|ui| {
                        ui.set_width(ui.available_width());
                        ui.label(egui::RichText::new("1. Маркетплейсы").strong());
                        ui.add_space(4.0);
                        ui.horizontal(|ui| {
                            if ui.add(egui::Button::new("Выбрать все").min_size(egui::vec2(92.0, 20.0))).clicked() {
                                self.use_wb = true;
                                self.use_ozon = true;
                                self.use_ali = true;
                                self.use_ym = true;
                                self.use_avito = true;
                            }
                            if ui.add(egui::Button::new("Снять все").min_size(egui::vec2(82.0, 20.0))).clicked() {
                                self.use_wb = false;
                                self.use_ozon = false;
                                self.use_ali = false;
                                self.use_ym = false;
                                self.use_avito = false;
                            }
                        });
                        ui.add_space(3.0);
                        mp_checkbox_row(ui, &self.mp_icons, Marketplace::Wildberries, &mut self.use_wb);
                        mp_checkbox_row(ui, &self.mp_icons, Marketplace::Ozon, &mut self.use_ozon);
                        mp_checkbox_row(ui, &self.mp_icons, Marketplace::AliExpress, &mut self.use_ali);
                        mp_checkbox_row(ui, &self.mp_icons, Marketplace::YandexMarket, &mut self.use_ym);
                        mp_checkbox_row(ui, &self.mp_icons, Marketplace::Avito, &mut self.use_avito);
                        if self.use_avito {
                            ui.indent("avito_scope_indent", |ui| {
                                ui.radio_value(
                                    &mut self.avito_scope,
                                    AvitoScope::MyCity,
                                    "Только в моём городе",
                                );
                                ui.radio_value(
                                    &mut self.avito_scope,
                                    AvitoScope::AllRussia,
                                    "По всей России",
                                );
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    ui.add_sized(
                                        [68.0, 22.0],
                                        egui::Label::new(
                                            egui::RichText::new("Состояние:")
                                                .small()
                                                .color(egui::Color32::from_rgb(195, 195, 206)),
                                        ),
                                    );
                                    egui::ComboBox::from_id_salt("avito_cond_combo")
                                        .width(150.0)
                                        .selected_text(self.avito_condition.label())
                                        .show_ui(ui, |ui| {
                                            for &cond in AvitoCondition::ALL {
                                                ui.selectable_value(
                                                    &mut self.avito_condition,
                                                    cond,
                                                    cond.label(),
                                                );
                                            }
                                        });
                                });
                                ui.horizontal(|ui| {
                                    ui.add_sized(
                                        [68.0, 22.0],
                                        egui::Label::new(
                                            egui::RichText::new("Категория:")
                                                .small()
                                                .color(egui::Color32::from_rgb(195, 195, 206)),
                                        ),
                                    );
                                    egui::ComboBox::from_id_salt("avito_cat_combo")
                                        .width(150.0)
                                        .selected_text(self.avito_category.label())
                                        .show_ui(ui, |ui| {
                                            for &cat in AvitoCategory::ALL {
                                                ui.selectable_value(
                                                    &mut self.avito_category,
                                                    cat,
                                                    cat.label(),
                                                );
                                            }
                                        });
                                });
                            });
                        }
                    });

                    ui.add_space(4.0);

                    // 2. Город / регион
                    ui.group(|ui| {
                        ui.set_width(ui.available_width());
                        ui.label(egui::RichText::new("2. Город / регион").strong());
                        ui.horizontal(|ui| {
                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut self.address_input)
                                    .desired_width(185.0)
                                    .hint_text("Город (или улица, дом)..."),
                            );
                            if (ui.button("Найти").clicked()
                                || (resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))))
                                && !self.geo_busy
                            {
                                self.resolve_geo(ctx.clone());
                            }
                        });
                        ui.label(
                            egui::RichText::new(format!("📍 {}", short_region_name(&self.location.display_name)))
                                .small()
                                .color(egui::Color32::from_rgb(167, 139, 250)),
                        );
                        if let Some(pvz) = &self.location.nearest_pvz {
                            ui.label(egui::RichText::new(format!("ПВЗ: {pvz}")).weak().small());
                        }
                    });

                    ui.add_space(4.0);

                    // 3. Сортировки и фильтры
                    ui.group(|ui| {
                        ui.set_width(ui.available_width());
                        ui.label(egui::RichText::new("3. Фильтры и сортировка").strong());
                        ui.label("Доставка (цена всегда минимальная):");
                        ui.radio_value(
                            &mut self.delivery_pref,
                            DeliveryPreference::DoesNotMatter,
                            "Всё равно (только мин. цена)",
                        );
                        ui.radio_value(
                            &mut self.delivery_pref,
                            DeliveryPreference::Faster,
                            "Быстрее (сначала быстрая доставка)",
                        );
                        if self.delivery_pref == DeliveryPreference::Faster {
                            ui.indent("fast_deliv_sub", |ui| {
                                ui.radio_value(&mut self.fast_delivery_max, FastDeliveryMaxDays::Any, "Любой срок");
                                ui.radio_value(&mut self.fast_delivery_max, FastDeliveryMaxDays::UpTo3Days, "До 3 дней");
                                ui.radio_value(&mut self.fast_delivery_max, FastDeliveryMaxDays::UpTo7Days, "До недели");
                            });
                        }
                        ui.add_space(4.0);
                        ui.label("Цена доставки:");
                        ui.radio_value(&mut self.delivery_cost_mode, 0, "Любая (платная и бесплатная)");
                        ui.radio_value(&mut self.delivery_cost_mode, 1, "Только бесплатная");
                        ui.horizontal(|ui| {
                            ui.radio_value(&mut self.delivery_cost_mode, 2, "До (₽):");
                            ui.add(
                                egui::TextEdit::singleline(&mut self.delivery_cost_max_input)
                                    .desired_width(60.0),
                            );
                        });
                        ui.add_space(4.0);
                        ui.checkbox(
                            &mut self.hide_ali_combo,
                            "Скрывать AliExpress Комбо-корзину",
                        );
                        ui.checkbox(&mut self.allow_no_reviews, "Показывать товары без отзывов");
                        ui.add_space(4.0);
                        ui.add_space(6.0);
                        ui.label(format!(
                            "Скрывать продавцов с рейтингом < {:.1}",
                            self.min_seller_rating
                        ));
                        ui.add_space(2.0);
                        ui.add(egui::Slider::new(&mut self.min_seller_rating, 3.0..=5.0).step_by(0.1));
                        ui.add_space(6.0);
                    });
                    ui.add_space(8.0);
                });
            });

        egui::CentralPanel::default()
            .frame(
                egui::Frame::central_panel(&ctx.style())
                    .fill(egui::Color32::from_rgb(6, 6, 8))
                    .inner_margin(egui::Margin::symmetric(22.0, 16.0)),
            )
            .show(ctx, |ui| {
            // Декоративное лёгкое облако точек в правом верхнем углу (только в зоне заголовка, не за кнопками)
            paint_dotify_halftone(ui);

            // Заголовок (белый + мягкий серый)
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Поиск")
                        .size(26.0)
                        .color(egui::Color32::from_rgb(250, 250, 252)),
                );
                ui.label(
                    egui::RichText::new("лучших цен")
                        .size(26.0)
                        .color(egui::Color32::from_rgb(175, 175, 188)),
                );
            });
            ui.add_space(8.0);

            // Поисковая строка + белая pill-кнопка «▶ Найти»
            ui.horizontal(|ui| {
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.device_query)
                        .min_size(egui::vec2((ui.available_width() - 112.0).max(160.0), 32.0))
                        .vertical_align(egui::Align::Center)
                        .hint_text("Например: KZ EDC PRO, MCHOSE Jet 75 HE, iPhone 13..."),
                );
                let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let find_btn = egui::Button::new(
                    egui::RichText::new("▶  Найти")
                        .strong()
                        .color(egui::Color32::from_rgb(6, 6, 8)),
                )
                .fill(egui::Color32::from_rgb(250, 250, 252))
                .stroke(egui::Stroke::NONE)
                .rounding(999.0)
                .min_size(egui::vec2(100.0, 32.0));
                if (ui.add_enabled(!self.is_scanning, find_btn).clicked() || enter)
                    && !self.is_scanning
                {
                    self.search_device(ctx.clone());
                }
            });

            ui.add_space(8.0);
            if self.is_scanning {
                let pct = (self.scan_progress * 100.0).round() as u32;
                ui.horizontal(|ui| {
                    let bar_w = (ui.available_width() - 96.0).max(120.0);
                    ui.add_sized(
                        egui::vec2(bar_w, 8.0),
                        egui::ProgressBar::new(self.scan_progress)
                            .desired_height(6.0)
                            .fill(egui::Color32::from_rgb(250, 250, 252))
                            .animate(true),
                    );
                    if ui.button("Отмена").clicked() {
                        self.cancel_search();
                    }
                });
                ui.label(
                    egui::RichText::new(format!("{pct}% · {}", self.status_line))
                        .small()
                        .color(egui::Color32::from_rgb(160, 160, 170)),
                );
            } else {
                ui.label(
                    egui::RichText::new(&self.status_line)
                        .small()
                        .color(egui::Color32::from_rgb(155, 155, 165)),
                );
            }

            if !self.warnings.is_empty() {
                for w in &self.warnings {
                    ui.label(egui::RichText::new(format!("⚠ {w}")).color(egui::Color32::from_rgb(251, 191, 36)).small());
                }
            }

            ui.separator();

            // Область результатов с превью фото
            egui::ScrollArea::vertical().show(ui, |ui| {
                if self.offers.is_empty() {
                    ui.label(egui::RichText::new("Введите название товара сверху и нажмите «Найти».").weak());
                } else {
                    let list_w = (ui.available_width() - 18.0).max(320.0);
                    let offers_snapshot = self.offers.clone();
                    let best_idx = offers_snapshot
                        .iter()
                        .enumerate()
                        .min_by_key(|(_, x)| x.price_rub + x.delivery_cost_rub.unwrap_or(0))
                        .map(|(i, _)| i);
                    for (idx, o) in offers_snapshot.iter().enumerate() {
                        let tex = self.ensure_image(ctx, &o.image_url);
                        render_offer_card(
                            ui,
                            o,
                            tex.as_ref(),
                            &self.mp_icons,
                            idx == 0,
                            best_idx == Some(idx),
                            list_w,
                        );
                        ui.add_space(5.0);
                    }
                }
            });
        });
    }
}

fn render_offer_card(
    ui: &mut egui::Ui,
    o: &Offer,
    tex: Option<&egui::TextureHandle>,
    mp_icons: &HashMap<Marketplace, egui::TextureHandle>,
    highlight: bool,
    is_best: bool,
    card_w: f32,
) {
    let frame = if highlight {
        egui::Frame::none()
            .fill(egui::Color32::from_rgb(18, 18, 22))
            .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(56, 56, 66)))
            .rounding(10.0)
            .inner_margin(egui::Margin::symmetric(12.0, 9.0))
    } else {
        egui::Frame::none()
            .fill(egui::Color32::from_rgb(11, 11, 14))
            .stroke(egui::Stroke::NONE)
            .rounding(10.0)
            .inner_margin(egui::Margin::symmetric(12.0, 9.0))
    };
    let inner_w = (card_w - 24.0).max(260.0);
    frame.show(ui, |ui| {
        ui.set_min_width(inner_w);
        ui.set_max_width(inner_w);
        ui.horizontal(|ui| {
            // Превью фото товара (72×72, скруглённое в стиле Dotify)
            if let Some(t) = tex {
                ui.add(
                    egui::Image::new(t)
                        .fit_to_exact_size(egui::vec2(72.0, 72.0))
                        .rounding(10.0),
                );
            } else {
                let (rect, _) = ui.allocate_exact_size(egui::vec2(72.0, 72.0), egui::Sense::hover());
                ui.painter().rect_filled(
                    rect,
                    10.0,
                    egui::Color32::from_rgb(24, 24, 30),
                );
            }

            let right_w = (inner_w - 84.0).max(160.0);
            ui.vertical(|ui| {
                ui.set_min_width(right_w);
                ui.set_max_width(right_w);
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                        if ui.button("Открыть ↗").clicked() {
                            if o.url.starts_with("https://") || o.url.starts_with("http://") {
                                let _ = open::that(&o.url);
                            }
                        }
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true), |ui| {
                            ui.label(
                                egui::RichText::new(format!("{} ₽", o.price_rub))
                                    .strong()
                                    .size(18.0)
                                    .color(egui::Color32::from_rgb(250, 250, 255)),
                            );
                            if is_best {
                                egui::Frame::none()
                                    .fill(egui::Color32::from_rgba_unmultiplied(74, 222, 128, 32))
                                    .stroke(egui::Stroke::new(1.0, egui::Color32::from_rgb(74, 222, 128)))
                                    .rounding(6.0)
                                    .inner_margin(egui::Margin::symmetric(6.0, 2.0))
                                    .show(ui, |ui| {
                                        ui.label(
                                            egui::RichText::new("Лучшая цена")
                                                .small()
                                                .strong()
                                                .color(egui::Color32::from_rgb(74, 222, 128)),
                                        );
                                    });
                            }
                            if let Some(dc) = o.delivery_cost_rub.filter(|&c| c > 0) {
                                ui.label(
                                    egui::RichText::new(format!("(+{dc} ₽ дост. = {} ₽)", o.price_rub + dc))
                                        .small()
                                        .strong()
                                        .color(egui::Color32::from_rgb(251, 191, 36)),
                                );
                            }
                            if let (Some(pct), Some(rp)) = (o.discount_pct, o.ref_price_rub) {
                                if pct >= 15 {
                                    ui.label(
                                        egui::RichText::new(format!("🔥 -{pct}% (рынок ~{rp} ₽)"))
                                            .strong()
                                            .color(egui::Color32::from_rgb(74, 222, 128)),
                                    );
                                }
                            }
                            if o.is_ali_combo {
                                ui.label(
                                    egui::RichText::new("📦 Комбо-корзина")
                                        .strong()
                                        .color(egui::Color32::from_rgb(251, 191, 36)),
                                );
                            }
                            draw_mp_icon(ui, mp_icons, o.marketplace, 14.0);
                            ui.label(egui::RichText::new(o.marketplace.label()).strong());
                            let short_title = truncate_chars(&o.title, 90);
                            let t_resp = ui.label(&short_title);
                            if short_title != o.title {
                                t_resp.on_hover_text(&o.title);
                            }
                        });
                    });
                });
                if !o.description.is_empty() {
                    let short_desc = truncate_chars(&o.description, 110);
                    let d_resp = ui.label(egui::RichText::new(&short_desc).weak().small());
                    if short_desc != o.description {
                        d_resp.on_hover_text(&o.description);
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    let d_cost = match o.delivery_cost_rub {
                        Some(0) => String::new(),
                        Some(c) => format!(" · доставка ~{c} ₽"),
                        None => {
                            if o.marketplace == Marketplace::YandexMarket
                                && o.delivery_text.to_lowercase().contains("доставка магазина")
                            {
                                " · дост. не проверена".to_string()
                            } else {
                                String::new()
                            }
                        }
                    };
                    let d_disp = format_delivery_with_dates(o);
                    let is_placeholder_deliv = matches!(
                        d_disp.trim(),
                        "см. на Avito" | "см. на WB" | "см. на Ozon" | "доставка AliExpress"
                    ) && d_cost.is_empty();
                    if !is_placeholder_deliv && !d_disp.trim().is_empty() {
                        ui.label(
                            egui::RichText::new(format!("🚚 {}{}", d_disp, d_cost))
                                .strong()
                                .size(13.0)
                                .color(egui::Color32::from_rgb(56, 189, 248)),
                        );
                    }
                    let r_txt = match o.product_rating {
                        Some(r) => format!("⭐ {r:.1} ({} отз.)", o.reviews_count),
                        None => format!("Без рейтинга ({} отз.)", o.reviews_count),
                    };
                    ui.label(egui::RichText::new(r_txt).small());
                    let s_txt = match o.seller_rating {
                        Some(r) => format!("🏪 {} ({r:.1})", o.seller_name),
                        None => format!("🏪 {}", o.seller_name),
                    };
                    ui.label(egui::RichText::new(s_txt).weak().small());
                });
            });
        });
    });
}

fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719468;
    let era = if z >= 0 { z } else { z - 146096 } / 146097;
    let doe = (z - era * 146097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = y + if m <= 2 { 1 } else { 0 };
    (y as i32, m as u32, d as u32)
}

fn ru_month_genitive(m: u32) -> &'static str {
    match m {
        1 => "января",
        2 => "февраля",
        3 => "марта",
        4 => "апреля",
        5 => "мая",
        6 => "июня",
        7 => "июля",
        8 => "августа",
        9 => "сентября",
        10 => "октября",
        11 => "ноября",
        _ => "декабря",
    }
}

fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = y as i64 - if m <= 2 { 1 } else { 0 };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = (y - era * 400) as u64;
    let m = m as u64;
    let d = d as u64;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146097 + doe as i64 - 719468
}

fn parse_ru_month(s: &str) -> Option<u32> {
    let low = s.to_lowercase();
    for (prefix, m) in [
        ("янв", 1),
        ("фев", 2),
        ("мар", 3),
        ("апр", 4),
        ("мая", 5),
        ("май", 5),
        ("июн", 6),
        ("июл", 7),
        ("авг", 8),
        ("сен", 9),
        ("окт", 10),
        ("ноя", 11),
        ("дек", 12),
    ] {
        if low.contains(prefix) {
            return Some(m);
        }
    }
    None
}

fn format_range(d1: u32, m1: u32, d2: u32, m2: u32) -> String {
    if m1 == m2 {
        format!("с {d1} по {d2} {}", ru_month_genitive(m1))
    } else {
        format!("с {d1} {} по {d2} {}", ru_month_genitive(m1), ru_month_genitive(m2))
    }
}

fn format_delivery_with_dates(o: &Offer) -> String {
    let clean_text = o
        .delivery_text
        .replace(", бесплатно", "")
        .replace("бесплатно", "")
        .trim()
        .trim_end_matches(',')
        .trim()
        .to_string();
    let base = if clean_text.is_empty() {
        o.delivery_text.clone()
    } else {
        clean_text
    };
    let low = base.to_lowercase();

    let now_days = (std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0) as i64
        + 3 * 3600)
        / 86400;
    let (cur_y, cur_m, _) = civil_from_days(now_days);

    if low.contains("послезавтра") {
        let (_, m, d) = civil_from_days(now_days + 2);
        return format!("послезавтра ({d} {})", ru_month_genitive(m));
    }
    if low.contains("завтра") {
        let (_, m, d) = civil_from_days(now_days + 1);
        return format!("завтра ({d} {})", ru_month_genitive(m));
    }
    if low.contains("сегодня") {
        let (_, m, d) = civil_from_days(now_days);
        return format!("сегодня ({d} {})", ru_month_genitive(m));
    }

    // Если написано «С 26 декабря» или одиночная дата «8 января» (больше чем через 2 дня) — разворачиваем в «с X по Y»
    let stripped = low.strip_prefix("с ").unwrap_or(low.as_str()).trim();
    let has_verified = low.contains("✔ проверено");
    let clean_stripped = stripped.replace("· ✔ проверено", "").replace("✔ проверено", "").trim().to_string();
    if !clean_stripped.contains("по ") && !clean_stripped.contains('–') && !clean_stripped.contains('-') {
        let parts: Vec<&str> = clean_stripped.split_whitespace().collect();
        if parts.len() >= 2 {
            if let (Ok(d1), Some(m1)) = (parts[0].parse::<u32>(), parse_ru_month(parts[1])) {
                if (1..=31).contains(&d1) {
                    let y1 = if m1 < cur_m && cur_m >= 11 { cur_y + 1 } else { cur_y };
                    let z1 = days_from_civil(y1, m1, d1);
                    let diff = z1 - now_days;
                    let core = if diff <= 2 && !low.starts_with("с ") {
                        format!("{d1} {}", ru_month_genitive(m1))
                    } else {
                        let (_, m2, d2) = civil_from_days(z1 + 3);
                        format_range(d1, m1, d2, m2)
                    };
                    return if has_verified { format!("{core} · ✔ проверено") } else { core };
                }
            }
        }
    }

    let has_range = low.contains("по ") || base.contains('–') || base.contains('-');
    let has_date = parse_ru_month(&low).is_some();
    if has_range || (has_date && o.delivery_hours.is_none()) {
        return base;
    }

    let Some(hours) = o.delivery_hours else {
        return base;
    };
    let days = ((hours + 23) / 24).max(1) as i64;
    if days <= 1 {
        let (_, m1, d1) = civil_from_days(now_days + 1);
        return format!("завтра ({d1} {})", ru_month_genitive(m1));
    }
    if low.contains("до ") {
        let start_off = (days / 2).max(2);
        let (_, m1, d1) = civil_from_days(now_days + start_off);
        let (_, m2, d2) = civil_from_days(now_days + days);
        return format!("{} ({})", format_range(d1, m1, d2, m2), base);
    }
    let (_, m1, d1) = civil_from_days(now_days + days);
    let (_, m2, d2) = civil_from_days(now_days + days + 2);
    format_range(d1, m1, d2, m2)
}

fn setup_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    for path in [
        r"C:\Windows\Fonts\segoeui.ttf",
        r"C:\Windows\Fonts\arial.ttf",
        r"C:\Windows\Fonts\tahoma.ttf",
    ] {
        if let Ok(bytes) = std::fs::read(path) {
            fonts
                .font_data
                .insert("win_font".to_owned(), egui::FontData::from_owned(bytes));
            fonts
                .families
                .entry(egui::FontFamily::Proportional)
                .or_default()
                .insert(0, "win_font".to_owned());
            fonts
                .families
                .entry(egui::FontFamily::Monospace)
                .or_default()
                .push("win_font".to_owned());
            break;
        }
    }
    ctx.set_fonts(fonts);
}

fn paint_dotify_halftone(ui: &egui::Ui) {
    let rect = ui.max_rect();
    let painter = ui.painter();
    let cx = rect.right() - 64.0;
    let cy = rect.top() + 16.0;
    let step = 5.0_f32;
    let cols = 22_i32;
    let rows = 6_i32;
    for r in 0..rows {
        for c in 0..cols {
            let x = cx - (cols as f32 * step) * 0.5 + c as f32 * step;
            let y = cy - (rows as f32 * step) * 0.5 + r as f32 * step;
            let dx = (x - cx) / 56.0;
            let dy = (y - cy) / 15.0;
            let dist = (dx * dx + dy * dy).sqrt();
            if dist > 1.0 {
                continue;
            }
            let intensity = (1.0 - dist).clamp(0.0, 1.0);
            let alpha = (intensity * 55.0) as u8;
            let radius = 0.6 + intensity * 0.9;
            if alpha > 5 {
                painter.circle_filled(
                    egui::pos2(x, y),
                    radius,
                    egui::Color32::from_rgba_unmultiplied(240, 240, 248, alpha),
                );
            }
        }
    }
}

fn is_safe_public_http_url(u: &str) -> bool {
    let rest = if let Some(r) = u.strip_prefix("https://") {
        r
    } else if let Some(r) = u.strip_prefix("http://") {
        r
    } else {
        return false;
    };
    let host_port = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host = host_port
        .rsplit('@')
        .next()
        .unwrap_or("")
        .split(':')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase();
    if host.is_empty()
        || host == "localhost"
        || host == "0.0.0.0"
        || host.starts_with("127.")
        || host.starts_with("169.254.")
        || host.starts_with("10.")
        || host.starts_with("192.168.")
        || host.contains('[')
        || host == "::1"
    {
        return false;
    }
    true
}

fn truncate_chars(s: &str, max_chars: usize) -> String {
    let trimmed = s.trim();
    if trimmed.chars().count() <= max_chars {
        return trimmed.to_string();
    }
    let prefix: String = trimmed.chars().take(max_chars).collect();
    if let Some(pos) = prefix.rfind([' ', ',', ';', '·']) {
        if pos > max_chars / 2 {
            return format!("{}…", prefix[..pos].trim_end_matches([' ', ',', ';', '·']));
        }
    }
    format!("{}…", prefix.trim_end())
}

fn short_region_name(display_name: &str) -> String {
    let parts: Vec<&str> = display_name
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    if let Some(region) = parts.iter().find(|p| {
        let low = p.to_lowercase();
        low.contains("область")
            || low.contains("край")
            || low.contains("республика")
            || low.contains("автономный округ")
            || low.contains("автономная область")
    }) {
        return (*region).to_string();
    }
    parts
        .first()
        .copied()
        .unwrap_or(display_name)
        .to_string()
}

fn load_tex_from_png(
    ctx: &egui::Context,
    id: &str,
    bytes: &[u8],
) -> Option<egui::TextureHandle> {
    let img = image::load_from_memory(bytes).ok()?;
    let rgba = img.to_rgba8();
    let size = [rgba.width() as usize, rgba.height() as usize];
    let color_img = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
    Some(ctx.load_texture(id, color_img, egui::TextureOptions::LINEAR))
}

fn handle_borderless_resize(ctx: &egui::Context) {
    let (is_max, rect, pointer_pos, primary_pressed) = ctx.input(|i| {
        (
            i.viewport().maximized.unwrap_or(false),
            i.screen_rect(),
            i.pointer.hover_pos(),
            i.pointer.primary_pressed(),
        )
    });
    if is_max {
        return;
    }
    let Some(pos) = pointer_pos else {
        return;
    };
    let m = 5.0;
    let left = pos.x <= rect.left() + m;
    let right = pos.x >= rect.right() - m;
    let top = pos.y <= rect.top() + m;
    let bottom = pos.y >= rect.bottom() - m;
    let dir = match (left, right, top, bottom) {
        (true, _, true, _) => Some(egui::ResizeDirection::NorthWest),
        (_, true, true, _) => Some(egui::ResizeDirection::NorthEast),
        (true, _, _, true) => Some(egui::ResizeDirection::SouthWest),
        (_, true, _, true) => Some(egui::ResizeDirection::SouthEast),
        (true, _, _, _) => Some(egui::ResizeDirection::West),
        (_, true, _, _) => Some(egui::ResizeDirection::East),
        (_, _, true, _) => Some(egui::ResizeDirection::North),
        (_, _, _, true) => Some(egui::ResizeDirection::South),
        _ => None,
    };
    if let Some(d) = dir {
        let icon = match d {
            egui::ResizeDirection::North | egui::ResizeDirection::South => egui::CursorIcon::ResizeVertical,
            egui::ResizeDirection::East | egui::ResizeDirection::West => egui::CursorIcon::ResizeHorizontal,
            egui::ResizeDirection::NorthWest | egui::ResizeDirection::SouthEast => egui::CursorIcon::ResizeNwSe,
            egui::ResizeDirection::NorthEast | egui::ResizeDirection::SouthWest => egui::CursorIcon::ResizeNeSw,
        };
        ctx.set_cursor_icon(icon);
        if primary_pressed {
            ctx.send_viewport_cmd(egui::ViewportCommand::BeginResize(d));
        }
    }
}

fn draw_custom_titlebar(ctx: &egui::Context, icon_tex: Option<&egui::TextureHandle>) {
    let is_max = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
    egui::TopBottomPanel::top("custom_titlebar")
        .exact_height(34.0)
        .frame(
            egui::Frame::none()
                .fill(egui::Color32::from_rgb(8, 8, 11))
                .stroke(egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(36, 36, 46)))
                .inner_margin(egui::Margin {
                    left: 12.0,
                    right: 6.0,
                    top: 0.0,
                    bottom: 0.0,
                }),
        )
        .show(ctx, |ui| {
            let full_rect = ui.max_rect();
            let btns_w = 120.0;
            let drag_rect = egui::Rect::from_min_max(
                full_rect.min,
                egui::pos2((full_rect.max.x - btns_w).max(full_rect.min.x), full_rect.max.y),
            );
            let drag_resp = ui.interact(
                drag_rect,
                ui.id().with("tb_drag"),
                egui::Sense::click_and_drag(),
            );
            if drag_resp.drag_started_by(egui::PointerButton::Primary) {
                ctx.send_viewport_cmd(egui::ViewportCommand::StartDrag);
            }
            if drag_resp.double_clicked() {
                ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!is_max));
            }

            ui.horizontal_centered(|ui| {
                let _ = icon_tex;
                let (logo_rect, _) = ui.allocate_exact_size(egui::vec2(18.0, 18.0), egui::Sense::hover());
                let p = ui.painter();
                p.rect_filled(logo_rect, 4.5, egui::Color32::from_rgb(18, 18, 26));
                p.rect_stroke(logo_rect.shrink(0.5), 4.5, egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(66, 66, 84)));
                let lc = egui::pos2(logo_rect.center().x - 1.2, logo_rect.center().y - 1.2);
                p.circle_stroke(lc, 3.8, egui::Stroke::new(1.5_f32, egui::Color32::from_rgb(245, 245, 252)));
                p.circle_filled(lc, 1.3, egui::Color32::from_rgb(74, 222, 128));
                p.line_segment(
                    [egui::pos2(lc.x + 2.8, lc.y + 2.8), egui::pos2(lc.x + 5.7, lc.y + 5.7)],
                    egui::Stroke::new(1.7_f32, egui::Color32::from_rgb(245, 245, 252)),
                );
                ui.add_space(2.0);
                ui.label(
                    egui::RichText::new("Device Price Finder")
                        .size(12.5)
                        .strong()
                        .color(egui::Color32::from_rgb(220, 220, 232)),
                );

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    let btn_size = egui::vec2(36.0, 26.0);

                    // Close (X) — vector icon
                    let (close_rect, close_resp) = ui.allocate_exact_size(btn_size, egui::Sense::click());
                    let close_color = if close_resp.hovered() {
                        ui.painter().rect_filled(
                            close_rect,
                            6.0,
                            egui::Color32::from_rgba_unmultiplied(220, 38, 38, 210),
                        );
                        egui::Color32::WHITE
                    } else {
                        egui::Color32::from_rgb(200, 200, 214)
                    };
                    let cc = close_rect.center();
                    let r = 4.5;
                    let close_stroke = egui::Stroke::new(1.3_f32, close_color);
                    ui.painter().line_segment([egui::pos2(cc.x - r, cc.y - r), egui::pos2(cc.x + r, cc.y + r)], close_stroke);
                    ui.painter().line_segment([egui::pos2(cc.x + r, cc.y - r), egui::pos2(cc.x - r, cc.y + r)], close_stroke);
                    if close_resp.clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                    }

                    // Maximize / Restore — vector icon
                    let (max_rect, max_resp) = ui.allocate_exact_size(btn_size, egui::Sense::click());
                    let max_color = if max_resp.hovered() {
                        ui.painter().rect_filled(
                            max_rect,
                            6.0,
                            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 22),
                        );
                        egui::Color32::WHITE
                    } else {
                        egui::Color32::from_rgb(190, 190, 204)
                    };
                    let mc = max_rect.center();
                    let max_stroke = egui::Stroke::new(1.2_f32, max_color);
                    if is_max {
                        let back = egui::Rect::from_center_size(egui::pos2(mc.x + 1.5, mc.y - 1.5), egui::vec2(7.5, 7.5));
                        let front = egui::Rect::from_center_size(egui::pos2(mc.x - 1.5, mc.y + 1.5), egui::vec2(7.5, 7.5));
                        ui.painter().rect_stroke(back, 1.0, max_stroke);
                        ui.painter().rect_filled(front, 1.0, egui::Color32::from_rgb(8, 8, 11));
                        ui.painter().rect_stroke(front, 1.0, max_stroke);
                    } else {
                        let box_r = egui::Rect::from_center_size(mc, egui::vec2(9.0, 9.0));
                        ui.painter().rect_stroke(box_r, 1.0, max_stroke);
                    }
                    if max_resp.clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Maximized(!is_max));
                    }

                    // Minimize (—) — vector icon
                    let (min_rect, min_resp) = ui.allocate_exact_size(btn_size, egui::Sense::click());
                    let min_color = if min_resp.hovered() {
                        ui.painter().rect_filled(
                            min_rect,
                            6.0,
                            egui::Color32::from_rgba_unmultiplied(255, 255, 255, 22),
                        );
                        egui::Color32::WHITE
                    } else {
                        egui::Color32::from_rgb(190, 190, 204)
                    };
                    let nc = min_rect.center();
                    ui.painter().line_segment(
                        [egui::pos2(nc.x - 5.0, nc.y + 0.5), egui::pos2(nc.x + 5.0, nc.y + 0.5)],
                        egui::Stroke::new(1.3_f32, min_color),
                    );
                    if min_resp.clicked() {
                        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(true));
                    }
                });
            });
        });
}

fn load_mp_icons(ctx: &egui::Context) -> HashMap<Marketplace, egui::TextureHandle> {
    let entries: [(Marketplace, &str, &[u8]); 5] = [
        (Marketplace::Wildberries, "mp_wb", include_bytes!("../assets/icons/wb.png")),
        (Marketplace::Ozon, "mp_ozon", include_bytes!("../assets/icons/ozon.png")),
        (Marketplace::AliExpress, "mp_ali", include_bytes!("../assets/icons/ali.png")),
        (Marketplace::YandexMarket, "mp_ym", include_bytes!("../assets/icons/ym.png")),
        (Marketplace::Avito, "mp_avito", include_bytes!("../assets/icons/avito.png")),
    ];
    let mut map = HashMap::new();
    for (mp, id, bytes) in entries {
        if let Ok(img) = image::load_from_memory(bytes) {
            let rgba = img.to_rgba8();
            let size = [rgba.width() as usize, rgba.height() as usize];
            let color_img = egui::ColorImage::from_rgba_unmultiplied(size, rgba.as_raw());
            let tex = ctx.load_texture(id, color_img, egui::TextureOptions::LINEAR);
            map.insert(mp, tex);
        }
    }
    map
}

fn draw_mp_icon(
    ui: &mut egui::Ui,
    icons: &HashMap<Marketplace, egui::TextureHandle>,
    mp: Marketplace,
    size: f32,
) {
    if let Some(tex) = icons.get(&mp) {
        ui.add(egui::Image::new((tex.id(), egui::vec2(size, size))).rounding(3.0));
    }
}

fn mp_checkbox_row(
    ui: &mut egui::Ui,
    icons: &HashMap<Marketplace, egui::TextureHandle>,
    mp: Marketplace,
    checked: &mut bool,
) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 6.0;
        ui.checkbox(checked, "");
        draw_mp_icon(ui, icons, mp, 15.0);
        if ui.add(egui::Label::new(mp.label()).sense(egui::Sense::click())).clicked() {
            *checked = !*checked;
        }
    });
}

fn setup_style(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.visuals = egui::Visuals::dark();
    style.visuals.panel_fill = egui::Color32::from_rgb(9, 9, 12);
    style.visuals.window_fill = egui::Color32::from_rgb(16, 16, 20);
    style.visuals.extreme_bg_color = egui::Color32::from_rgb(20, 20, 26);
    style.visuals.faint_bg_color = egui::Color32::from_rgb(14, 14, 18);
    style.visuals.selection.bg_fill = egui::Color32::from_rgb(68, 68, 82);
    style.visuals.selection.stroke = egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(245, 245, 250));

    style.visuals.widgets.noninteractive.bg_fill = egui::Color32::from_rgb(14, 14, 18);
    style.visuals.widgets.noninteractive.bg_stroke =
        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(32, 32, 38));
    style.visuals.widgets.noninteractive.fg_stroke =
        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(205, 205, 214));
    style.visuals.widgets.noninteractive.rounding = egui::Rounding::same(10.0);

    style.visuals.widgets.inactive.bg_fill = egui::Color32::from_rgb(26, 26, 32);
    style.visuals.widgets.inactive.bg_stroke =
        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(54, 54, 64));
    style.visuals.widgets.inactive.fg_stroke =
        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(242, 242, 248));
    style.visuals.widgets.inactive.rounding = egui::Rounding::same(6.0);

    style.visuals.widgets.hovered.bg_fill = egui::Color32::from_rgb(38, 38, 46);
    style.visuals.widgets.hovered.bg_stroke =
        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(110, 110, 126));
    style.visuals.widgets.hovered.fg_stroke =
        egui::Stroke::new(1.0_f32, egui::Color32::WHITE);
    style.visuals.widgets.hovered.rounding = egui::Rounding::same(6.0);

    style.visuals.widgets.active.bg_fill = egui::Color32::from_rgb(50, 50, 60);
    style.visuals.widgets.active.bg_stroke =
        egui::Stroke::new(1.0_f32, egui::Color32::from_rgb(210, 210, 224));
    style.visuals.widgets.active.rounding = egui::Rounding::same(6.0);
    ctx.set_style(style);
}

fn run_diag(query: &str, geo_q: &str) -> anyhow::Result<()> {
    browser::set_captcha_interactive(false);
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;
    let client = Client::builder()
        .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36")
        .timeout(Duration::from_secs(20))
        .build()?;

    let mut log = String::new();
    rt.block_on(async {
        let b_msg = browser::launch_verification_browser(
            &client,
            &[
                "https://www.wildberries.ru/",
                "https://www.ozon.ru/",
                "https://aliexpress.ru/",
                "https://market.yandex.ru/",
                "https://www.avito.ru/",
            ],
        )
        .await;
        log.push_str(&format!("Browser: {:?}\n", b_msg));
        tokio::time::sleep(Duration::from_secs(2)).await;

        let (loc, _) = match geo::resolve_location(&client, geo_q).await {
            Ok(v) => v,
            Err(e) => {
                log.push_str(&format!("Geo({geo_q}) ERR: {e}\n"));
                return;
            }
        };
        log.push_str(&format!(
            "Geo({geo_q}): {} | wb_dest={} | ym_lr={}\n",
            loc.display_name, loc.wb_dest, loc.ym_region_id
        ));

        let cfg = SearchConfig {
            marketplaces: vec![
                Marketplace::Wildberries,
                Marketplace::Ozon,
                Marketplace::AliExpress,
                Marketplace::YandexMarket,
                Marketplace::Avito,
            ],
            location: loc,
            delivery_pref: DeliveryPreference::DoesNotMatter,
            fast_delivery_max: FastDeliveryMaxDays::Any,
            delivery_cost_filter: DeliveryCostFilter::Any,
            avito_scope: AvitoScope::AllRussia,
            avito_condition: AvitoCondition::Any,
            avito_category: AvitoCategory::All,
            only_great_deals: false,
            min_deal_discount_pct: 30,
            hide_ali_combo: false,
            min_seller_rating: 4.3,
            allow_no_reviews: true,
            min_product_rating: 4.0,
        };

        let (raw, warns) = markets::search_all(&client, query, &cfg).await;
        log.push_str(&format!("Raw offers for '{query}': {}\n", raw.len()));
        let raw_ozon: Vec<_> = raw.iter().filter(|o| o.marketplace == Marketplace::Ozon).collect();
        log.push_str(&format!("Raw Ozon: {}\n", raw_ozon.len()));
        for o in raw_ozon.iter().take(8) {
            log.push_str(&format!("  RAW OZON: {} ₽ | {} | rev={}\n", o.price_rub, o.title, o.reviews_count));
        }
        let raw_ali: Vec<_> = raw.iter().filter(|o| o.marketplace == Marketplace::AliExpress).collect();
        log.push_str(&format!("Raw Ali: {}\n", raw_ali.len()));
        for o in raw_ali.iter().take(8) {
            log.push_str(&format!("  RAW ALI: {} ₽ | {} | combo={}\n", o.price_rub, o.title, o.is_ali_combo));
        }
        let raw_ym: Vec<_> = raw.iter().filter(|o| o.marketplace == Marketplace::YandexMarket).collect();
        log.push_str(&format!("Raw YM: {}\n", raw_ym.len()));
        for o in raw_ym.iter().take(12) {
            log.push_str(&format!("  RAW YM: {} ₽ | {}\n", o.price_rub, o.title));
        }
        for w in &warns {
            log.push_str(&format!("  WARN: {w}\n"));
        }
        let filtered = filter::filter_and_sort(query, None, None, raw, &cfg);
        let (verified, vwarns) = verify::verify_top_offers(&client, query, None, filtered, &cfg, 3).await;
        for w in &vwarns {
            log.push_str(&format!("  VERIFY WARN: {w}\n"));
        }
        let final_offers = filter::annotate_and_filter_deals(verified, None, &cfg);
        log.push_str(&format!("Final offers: {}\n", final_offers.len()));
        let mut empty_by_mp: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        let mut total_by_mp: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
        for o in &final_offers {
            let k = o.marketplace.to_string();
            *total_by_mp.entry(k.clone()).or_default() += 1;
            if o.image_url.is_empty() {
                *empty_by_mp.entry(k).or_default() += 1;
            }
        }
        for (mp, tot) in &total_by_mp {
            let emp = empty_by_mp.get(mp).copied().unwrap_or(0);
            log.push_str(&format!("  IMG STATS [{mp}]: total={tot}, empty_img={emp}\n"));
        }
        for o in final_offers.iter().take(12) {
            log.push_str(&format!(
                "  OK [{}] {} ₽ | {} | img={}\n",
                o.marketplace, o.price_rub, o.title, o.image_url
            ));
        }
        for o in final_offers.iter().filter(|o| o.marketplace == models::Marketplace::Ozon).take(5) {
            log.push_str(&format!("  OZON TOP: {} ₽ | {} | deliv={}\n", o.price_rub, o.title, format_delivery_with_dates(o)));
        }
        for o in final_offers.iter().filter(|o| o.marketplace == models::Marketplace::Wildberries).take(5) {
            log.push_str(&format!("  WB TOP: {} ₽ | {} | deliv={}\n", o.price_rub, o.title, format_delivery_with_dates(o)));
        }
        for o in final_offers.iter().filter(|o| o.marketplace == models::Marketplace::AliExpress).take(5) {
            log.push_str(&format!("  ALI TOP: {} ₽ | {} | rev={}\n", o.price_rub, o.title, o.reviews_count));
        }
        for o in final_offers.iter().filter(|o| o.marketplace == models::Marketplace::YandexMarket).take(5) {
            log.push_str(&format!("  YM TOP: {} ₽ | {} | rev={}\n", o.price_rub, o.title, o.reviews_count));
        }
        let mut img_ok = 0usize;
        let mut img_fail = 0usize;
        for o in final_offers.iter().filter(|o| !o.image_url.is_empty()).take(15) {
            let u = if o.image_url.starts_with("//") {
                format!("https:{}", o.image_url)
            } else {
                o.image_url.clone()
            };
            match client
                .get(&u)
                .header("Accept", "image/webp,image/png,image/jpeg,*/*;q=0.8")
                .timeout(Duration::from_secs(8))
                .send()
                .await
            {
                Ok(r) if r.status().is_success() => {
                    let st = r.status();
                    match r.bytes().await {
                        Ok(b) => match image::load_from_memory(&b) {
                            Ok(_) => img_ok += 1,
                            Err(e) => {
                                img_fail += 1;
                                log.push_str(&format!("  IMG DECODE ERR [{}] ({st}): {e} | {u}\n", o.marketplace));
                            }
                        },
                        Err(e) => {
                            img_fail += 1;
                            log.push_str(&format!("  IMG BYTES ERR [{}]: {e} | {u}\n", o.marketplace));
                        }
                    }
                }
                Ok(r) => {
                    img_fail += 1;
                    log.push_str(&format!("  IMG HTTP {} [{}]: {u}\n", r.status(), o.marketplace));
                }
                Err(e) => {
                    img_fail += 1;
                    log.push_str(&format!("  IMG REQ ERR [{}]: {e} | {u}\n", o.marketplace));
                }
            }
        }
        log.push_str(&format!("IMG FETCH TEST (first 15): ok={img_ok}, fail={img_fail}\n"));
    });

    webview_host::hide_window();
    webview_host::shutdown_if_hidden();
    std::fs::write("diag.log", log)?;
    Ok(())
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--diag") {
        let q = args.get(pos + 1).map(|s| s.as_str()).unwrap_or("KZ EDC PRO");
        let geo_q = args.get(pos + 2).map(|s| s.as_str()).unwrap_or("Москва");
        let _ = run_diag(q, geo_q);
        return Ok(());
    }
    let mut viewport = egui::ViewportBuilder::default()
        .with_decorations(false)
        .with_resizable(true)
        .with_inner_size([1120.0, 742.0])
        .with_min_inner_size([860.0, 580.0]);
    if let Ok(icon) = eframe::icon_data::from_png_bytes(include_bytes!("../assets/app.png")) {
        viewport = viewport.with_icon(icon);
    }
    let opts = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };
    eframe::run_native(
        "Device Price Finder",
        opts,
        Box::new(|cc| Ok(Box::new(AppState::new(cc)))),
    )
}
