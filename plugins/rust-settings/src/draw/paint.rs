//! Main window paint pass: surface management, scroll-blit, chrome, rows, bars, and popups.

use super::cache::{SCROLLED, SURFACE};
use super::chrome::{paint_home, paint_sidebar};
use super::rows::paint_rows;
use super::*;

pub(crate) unsafe fn paint(hwnd: HWND) {
    unsafe {
        refresh_fonts();
        // before BeginPaint: showing or hiding the bar resizes the client area, and the picture is drawn at the new size
        scrollbar::sync(hwnd);
        let mut ps: PAINTSTRUCT = std::mem::zeroed();
        let dc = BeginPaint(hwnd, &mut ps);
        let mut rc: RECT = std::mem::zeroed();
        GetClientRect(hwnd, &mut rc);
        let (cw, ch) = (rc.right, rc.bottom);
        let mem = CreateCompatibleDC(dc);
        let (bmp, kept) = SURFACE.with(|c| match c.get() {
            Some((bmp, w, h)) if (w, h) == (cw, ch) => (bmp, true),
            _ => {
                if let Some((old, ..)) = c.get() {
                    DeleteObject(old as _);
                }
                let bmp = CreateCompatibleBitmap(dc, cw, ch);
                c.set(Some((bmp, cw, ch)));
                (bmp, false)
            }
        });
        let old = SelectObject(mem, bmp);
        let t = theme();
        home::FX.with_borrow_mut(|f| f.begin());
        let mut fast = false; // only the scroll moved
        APP.with_borrow(|a| {
            let p = |v: i32| (v as f64 * (a.dpi as f64 / 96.0)) as i32;
            let rd = |v: i32| if t.square { 0 } else { p(v) };
            let inset = |r: RECT, n: i32| RECT { left: r.left + n, top: r.top + n, right: r.right - n, bottom: r.bottom - n };
            let [body, title, icon, small, _section, icon_s] = a.fonts;
            let list = is_list_layout();
            let show_home = a.home && !list;
            let side_w = if list { p(SIDE) } else { 0 };
            let content_left = if list { side_w + 1 } else { 0 };
            let rows_top = p(ROWS_TOP - 8);
            // scroll position of this frame (device px), and how far it moved if nothing but the scroll is changing
            let sec_home = !show_home && a.page == SECURITY_PAGE && security::is_home();
            let target = if sec_home {
                a.scroll.min(security::home_max_scroll(cw, ch, a.dpi.max(1)))
            } else {
                a.pages.get(a.page).map_or(0, |pg| if show_home { a.scroll } else { a.scroll.min(max_scroll(pg.rows.len(), ch * 96 / a.dpi.max(1))) })
            };
            let scroll = home::FX.with_borrow_mut(|f| f.scroll(p(target)));
            let plain = !matches!(winrust_common::style::style(), Style::Road | Style::Ruby | Style::Win98); // no backdrop to smear
            let shift = SCROLLED.get().filter(|&(page, _, was_list)| {
                kept && plain && cw > content_left && !show_home && !sec_home && page == a.page && was_list == list && a.pick.is_none() && a.msg.is_none() && a.prompt.is_none() && a.pending == 0 && a.drag.is_none() && a.arr.is_none() && home::FX.with_borrow(|f| f.settled())
            });
            let shift = shift.map(|(_, was, _)| scroll - was).filter(|&d| d != 0 && d.abs() < ch - rows_top);
            // no highlight while rows move: half a highlight would travel with the blitted picture
            let hover = a.hover.filter(|_| !show_home && scroll == p(target));
            SCROLLED.set((!show_home && !sec_home && hover.is_none() && cw > content_left).then_some((a.page, scroll, list)));
            fast = shift.is_some();
            // the band of the window that has to be drawn
            let band = match shift {
                Some(d) => {
                    BitBlt(mem, content_left, rows_top + (-d).max(0), cw - content_left, ch - rows_top - d.abs(), mem, content_left, rows_top + d.max(0), SRCCOPY);
                    if d > 0 { (ch - d, ch) } else { (rows_top, rows_top - d) }
                }
                None => (0, ch),
            };
            if cw > content_left {
                shape(mem, RECT { left: content_left, top: band.0, right: cw, bottom: band.1 }, t.bg, 0);
            }
            if shift.is_none() {
                if cw > content_left {
                    winrust_common::style::backdrop(mem, RECT { left: content_left, ..rc }, a.dpi as f32 / 96.0);
                }
                if list {
                    paint_sidebar(mem, a, &t, cw, ch);
                }
            }
            if show_home {
                paint_home(mem, a, &t, cw, ch);
            } else if sec_home {
                security::paint_home(mem, a, &t, cw, ch);
            } else if let Some(pg) = a.pages.get(a.page) {
            let (cl, cr) = col(cw, a.dpi);
            if shift.is_none() {
            let mut title_right = cr;
            if a.page == APPS_PAGE && !GetDlgItem(hwnd, APP_SEARCH).is_null() {
                let (box_r, ed) = search_rect(cw, a.dpi);
                title_right = box_r.left - p(12);
                shape(mem, box_r, t.card, rd(12));
                text(mem, icon, "\u{E721}", RECT { right: box_r.left + p(36), ..box_r }, t.dim, DT_CENTER);
                if ed.left - box_r.left > p(40) {
                    let label = t!("Поиск", "Search", ja: "検索", pt: "Buscar", zh: "搜索", es: "Buscar", de: "Suche", fr: "Rechercher", tr: "Ara", tw: "搜尋", ko: "검색", uk: "Пошук");
                    text(mem, small, label, RECT { left: box_r.left + p(34), right: ed.left - p(3), ..box_r }, t.dim, DT_LEFT);
                }
                shape(mem, RECT { left: box_r.left + p(6), top: box_r.bottom - p(2), right: box_r.right - p(6), ..box_r }, t.accent, 0);
            }
            // back to the grid, then the page's own icon and title
            if show_back(a, list) {
                let lit = home::FX.with_borrow_mut(|f| f.back());
                let b = home::back_rect(cw, a.dpi);
                shape(mem, b, mix(t.card, t.fg, 0.12 * lit), rd(40));
                let nudge = (p(3) as f32 * lit) as i32;
                text(mem, icon_s, "\u{E72B}", RECT { left: b.left - nudge, right: b.right - nudge, ..b }, t.fg, DT_CENTER);
                let (ix, iy, is) = title_icon(cw, a.dpi);
                // while its cube is breaking the small one beside the title is not there yet
                let whole = home::FX.with_borrow_mut(|f| f.morph()).map_or(1.0, |(_, k, _)| ((k - 0.6) / 0.4).max(0.0));
                home::icon(mem, a.page, ix, iy, is, whole, 0.0, t.square.then_some(t.accent));
                text(mem, title, &pg.title, RECT { left: cl + p(100), top: p(18), right: title_right, bottom: p(70) }, t.fg, DT_LEFT);
            } else {
                let b = home::back_rect(cw, a.dpi);
                home::icon(mem, a.page, (cl + p(19)) as f32, (b.top + b.bottom) as f32 / 2.0, p(34) as f32, 1.0, 0.0, t.square.then_some(t.accent));
                text(mem, title, &pg.title, RECT { left: cl + p(48), top: p(18), right: title_right, bottom: p(70) }, t.fg, DT_LEFT);
            }
            }
            // rows scroll under the title: nothing is drawn above their top edge
            let saved = SaveDC(mem);
            IntersectClipRect(mem, if list { side_w + 1 } else { 0 }, band.0.max(rows_top), cw, band.1);
            paint_rows(mem, a, pg, &t, cw, cl, cr, scroll, target, band, hover);
            RestoreDC(mem, saved);
            }
            // the floating bar at the bottom: a display change to confirm, a prompt, or a Wi-Fi message
            let (r, e) = bar(cw, ch, a.dpi);
            let rad = rd(14) * 2;
            if a.pending > 0 {
                shape(mem, r, t.accent, rad);
                let msg = tf!("Оставить этот режим? Enter: оставить, Esc или {} с: вернуть", "Keep this mode? Enter keeps it, Esc or {} s goes back", ja: "このモードを維持しますか? Enter で維持、Esc または {} 秒後に元に戻ります", pt: "Manter este modo? Enter mantém, Esc ou {} s volta ao anterior", zh: "保留此模式？按 Enter 保留，按 Esc 或 {} s 后还原", es: "¿Mantener este modo? Enter lo mantiene; Esc o {} s lo revierten", de: "Diesen Modus beibehalten? Enter behält ihn, Esc oder {} s kehrt zurück", fr: "Conserver ce mode ? Entrée pour le garder, Échap ou {} s pour revenir en arrière", tr: "Bu mod kalsın mı? Enter ile onayla; Esc veya {} sn sonra geri döner", tw: "要保留此模式嗎？按 Enter 保留，按 Esc 或等待 {} 秒後還原", uk: "Залишити цей режим? Enter: залишити, Esc або {} с: повернути", a.pending);
                text(mem, body, &msg, RECT { left: r.left + p(18), right: r.right - p(18), ..r }, rgb(255, 255, 255), DT_LEFT);
            } else if let Some(pr) = &a.prompt {
                shape(mem, r, t.sep, rad);
                shape(mem, inset(r, 1), t.card, rad);
                shape(mem, inset(e, -p(2)), t.accent, rd(8) * 2);
                shape(mem, e, t.bg, rd(6) * 2);
                let ask = match pr {
                    Prompt::HotName => t!("Имя сети точки доступа (до 32 байт)", "Hotspot network name (up to 32 bytes)", ja: "ホットスポットのネットワーク名 (32 バイトまで)", pt: "Nome da rede do hotspot (até 32 bytes)", zh: "热点网络名称（最多 32 字节）", es: "Nombre de red del punto de acceso (hasta 32 bytes)", de: "Netzwerkname des Hotspots (bis zu 32 Byte)", fr: "Nom du réseau du point d’accès (32 octets maximum)", tr: "Erişim noktası ağ adı (en fazla 32 bayt)", tw: "熱點網路名稱（最多 32 位元組）", uk: "Назва мережі точки доступу (до 32 байтів)").into(),
                    Prompt::HotPass => t!("Новый пароль точки доступа (8–63 символа, латиница)", "New hotspot password (8–63 ASCII characters)", ja: "ホットスポットの新しいパスワード (ASCII 8 ～ 63 文字)", pt: "Nova senha do hotspot (8–63 caracteres ASCII)", zh: "新的热点密码（8–63 个 ASCII 字符）", es: "Nueva contraseña del punto de acceso (8–63 caracteres ASCII)", de: "Neues Hotspot-Kennwort (8–63 ASCII-Zeichen)", fr: "Nouveau mot de passe du point d’accès (8 à 63 caractères ASCII)", tr: "Yeni erişim noktası parolası (8-63 ASCII karakter)", tw: "新熱點密碼（8–63 個 ASCII 字元）", uk: "Новий пароль точки доступу (8–63 символи, латиниця)").into(),
                    Prompt::Ssid => t!("Имя скрытой сети", "Hidden network name", ja: "非表示のネットワーク名", pt: "Nome da rede oculta", zh: "隐藏网络名称", es: "Nombre de la red oculta", de: "Name des ausgeblendeten Netzwerks", fr: "Nom du réseau masqué", tr: "Gizli ağ adı", tw: "隱藏網路名稱", uk: "Назва прихованої мережі").into(),
                    Prompt::Proxy(false) => t!("Прокси: адрес:порт (пусто: убрать)", "Proxy: host:port (empty: remove)", ja: "プロキシ: ホスト:ポート (空欄で削除)", pt: "Proxy: host:porta (vazio: remover)", zh: "代理：主机:端口（留空：移除）", es: "Proxy: host:puerto (vacío: quitar)", de: "Proxy: Host:Port (leer: entfernen)", fr: "Proxy : hôte :port (vide : supprimer)", tr: "Proxy: sunucu:port (boş bırak: kaldır)", tw: "Proxy：主機:連接埠（留空：移除）", uk: "Проксі: адреса:порт (порожньо: прибрати)").into(),
                    Prompt::Proxy(true) => t!("Адрес скрипта PAC (пусто: убрать)", "PAC script address (empty: remove)", ja: "PAC スクリプトのアドレス (空欄で削除)", pt: "Endereço do script PAC (vazio: remover)", zh: "PAC 脚本地址（留空：移除）", es: "Dirección del script PAC (vacío: quitar)", de: "Adresse des PAC-Skripts (leer: entfernen)", fr: "Adresse du script PAC (vide : supprimer)", tr: "PAC betiği adresi (boş bırak: kaldır)", tw: "PAC 指令碼位址（留空：移除）", uk: "Адреса скрипту PAC (порожньо: прибрати)").into(),
                    Prompt::EapUser(n) => tf!("Имя пользователя для «{}» (домен\\имя)", "User name for \"{}\" (domain\\name)", ja: "「{}」のユーザー名 (ドメイン\\名前)", pt: "Nome de usuário para \"{}\" (domínio\\nome)", zh: "“{}”的用户名（域\\用户名）", es: "Nombre de usuario para «{}» (dominio\\nombre)", de: "Benutzername für „{}“ (Domäne\\Name)", fr: "Nom d’utilisateur pour « {} » (domain\\name)", tr: "\"{}\" için kullanıcı adı (etki alanı\\ad)", tw: "「{}」的使用者名稱（網域\\名稱）", uk: "Ім'я користувача для «{}» (домен\\ім'я)", n.ssid),
                    Prompt::EapServer(n, ..) => tf!("Имя сервера RADIUS для «{}» (например radius.example.com): его сертификат будет проверяться", "RADIUS server name for \"{}\" (e.g. radius.example.com): its certificate will be validated", tw: "\"{}\" 的 RADIUS 伺服器名稱（例如 radius.example.com）：將驗證其憑證", n.ssid),
                    Prompt::EapPass(n, _) => tf!("Пароль «{}»", "Password for \"{}\"", ja: "「{}」のパスワード", pt: "Senha de \"{}\"", zh: "“{}”的密码", es: "Contraseña para «{}»", de: "Kennwort für „{}“", fr: "Mot de passe pour « {} »", tr: "\"{}\" için parola", tw: "「{}」的密碼", uk: "Пароль «{}»", n.ssid),
                    Prompt::Key(n, true) => tf!("Пароль «{}» (пусто: открытая)", "Password for \"{}\" (empty: open)", ja: "「{}」のパスワード (空欄: オープン)", pt: "Senha de \"{}\" (vazio: aberta)", zh: "“{}”的密码（留空：开放网络）", es: "Contraseña para «{}» (vacía: red abierta)", de: "Kennwort für „{}“ (leer: offen)", fr: "Mot de passe pour « {} » (vide : réseau ouvert)", tr: "\"{}\" için parola (boş bırak: açık ağ)", tw: "「{}」的密碼（留空：開放式網路）", uk: "Пароль «{}» (порожньо: відкрита)", n.ssid),
                    Prompt::Key(n, false) => tf!("Пароль «{}»", "Password for \"{}\"", ja: "「{}」のパスワード", pt: "Senha de \"{}\"", zh: "“{}”的密码", es: "Contraseña para «{}»", de: "Kennwort für „{}“", fr: "Mot de passe pour « {} »", tr: "\"{}\" için parola", tw: "「{}」的密碼", uk: "Пароль «{}»", n.ssid),
                };
                let label = a.msg.clone().unwrap_or(ask);
                text(mem, body, &label, RECT { left: r.left + p(18), right: e.left - p(14), ..r }, if a.msg.is_some() { winrust_common::style::BAD } else { t.fg }, DT_LEFT);
            } else if let Some(m) = &a.msg {
                shape(mem, r, t.sep, rad);
                shape(mem, inset(r, 1), t.card, rad);
                let dot = p(8);
                let cy = (r.top + r.bottom) / 2;
                shape(mem, RECT { left: r.left + p(18), top: cy - dot / 2, right: r.left + p(18) + dot, bottom: cy + dot / 2 }, if a.connecting.is_some() { t.accent } else { t.dim }, rd(dot));
                text(mem, body, m, RECT { left: r.left + p(36), right: r.right - p(18), ..r }, t.fg, DT_LEFT);
            }
            // the open drop-down list: unfolds away from its row, items fade in, the current value has a check mark
            if let (Some((pr, n, down)), Some(pk)) = (pick_geom(a, cw, ch), a.pick.as_ref()) {
                let k = if winrust_common::motion::enabled() {
                    let k = (pk.t0.elapsed().as_secs_f32() / 0.18).min(1.0);
                    k * k * (3.0 - 2.0 * k)
                } else {
                    1.0 // animation effects off: the list is open whole from its first frame
                };
                let hh = ((pr.bottom - pr.top) as f32 * (0.35 + 0.65 * k)) as i32;
                let r = if down { RECT { bottom: pr.top + hh, ..pr } } else { RECT { top: pr.bottom - hh, ..pr } };
                let rad = rd(12) * 2;
                let light = winrust_common::style::style().light();
                shape(mem, RECT { left: r.left - p(2), top: r.top + p(4), right: r.right + p(2), bottom: r.bottom + p(10) }, mix(t.bg, 0, if light { 0.08 } else { 0.35 }), rad + p(8));
                shape(mem, r, t.sep, rad);
                shape(mem, inset(r, 1), t.card, rad);
                let saved = SaveDC(mem);
                IntersectClipRect(mem, r.left, r.top + p(2), r.right, r.bottom - p(2));
                let off = if down { 0 } else { r.top - pr.top }; // unfolding upward: the items ride with the top edge
                for j in 0..n {
                    let idx = pk.top + j;
                    let ir = RECT { left: pr.left + p(6), top: pr.top + off + p(6 + PICK_ROW * j as i32), right: pr.right - p(6), bottom: pr.top + off + p(6 + PICK_ROW * (j as i32 + 1)) };
                    let ink = |c: u32| mix(t.card, c, k);
                    if pk.hover == Some(idx) {
                        shape(mem, ir, ink(t.hover), rd(8) * 2);
                    }
                    let sel = pk.cur == Some(idx);
                    text(mem, body, &pk.items[idx], RECT { left: ir.left + p(12), right: ir.right - p(36), ..ir }, ink(if sel { t.accent } else { t.fg }), DT_LEFT);
                    if sel {
                        text(mem, icon_s, "\u{E73E}", RECT { right: ir.right - p(12), ..ir }, ink(t.accent), DT_RIGHT);
                    }
                }
                // a thin scroll thumb when not everything fits
                let total = pk.items.len();
                if total > n {
                    let (th, tt) = (r.bottom - r.top - p(16), r.top + p(8));
                    let (a0, a1) = (tt + th * pk.top as i32 / total as i32, tt + th * (pk.top + n) as i32 / total as i32);
                    shape(mem, RECT { left: r.right - p(6), top: a0, right: r.right - p(3), bottom: a1 }, mix(t.card, t.dim, 0.6 * k), rd(3) * 2);
                }
                RestoreDC(mem, saved);
            }
            // the cube of the tile breaks apart over its page, or flies back together on the grid
            if !list {
                if let Some((i, k, opening)) = home::FX.with_borrow_mut(|f| f.morph()) {
                    if let Some(&from) = home::tiles(a.pages.len(), cw, a.dpi).get(i) {
                        let (cx, cy) = ((from.left + from.right) as f32 / 2.0, (from.top + p(48)) as f32);
                        let apart = home::burst(if opening { k } else { 1.0 - k });
                        if opening {
                            home::veil(mem, rc, t.bg, 1.0 - home::ease_out((k - 0.15) / 0.6), 0);
                        }
                        home::shatter(mem, i, cx, cy, p(54) as f32 * (1.0 + 1.6 * apart), apart);
                    }
                }
            }
        });
        BitBlt(dc, 0, 0, cw, ch, mem, 0, 0, SRCCOPY);
        SelectObject(mem, old);
        DeleteDC(mem);
        EndPaint(hwnd, &ps);
        // the next frame, at the display's own rate, only while something moves
        // a scroll that has just stopped gets one full frame (hover, values that changed meanwhile)
        if home::FX.with_borrow(|f| f.moving()) {
            DwmFlush();
            InvalidateRect(hwnd, null(), 0);
        } else if fast {
            SCROLLED.set(None);
            InvalidateRect(hwnd, null(), 0);
        }
    }
}

