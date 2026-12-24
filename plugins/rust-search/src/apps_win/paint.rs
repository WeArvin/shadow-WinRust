use super::*;

pub(super) unsafe fn paint(h: HWND) {
    let mut ps: PAINTSTRUCT = zeroed();
    let dc0 = BeginPaint(h, &mut ps);
    let mut rc: RECT = zeroed();
    GetClientRect(h, &mut rc);
    let dc = CreateCompatibleDC(dc0);
    let bmp = CreateCompatibleBitmap(dc0, rc.right, rc.bottom);
    let old = SelectObject(dc, bmp);
    let sc = ss(|s| s.scale);
    let p = |v: i32| (v as f32 * sc).round() as i32;
    let (bg, txt, dim, acc) = (c_bg(), c_text(), c_dim(), c_accent());
    fill(dc, 0, 0, rc.right, rc.bottom, bg);
    fill(dc, 0, 0, rc.right, p(TITLE_H), HEAD);
    // title
    draw_text(dc, t!("Магазин приложений WinRust", "WinRust app store", ja: "WinRust アプリストア", pt: "Loja de apps da WinRust", zh: "WinRust 应用商店", cs: "Obchod s aplikacemi WinRust", es: "Tienda de apps de WinRust", de: "WinRust App-Store", fr: "Boutique d’applications WinRust", tr: "WinRust uygulama mağazası", tw: "WinRust 應用程式商店", ko: "WinRust 앱 스토어", uk: "Магазин застосунків WinRust"), p(24), p(12), txt, 14, 700, sc);
    // search box
    let sb = (p(SIDE), p(62), p(AW - SIDE), p(102));
    let br = CreateSolidBrush(rgb(c_menu_bg())); let rr = RECT { left: sb.0, top: sb.1, right: sb.2, bottom: sb.3 }; FillRect(dc, &rr, br); DeleteObject(br);
    let filt = ss(|s| s.filter.clone());
    let placeholder = if filt.is_empty() { t!("Поиск проектов", "Search projects", ja: "プロジェクト検索", pt: "Buscar projetos", zh: "搜索项目", cs: "Hledat projekty", es: "Buscar proyectos", de: "Projekte suchen", fr: "Rechercher des projets", tr: "Proje ara", tw: "搜尋專案", ko: "프로젝트 검색", uk: "Пошук проєктів").to_string() } else { filt };
    let col = if ss(|s| s.filter.is_empty()) { dim } else { txt };
    draw_text(dc, &placeholder, sb.0 + p(12), sb.1 + p(4), col, 12, 400, sc);
    // cards
    let rows = shown();
    let scroll = ss(|s| s.scroll);
    for k in 0..rows.len() {
        let r = card_rect(k, scroll);
        if r.3 < GRID_TOP || r.1 > AH - FOOT_H { continue; }
        let i = rows[k];
        let e = match ss(|s| s.list.as_ref().and_then(|l| l.as_ref()).and_then(|l| l.get(i).cloned())) { Some(e) => e, None => continue };
        // card bg
        let cb = CreateSolidBrush(rgb(c_menu_bg())); let cr_ = RECT { left: p(r.0), top: p(r.1), right: p(r.2), bottom: p(r.3) }; FillRect(dc, &cr_, cb); DeleteObject(cb);
        let tx = p(r.0) + p(12);
        let ty = p(r.1) + p(10);
        draw_text(dc, &e.name, tx, ty, txt, 13, 700, sc);
        draw_text(dc, &tf!("от {}", "by {}", ja: "作者 {}", pt: "por {}", zh: "作者 {}", cs: "od {}", es: "por {}", de: "von {}", fr: "par {}", tr: "geliştiren: {}", tw: "作者 {}", ko: "제작: {}", uk: "автор: {}", e.author), tx, ty + p(20), dim, 11, 400, sc);
        draw_text(dc, &e.category, tx, ty + p(38), dim, 11, 400, sc);
        // the source repository, not a "Reviewed" badge: the index listing is not a review (A4-17)
        draw_text(dc, &winrust_common::mods::clean_display(&e.repo, 48), tx, ty + p(56), dim, 10, 400, sc);
        // button
        let br = button_rect(r);
        let installed = store::is_installed(&e.name);
        let label = if installed { t!("Удалить", "Remove", ja: "削除", pt: "Remover", zh: "移除", cs: "Odebrat", es: "Quitar", de: "Entfernen", fr: "Supprimer", tr: "Kaldır", tw: "移除", ko: "제거", uk: "Видалити").to_string() } else { t!("Установить", "Install", ja: "インストール", pt: "Instalar", zh: "安装", cs: "Nainstalovat", es: "Instalar", de: "Installieren", fr: "Installer", tr: "Yükle", tw: "安裝", ko: "설치", uk: "Встановити").to_string() };
        let bb = CreateSolidBrush(rgb(if installed { (0x80,0x40,0x40) } else { acc })); let brr = RECT { left: p(br.0), top: p(br.1), right: p(br.2), bottom: p(br.3) }; FillRect(dc, &brr, bb); DeleteObject(bb);
        let fg = if installed { txt } else { bg };
        draw_text(dc, &label, p(br.0) + p(8), p(br.1) + p(4), fg, 11, 700, sc);
    }
    // status line
    let n = match &ss(|s| s.list.clone()) { Some(Some(v)) => v.len(), Some(None) => 0, None => 0 };
    let loading = ss(|s| s.list.is_none());
    let noconn = ss(|s| matches!(s.list, Some(None)));
    let busy = ss(|s| s.busy);
    let status = ss(|s| s.status.clone());
    let msg = if busy { t!("Установка…", "Installing…", ja: "インストール中…", pt: "Instalando…", zh: "安装中…", cs: "Instaluji…", es: "Instalando…", de: "Wird installiert…", fr: "Installation…", tr: "Yükleniyor…", tw: "安裝中…", ko: "설치 중…", uk: "Встановлення…").to_string() }
             else if !status.is_empty() { status }
             else if loading { t!("Загрузка…", "Loading…", ja: "読み込み中…", pt: "Carregando…", zh: "加载中…", cs: "Načítání…", es: "Cargando…", de: "Wird geladen…", fr: "Chargement…", tr: "Yükleniyor…", tw: "載入中…", ko: "불러오는 중…", uk: "Завантаження…").to_string() }
             else if noconn { t!("Нет соединения", "No connection", ja: "接続なし", pt: "Sem conexão", zh: "无连接", cs: "Žádné připojení", es: "Sin conexión", de: "Keine Verbindung", fr: "Aucune connexion", tr: "Bağlantı yok", tw: "無連線", ko: "연결 없음", uk: "Немає з’єднання").to_string() }
             else if n == 0 { t!("Пока нет одобренных проектов", "No approved projects yet", ja: "承認済みプロジェクトはまだありません", pt: "Ainda não há projetos aprovados", zh: "暂无已批准的项目", cs: "Zatím žádné schválené projekty", es: "Aún no hay proyectos aprobados", de: "Noch keine freigegebenen Projekte", fr: "Aucun projet approuvé pour l’instant", tr: "Henüz onaylanmış proje yok", tw: "尚無已核准的專案", ko: "아직 승인된 프로젝트가 없습니다", uk: "Ще немає схвалених проєктів").to_string() }
             else { tf!("Одобренных проектов: {n}", "{n} approved projects", ja: "承認済みプロジェクト {n} 件", pt: "{n} projetos aprovados", zh: "{n} 个已批准的项目", cs: "Schválené projekty: {n}", es: "{n} proyectos aprobados", de: "{n} freigegebene Projekte", fr: "{n} projets approuvés", tr: "{n} onaylanmış proje", tw: "{n} 個已核准的專案", ko: "승인된 프로젝트 {n}개", uk: "Схвалених проєктів: {n}") };
    draw_text(dc, &msg, p(SIDE), p(AH - FOOT_H - 24), dim, 11, 400, sc);
    // footer report link
    draw_text(dc, t!("Сообщить о проблеме", "Report an issue", ja: "問題を報告", pt: "Reportar um problema", zh: "报告问题", cs: "Nahlásit problém", es: "Informar de un problema", de: "Problem melden", fr: "Signaler un problème", tr: "Sorun bildir", tw: "回報問題", ko: "문제 신고", uk: "Повідомити про проблему"), p(SIDE), p(AH - FOOT_H + 12), acc, 11, 600, sc);
    BitBlt(dc0, 0, 0, rc.right, rc.bottom, dc, 0, 0, SRCCOPY);
    SelectObject(dc, old);
    DeleteObject(bmp);
    DeleteDC(dc);
    EndPaint(h, &ps);
}

fn draw_text(dc: HDC, s: &str, x: i32, y: i32, fg: Rgb, size: i32, weight: i32, sc: f32) {
    unsafe {
        let f = ss(|st| {
            *st.fonts.entry((size, weight)).or_insert_with(|| {
                CreateFontW(-((size as f32 * sc).round() as i32), 0,0,0, weight,0,0,0, DEFAULT_CHARSET as _,0,0,CLEARTYPE_QUALITY as _,0, wide(winrust_common::style::sans_face()).as_ptr()) as isize
            })
        });
        let of = SelectObject(dc, f as *mut _);
        SetTextColor(dc, rgb(fg));
        SetBkMode(dc, 1);
        let mut r = RECT { left: x, top: y, right: x + 600, bottom: y + 40 };
        DrawTextW(dc, wide(s).as_ptr(), -1, &mut r, DT_LEFT | DT_SINGLELINE | DT_VCENTER);
        SelectObject(dc, of);
    }
}

const HEAD: Rgb = (16, 16, 16);