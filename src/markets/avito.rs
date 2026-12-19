use crate::browser;
use crate::models::{AvitoCondition, AvitoScope, Marketplace, Offer, SearchConfig};
use anyhow::{bail, Result};
use reqwest::Client;
use serde_json::Value;

pub async fn search(client: &Client, query: &str, cfg: &SearchConfig) -> Result<Vec<Offer>> {
    if !browser::is_browser_ready(client).await {
        bail!("нужен браузер — нажмите «🌐 Открыть браузер для проверок»");
    }

    let is_my_city = cfg.avito_scope == AvitoScope::MyCity;
    let region_slug = match cfg.avito_scope {
        AvitoScope::MyCity => cfg.location.avito_slug.as_str(),
        AvitoScope::AllRussia => "rossiya",
    };

    // s=1 — сортировка по цене (дешевле), с опциональной категорией и фильтром состояния
    let cat_slug = cfg.avito_category.slug();
    let mut url = if cat_slug.is_empty() {
        format!("https://www.avito.ru/{region_slug}?q={}&s=1", urlencoding::encode(query))
    } else {
        format!(
            "https://www.avito.ru/{region_slug}/{cat_slug}?q={}&s=1",
            urlencoding::encode(query)
        )
    };
    if is_my_city {
        url.push_str("&localPriority=1");
    }

    let want_labels: &[&str] = match cfg.avito_condition {
        AvitoCondition::Any => &[],
        AvitoCondition::NewOnly => &["Новое", "Новые"],
        AvitoCondition::LikeNew => &["Как новое"],
        AvitoCondition::Excellent => &["Отличное"],
        AvitoCondition::Good => &["Хорошее"],
        AvitoCondition::Satisfactory => &["Удовлетворительное"],
        AvitoCondition::UsedOnly => &["Б/у", "С пробегом"],
        AvitoCondition::NeedsRepair => &["Требует ремонта", "На запчасти"],
    };

    let js_dom = format!(
        r#"(async () => {{
        const fullBody = document.body?.innerText || '';
        const t = (document.title || '') + ' ' + fullBody.slice(0, 1200);
        if (/доступ ограничен|проблем[аы]?\s+с\s+ip|firewall|captcha|я не робот|подтвердите, что вы не робот/i.test(t) || location.href.includes('captcha')) {{
            return {{ captcha: true }};
        }}
        const cards0 = document.querySelectorAll('[data-marker="item"], [data-item-id]').length;
        if (cards0 === 0) {{
            const bodyLow = fullBody.slice(0, 6000);
            const noRes = /ничего не найдено|ничего не нашлось|по вашему запросу ничего|объявлений не найдено|попробуйте изменить запрос/i.test(bodyLow);
            const otherOnly = {is_my_city} && /в других городах|из других регионов|товары с доставкой из других/i.test(bodyLow);
            return {{ items: [], noResults: noRes, otherCitiesOnly: otherOnly }};
        }}
        const wants = {wants_json};
        let filterApplied = false;
        if (wants.length > 0 && window.__avitoCondApplied !== wants[0]) {{
            const findCondBtn = () => Array.from(document.querySelectorAll('button, a, label, span[role="button"]'))
                .find(el => wants.some(w => (el.innerText || '').trim() === w));
            let hit = findCondBtn();
            if (!hit) {{
                const condToggle = Array.from(document.querySelectorAll('button, [role="button"], span'))
                    .find(el => /^Состояние$/i.test((el.innerText || '').trim()));
                if (condToggle) {{
                    condToggle.click();
                    await new Promise(r => setTimeout(r, 350));
                    hit = findCondBtn();
                }}
            }}
            if (hit) {{
                window.__avitoCondApplied = wants[0];
                hit.click();
                await new Promise(r => setTimeout(r, 350));
                const sub = document.querySelector('[data-marker="search-filters/submit-button"], button[data-marker*="submit"]');
                if (sub) sub.click();
                await new Promise(r => setTimeout(r, 1300));
                filterApplied = true;
            }}
        }} else if (wants.length > 0 && window.__avitoCondApplied === wants[0]) {{
            filterApplied = true;
        }}
        const serpRoot = document.querySelector('[data-marker="catalog-serp"]') || document;
        let cards = Array.from(serpRoot.querySelectorAll('[data-marker="item"], [data-item-id]'));
        let otherCitiesOnly = false;
        if ({is_my_city} && cards.length > 0) {{
            const stopEl = Array.from(serpRoot.querySelectorAll('h2, h3, [data-marker*="header"], [data-marker*="other-regions"], [class*="items-header"], [class*="subTitle"]'))
                .find(el => {{
                    if (el.closest('[data-marker="item"], [data-marker*="filter"], form')) return false;
                    const txt = (el.textContent || '').replace(/\s+/g, ' ').trim();
                    return txt.length > 6 && txt.length < 140 && /в других городах|из других регионов|товары с доставкой из других/i.test(txt);
                }});
            if (stopEl) {{
                cards = cards.filter(c => (c.compareDocumentPosition(stopEl) & Node.DOCUMENT_POSITION_FOLLOWING) !== 0);
                if (cards.length === 0) otherCitiesOnly = true;
            }}
        }}
        if (cards.length === 0) {{
            const bodyLow = fullBody.slice(0, 6000);
            const noRes = /ничего не найдено|ничего не нашлось|по вашему запросу ничего|объявлений не найдено|попробуйте изменить запрос/i.test(bodyLow);
            return {{ items: [], noResults: noRes, otherCitiesOnly }};
        }}
        for (const frac of [0.25, 0.5, 0.75, 1.0]) {{
            window.scrollTo(0, document.body.scrollHeight * frac);
            await new Promise(r => setTimeout(r, 60));
        }}
        window.scrollTo(0, 0);
        const pickImg = (root) => {{
            const imgs = Array.from(root.querySelectorAll('img'));
            let best = '';
            let bestScore = -1;
            for (const i of imgs) {{
                const srcset = i.getAttribute('srcset') || i.getAttribute('data-srcset') || '';
                const ssUrl = srcset ? srcset.split(',')[0].trim().split(/\s+/)[0] : '';
                const u = i.currentSrc || i.getAttribute('src') || i.getAttribute('data-src') || i.getAttribute('data-lazy-src') || ssUrl || '';
                if (!u || u.startsWith('data:') || /\.svg(\?|$)/i.test(u) || /badge|icon|logo|flag|sprite/i.test(u)) continue;
                const r = i.getBoundingClientRect();
                const area = (r.width || 0) * (r.height || 0);
                const score = area > 0 ? area : 100;
                if (score > bestScore) {{ bestScore = score; best = u; }}
            }}
            if (!best) {{
                const srcEl = root.querySelector('picture source[srcset], [data-marker^="slider-image/image-"]');
                if (srcEl) {{
                    const dm = srcEl.getAttribute('data-marker') || '';
                    if (dm.startsWith('slider-image/image-https')) {{
                        best = dm.slice('slider-image/image-'.length);
                    }} else {{
                        const ss = srcEl.getAttribute('srcset') || '';
                        best = ss ? ss.split(',')[0].trim().split(/\s+/)[0] : '';
                    }}
                }}
            }}
            return best;
        }};
        const items = [];
        for (const c of cards.slice(0, 40)) {{
            const cText = (c.innerText || '').replace(/\s+/g, ' ');
            if (/зарезервирован|бронь|только\s+(?:на\s+)?обмен/i.test(cText) || c.querySelector('[data-marker*="reserved"]')) {{
                continue;
            }}
            const titleEl = c.querySelector('[data-marker="item-title"], [itemprop="name"], h3');
            const a = c.querySelector('a[data-marker="item-title"], h3 a, a[itemprop="url"][title], a[itemprop="url"]');
            if (!a) continue;
            const href = (a.getAttribute('href') || '').split('?')[0];
            const rawTitle = (titleEl?.getAttribute('title') || titleEl?.innerText || a.getAttribute('title') || '').trim();
            const title = /^ещ[её]\s*\d+\s*фото/i.test(rawTitle) ? '' : rawTitle;
            const priceMeta = c.querySelector('meta[itemprop="price"]')?.getAttribute('content') || '';
            const priceText = priceMeta || (c.querySelector('[data-marker="item-price"]')?.innerText || '').trim();
            const imageUrl = pickImg(c);
            const desc = (c.querySelector('[data-marker="item-specific-params"], [class*="item-description"]')?.innerText || '').replace(/\n+/g, ' · ').trim();
            const geoEl = c.querySelector('[data-marker="item-location"], [data-marker="item-address"], [class*="geo-root"], [class*="geo-address"], [class*="geo-georeferences"]');
            const loc = (geoEl?.innerText || '').replace(/\n+/g, ' ').trim();
            const hasDelivery = !!c.querySelector('[data-marker*="delivery"], [class*="delivery"]') || /авито доставка/i.test(c.innerText || '');
            const sellerScore = (c.querySelector('[data-marker="seller-rating/score"]')?.innerText || '').trim();
            const sellerRevs = (c.querySelector('[data-marker="seller-rating/summary"]')?.innerText || '').trim();
            const sellerName = (c.querySelector('[data-marker="seller-link/link"]')?.innerText || '').trim();
            if (title && priceText) {{
                items.push({{ href, title, desc, imageUrl, priceText, loc, hasDelivery, sellerScore, sellerRevs, sellerName }});
            }}
        }}
        return {{ items, filterApplied, finalPath: location.pathname || '', debugTitle: document.title, debugCards: cards.length, debugLinks: document.querySelectorAll('a[href*="_"]').length }};
    }})()"#,
        wants_json = serde_json::to_string(want_labels)?,
        is_my_city = if is_my_city { "true" } else { "false" }
    );

    let dom_val = browser::navigate_and_eval(client, "avito.ru", &url, &js_dom).await?;
    if dom_val.get("captcha").and_then(|v| v.as_bool()) == Some(true) {
        bail!("нужно пройти проверку в окне браузера на Avito");
    }
    if dom_val.get("noResults").and_then(|v| v.as_bool()) == Some(true) {
        return Ok(Vec::new());
    }
    if dom_val.get("otherCitiesOnly").and_then(|v| v.as_bool()) == Some(true) {
        bail!("в выбранном городе объявлений нет (есть в других городах — переключите на «По всей России»)");
    }

    let filter_applied = dom_val
        .get("filterApplied")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let final_slug = dom_val
        .get("finalPath")
        .and_then(|v| v.as_str())
        .and_then(|p| p.trim_start_matches('/').split('/').next())
        .filter(|s| !s.is_empty() && *s != "rossiya" && *s != "all" && *s != "items");
    let expected_slug = if is_my_city {
        final_slug.or_else(|| {
            let s = cfg.location.avito_slug.as_str();
            (!s.is_empty() && s != "rossiya").then_some(s)
        })
    } else {
        None
    };
    let mut parsed = parse_avito_dom(&dom_val, expected_slug);
    if cfg.avito_condition != AvitoCondition::Any {
        parsed.retain(|o| card_matches_condition(o, cfg.avito_condition, filter_applied));
    }
    let matching_count = parsed
        .iter()
        .filter(|o| {
            crate::filter::title_matches_device(query, &o.title, &o.description)
                && !crate::filter::is_accessory_or_spare(query, None, &o.title, &o.description)
        })
        .count();
    if matching_count < 5 {
        let rel_url = url.replace("&s=1", "");
        if rel_url != url {
            if let Ok(rel_val) = browser::navigate_and_eval(client, "avito.ru", &rel_url, &js_dom).await {
                if rel_val.get("captcha").and_then(|v| v.as_bool()) != Some(true) {
                    let rel_fa = rel_val.get("filterApplied").and_then(|v| v.as_bool()).unwrap_or(false);
                    let mut rel_parsed = parse_avito_dom(&rel_val, expected_slug);
                    if cfg.avito_condition != AvitoCondition::Any {
                        rel_parsed.retain(|o| card_matches_condition(o, cfg.avito_condition, rel_fa));
                    }
                    let mut seen_urls: std::collections::HashSet<String> =
                        parsed.iter().map(|o| o.url.clone()).collect();
                    for o in rel_parsed {
                        if seen_urls.insert(o.url.clone()) {
                            parsed.push(o);
                        }
                    }
                }
            }
        }
    }
    if parsed.is_empty() {
        if is_my_city {
            bail!("в выбранном городе объявлений не найдено (попробуйте «По всей России»)");
        }
        bail!("объявлений не найдено");
    }
    Ok(parsed)
}

fn extract_avito_url_city_slug(href: &str) -> Option<&str> {
    let stripped = href
        .strip_prefix("https://")
        .or_else(|| href.strip_prefix("http://"))
        .or_else(|| href.strip_prefix("//"));
    let path = if let Some(after_scheme) = stripped {
        let (_, rest) = after_scheme.split_once('/')?;
        rest
    } else {
        href.trim_start_matches('/')
    };
    let mut parts = path.split('/');
    let first = parts.next()?;
    let second = parts.next()?;
    if first.is_empty()
        || second.is_empty()
        || first.contains('.')
        || first == "items"
        || first == "brands"
    {
        return None;
    }
    Some(first)
}

fn parse_avito_dom(val: &Value, expected_city_slug: Option<&str>) -> Vec<Offer> {
    let mut out = Vec::new();
    let Some(items) = val.get("items").and_then(|v| v.as_array()) else {
        return out;
    };

    for it in items {
        let href = it.get("href").and_then(|v| v.as_str()).unwrap_or("");
        let title = it.get("title").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        let description = it.get("desc").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        let image_url = it.get("imageUrl").and_then(|v| v.as_str()).unwrap_or("").trim().to_string();
        let price_rub = parse_digits(it.get("priceText").and_then(|v| v.as_str()).unwrap_or(""));
        if href.is_empty() || title.is_empty() || price_rub == 0 {
            continue;
        }

        if let Some(exp_slug) = expected_city_slug {
            if let Some(item_slug) = extract_avito_url_city_slug(href) {
                if item_slug != exp_slug {
                    continue;
                }
            }
        }

        let url = if href.starts_with("http") {
            href.to_string()
        } else {
            format!("https://www.avito.ru{href}")
        };

        let loc = it.get("loc").and_then(|v| v.as_str()).unwrap_or("").trim();
        let has_delivery = it.get("hasDelivery").and_then(|v| v.as_bool()).unwrap_or(false);
        let delivery_text = match (loc.is_empty(), has_delivery) {
            (false, true) => format!("{loc} · Авито Доставка"),
            (false, false) => loc.to_string(),
            (true, true) => "Авито Доставка".to_string(),
            (true, false) => "см. на Avito".to_string(),
        };

        let seller_rating = it
            .get("sellerScore")
            .and_then(|v| v.as_str())
            .and_then(|s| s.replace(',', ".").parse::<f32>().ok())
            .filter(|&r| r > 0.0 && r <= 5.0);
        let reviews_count = parse_digits(it.get("sellerRevs").and_then(|v| v.as_str()).unwrap_or("")) as u32;
        let seller_name = it
            .get("sellerName")
            .and_then(|v| v.as_str())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or("Продавец Avito")
            .to_string();

        out.push(Offer {
            marketplace: Marketplace::Avito,
            title,
            description,
            image_url,
            price_rub,
            delivery_hours: None,
            delivery_cost_rub: None,
            delivery_text,
            product_rating: seller_rating,
            reviews_count,
            seller_name,
            seller_rating,
            ref_price_rub: None,
            discount_pct: None,
            is_ali_combo: false,
            url,
        });
    }

    out
}

fn detect_explicit_condition(txt: &str) -> Option<AvitoCondition> {
    if txt.contains("требует ремонта")
        || txt.contains("на запчасти")
        || txt.contains("под восстановление")
        || txt.contains("не работает")
        || txt.contains("не включается")
        || txt.contains("разбит")
        || txt.contains("битый")
        || txt.contains("донор")
        || txt.contains("заблокирован")
        || txt.contains("icloud")
    {
        Some(AvitoCondition::NeedsRepair)
    } else if txt.contains("удовлетворительное") {
        Some(AvitoCondition::Satisfactory)
    } else if txt.contains("хорошее") {
        Some(AvitoCondition::Good)
    } else if txt.contains("отличное") {
        Some(AvitoCondition::Excellent)
    } else if txt.contains("как новое") {
        Some(AvitoCondition::LikeNew)
    } else if txt.contains("новое") || txt.contains("запечатан") {
        Some(AvitoCondition::NewOnly)
    } else if txt.contains("б/у") || txt.contains(" бу ") || txt.contains("с пробегом") {
        Some(AvitoCondition::UsedOnly)
    } else {
        None
    }
}

fn card_matches_condition(o: &Offer, cond: AvitoCondition, filter_applied: bool) -> bool {
    if cond == AvitoCondition::Any || filter_applied {
        return true;
    }
    let txt = format!("{} {}", o.title, o.description)
        .replace(['\u{00a0}', '\u{202f}', '\t', '\r', '\n'], " ")
        .to_lowercase();
    if let Some(detected) = detect_explicit_condition(&txt) {
        return match cond {
            AvitoCondition::Any => true,
            AvitoCondition::UsedOnly => {
                detected != AvitoCondition::NewOnly && detected != AvitoCondition::NeedsRepair
            }
            other => detected == other,
        };
    }
    filter_applied
}

fn parse_digits(s: &str) -> u64 {
    let digits: String = s.chars().filter(|c| c.is_ascii_digit()).collect();
    digits.parse().unwrap_or(0)
}
