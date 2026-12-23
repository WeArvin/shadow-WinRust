use crate::{startup, store, sys};
use native_windows_gui as nwg;
use std::collections::HashMap;
use super::{*, menus::priority_rule_name};

impl App {
    pub(super) fn act_process(&self, row: &Row, act: Act) {
        let pids: Vec<u32> = row.pids.iter().copied().filter(|&p| p != 0).collect();
        // Identity (pid + creation time + image) is captured before any confirmation dialog:
        // if the process exits while the dialog sits open and its PID is reused, the action
        // must land on nobody, not on the PID's new owner (A3-22). A PID absent from the
        // snapshot is dropped, never retained blind.
        let mut ids: Vec<sys::ProcId> = {
            let d = self.data.borrow();
            pids.iter().filter_map(|p| d.procs.iter().find(|x| x.pid == *p).map(|x| x.id())).collect()
        };
        if ids.is_empty() {
            return;
        }
        if matches!(act, Act::EndTask | Act::EndTree | Act::Suspend(true)) {
            let total = ids.len();
            ids.retain(|id| !sys::is_critical(&id.name));
            if ids.len() < total {
                self.toast(t!("Критичные системные процессы (csrss, lsass, smss и т.п.) защищены и пропущены", "Critical system processes (csrss, lsass, smss, etc.) are protected and skipped", ja: "重要なシステム プロセス (csrss、lsass、smss など) は保護されているためスキップされます", pt: "Processos críticos do sistema (csrss, lsass, smss etc.) são protegidos e ignorados", zh: "关键系统进程（csrss、lsass、smss 等）受保护，将被跳过", es: "Los procesos críticos del sistema (csrss, lsass, smss, etc.) están protegidos y se omiten", de: "Kritische Systemprozesse (csrss, lsass, smss usw.) sind geschützt und werden übersprungen", fr: "Les processus système critiques (csrss, lsass, smss, etc.) sont protégés et ignorés", tr: "Kritik sistem işlemleri (csrss, lsass, smss vb.) korunur ve atlanır", tw: "關鍵系統處理程序（csrss、lsass、smss 等）受到保護，已予略過", uk: "Критичні системні процеси (csrss, lsass, smss тощо) захищено та пропущено"));
                if ids.is_empty() {
                    return;
                }
            }
        }
        if (act == Act::EndTask && ids.len() > 1 || act == Act::EndTree) && !self.confirm(&tf!("Завершить процессов: {} (для дерева — вместе с потомками)?", "End {} processes (for a tree, together with their children)?", ja: "{} 個のプロセスを終了しますか (ツリーの場合は子プロセスも含む)?", pt: "Finalizar {} processos (no caso de árvore, junto com os filhos)?", zh: "结束 {} 个进程（若是进程树，将连同子进程一起结束）？", es: "¿Finalizar {} procesos (en un árbol, junto con sus procesos hijos)?", de: "{} Prozesse beenden (bei einer Struktur zusammen mit ihren untergeordneten Prozessen)?", fr: "Terminer {} processus (avec leurs enfants pour une arborescence) ?", tr: "{} işlem sonlandırılsın mı (ağaçsa alt işlemleriyle birlikte)?", tw: "確定要結束 {} 個處理程序（若為樹狀目錄，將連同子處理程序一併結束）？", uk: "Завершити процесів: {} (для дерева — разом із дочірніми)?", ids.len())) {
            return;
        }
        let report = |what: &str, ok: usize| {
            self.toast(&if ok == ids.len() { tf!("{what}: готово ({ok})", "{what}: done ({ok})", ja: "{what}: 完了 ({ok})", pt: "{what}: concluído ({ok})", zh: "{what}：完成（{ok}）", es: "{what}: listo ({ok})", de: "{what}: erledigt ({ok})", fr: "{what} : terminé ({ok})", tr: "{what}: tamamlandı ({ok})", tw: "{what}：已完成（{ok}）", uk: "{what}: готово ({ok})") } else { tf!("{what}: удалось {ok} из {} — для остальных нужны права администратора{}", "{what}: {ok} of {} succeeded - the rest need administrator rights{}", ja: "{what}: {} 件中 {ok} 件が成功しました。残りは管理者権限が必要です{}", pt: "{what}: {ok} de {} concluídos - o restante exige direitos de administrador{}", zh: "{what}：{ok} 个成功，共 {} 个——其余需要管理员权限{}", es: "{what}: {ok} de {} correctos; el resto necesita permisos de administrador{}", de: "{what}: {ok} von {} erfolgreich - für den Rest sind Administratorrechte nötig{}", fr: "{what} : {ok} sur {} ont réussi ; les autres nécessitent les droits d’administrateur{}", tr: "{what}: {ok} / {} başarılı; kalanlar için yönetici izni gerekiyor{}", tw: "{what}：已完成 {ok}/{} 個——其餘需要系統管理員權限{}", uk: "{what}: вдалося {ok} з {} — для решти потрібні права адміністратора{}", ids.len(), if self.data.borrow().is_admin { "" } else { t!(" (меню «…» → «Перезапустить от имени администратора»)", " (menu '…' → 'Restart as administrator')", ja: " (メニュー「…」→「管理者として再起動」)", pt: " (menu '…' → 'Reiniciar como administrador')", zh: " （菜单「…」→「以管理员身份重启」）", es: " (menú «…» → «Reiniciar como administrador»)", de: " (Menü „…“ → „Als Administrator neu starten“)", fr: " (menu « … » → « Redémarrer en tant qu’administrateur »)", tr: " (menü '…' → 'Yönetici olarak yeniden başlat')", tw: " （選單「…」→「以系統管理員身分重新啟動」）", uk: " (меню «…» → «Перезапустити від імені адміністратора»)") }) });
        };
        match act {
            Act::EndTask => {
                let ok = ids.iter().filter(|id| sys::kill_id(id)).count();
                report(t!("Завершение", "Ending", ja: "終了中", pt: "Finalizando", zh: "正在结束", es: "Finalizando", de: "Beenden", fr: "Arrêt en cours", tr: "Sonlandırılıyor", tw: "正在結束", uk: "Завершення"), ok);
            }
            Act::EndTree => {
                let all: Vec<sys::ProcId> = {
                    let d = self.data.borrow();
                    let starts: HashMap<u32, u64> = d.procs.iter().map(|p| (p.pid, p.start)).collect();
                    let parents = tree_parents(d.procs.iter().map(|p| (p.pid, p.ppid, p.name.as_str())), |p| starts.get(&p).copied().unwrap_or(0));
                    let roots: Vec<u32> = ids.iter().map(|i| i.pid).collect();
                    descendants(&parents, &roots).iter()
                        .filter_map(|p| d.procs.iter().find(|x| x.pid == *p).map(|x| x.id()))
                        .filter(|id| !sys::is_critical(&id.name)).collect()
                };
                let ok = all.iter().filter(|id| sys::kill_id(id)).count();
                self.toast(&tf!("Завершено {ok} из {} (с потомками)", "Ended {ok} of {} (with children)", ja: "{} 件中 {ok} 件を終了しました (子プロセス含む)", pt: "Finalizados {ok} de {} (com os filhos)", zh: "已结束 {ok} 个，共 {} 个（含子进程）", es: "Finalizados {ok} de {} (con sus hijos)", de: "{ok} von {} beendet (mit untergeordneten Prozessen)", fr: "{ok} sur {} terminés (avec les enfants)", tr: "{ok} / {} işlem sonlandırıldı (alt işlemleriyle)", tw: "已結束 {ok}/{} 個（含子處理程序）", uk: "Завершено {ok} із {} (із дочірніми)", all.len()));
            }
            Act::Prio(c) => report(t!("Приоритет", "Priority", ja: "優先度", pt: "Prioridade", zh: "优先级", es: "Prioridad", de: "Priorität", fr: "Priorité", tr: "Öncelik", tw: "優先順序", uk: "Пріоритет"), ids.iter().filter(|id| sys::set_priority_id(id, c)).count()),
            Act::Suspend(on) => {
                let ok: Vec<sys::ProcId> = ids.iter().filter(|id| sys::suspend_id(id, on)).cloned().collect();
                {
                    let mut d = self.data.borrow_mut();
                    for id in &ok {
                        if on { d.suspended.insert(id.key()) } else { d.suspended.remove(&id.key()) };
                    }
                }
                report(if on { t!("Приостановка", "Suspending", ja: "中断中", pt: "Suspendendo", zh: "正在挂起", es: "Suspendiendo", de: "Anhalten", fr: "Suspension en cours", tr: "Askıya alınıyor", tw: "正在暫停", uk: "Призупинення") } else { t!("Возобновление", "Resuming", ja: "再開中", pt: "Retomando", zh: "正在继续", es: "Reanudando", de: "Fortsetzen", fr: "Reprise en cours", tr: "Devam ettiriliyor", tw: "正在繼續", uk: "Продовження") }, ok.len());
            }
            Act::Efficiency => {
                let on = !ids.iter().all(|id| self.data.borrow().efficiency.contains(&id.key()));
                let ok: Vec<sys::ProcId> = ids.iter().filter(|id| sys::set_efficiency_id(id, on)).cloned().collect();
                {
                    let mut d = self.data.borrow_mut();
                    for id in &ok {
                        if on { d.efficiency.insert(id.key()) } else { d.efficiency.remove(&id.key()) };
                    }
                }
                report(if on { t!("Режим эффективности включён", "Efficiency mode on", ja: "効率モードをオンにしました", pt: "Modo de eficiência ligado", zh: "能效模式已开启", es: "Modo de eficiencia activado", de: "Effizienzmodus an", fr: "Mode d’efficacité activé", tr: "Verimlilik modu açık", tw: "已開啟效率模式", uk: "Режим ефективності увімкнено") } else { t!("Режим эффективности выключен", "Efficiency mode off", ja: "効率モードをオフにしました", pt: "Modo de eficiência desligado", zh: "能效模式已关闭", es: "Modo de eficiencia desactivado", de: "Effizienzmodus aus", fr: "Mode d’efficacité désactivé", tr: "Verimlilik modu kapalı", tw: "已關閉效率模式", uk: "Режим ефективності вимкнено") }, ok.len());
            }
            Act::Affinity(half) => report(t!("Привязка к ядрам", "Core affinity", ja: "コア アフィニティ", pt: "Afinidade de núcleos", zh: "CPU 相关性", es: "Afinidad de núcleos", de: "Kernaffinität", fr: "Affinité des cœurs", tr: "Çekirdek ataması", tw: "核心親和性", uk: "Прив'язка до ядер"), ids.iter().filter(|id| sys::set_affinity_id(id, half)).count()),
            Act::OpenDir => {
                let d = self.data.borrow();
                let path = ids.iter().find_map(|id| d.procs.iter().find(|x| x.pid == id.pid && x.start == id.start).and_then(|x| x.exe.clone()));
                drop(d);
                match path {
                    Some(p) => winrust_common::reveal(&p.replace("\\..\\", "\\")),
                    None => self.toast(t!("Путь к файлу недоступен (системный или защищённый процесс)", "File path unavailable (system or protected process)", ja: "ファイルのパスを取得できません (システムまたは保護されたプロセス)", pt: "Caminho do arquivo indisponível (processo do sistema ou protegido)", zh: "无法获取文件路径（系统进程或受保护进程）", es: "Ruta del archivo no disponible (proceso del sistema o protegido)", de: "Dateipfad nicht verfügbar (System- oder geschützter Prozess)", fr: "Chemin du fichier indisponible (processus système ou protégé)", tr: "Dosya yolu yok (sistem veya korumalı işlem)", tw: "無法取得檔案路徑（系統或受保護的處理程序）", uk: "Шлях до файлу недоступний (системний або захищений процес)")),
                }
            }
            Act::CopyCmd => {
                let d = self.data.borrow();
                let cmd = process_cmd(&d, ids[0].pid);
                drop(d);
                if cmd.is_empty() {
                    self.toast(t!("Командная строка недоступна для этого процесса", "Command line unavailable for this process", ja: "このプロセスのコマンド ラインを取得できません", pt: "Linha de comando indisponível para este processo", zh: "此进程无法获取命令行", es: "Línea de comandos no disponible para este proceso", de: "Befehlszeile für diesen Prozess nicht verfügbar", fr: "Ligne de commande indisponible pour ce processus", tr: "Bu işlemin komut satırı alınamıyor", tw: "無法取得此處理程序的命令列", uk: "Командний рядок недоступний для цього процесу"));
                } else {
                    nwg::Clipboard::set_data_text(&self.win, &cmd);
                    self.toast(t!("Командная строка скопирована", "Command line copied", ja: "コマンド ラインをコピーしました", pt: "Linha de comando copiada", zh: "已复制命令行", es: "Línea de comandos copiada", de: "Befehlszeile kopiert", fr: "Ligne de commande copiée", tr: "Komut satırı kopyalandı", tw: "已複製命令列", uk: "Командний рядок скопійовано"));
                }
            }
            Act::RulePriority(class) => {
                let mut d = self.data.borrow_mut();
                let Some(name) = priority_rule_name(&d.procs, &ids.iter().map(|i| i.pid).collect::<Vec<_>>()) else { return };
                store::set_priority_rule(&mut d.rules, &name, class);
                d.reset_rule_timers();
                drop(d);
                self.save_settings();
                self.toast(t!("Всегда использовать приоритет", "Always use priority", ja: "常に使用する優先度", pt: "Sempre usar prioridade", zh: "始终使用优先级", es: "Usar siempre la prioridad", de: "Priorität immer verwenden", fr: "Toujours utiliser la priorité", tr: "Her zaman bu önceliği kullan", tw: "一律使用優先順序", ko: "항상 우선순위 사용", uk: "Завжди використовувати пріоритет"));
            }
            Act::RuleLower | Act::RuleNotify => {
                let name = {
                    let d = self.data.borrow();
                    d.procs.iter().find(|p| p.pid == ids[0].pid && p.start == ids[0].start).map(|p| p.name.to_lowercase())
                };
                let Some(name) = name else { return };
                let act = if act == Act::RuleLower { store::RuleAct::Lower } else { store::RuleAct::Notify };
                let msg = {
                    let mut d = self.data.borrow_mut();
                    if d.rules.iter().any(|r| r.proc == name && r.act == act) {
                        t!("Такое правило уже есть (страница «Правила»)", "This rule already exists ('Rules' page)", ja: "このルールはすでに存在します (「ルール」ページ)", pt: "Esta regra já existe (página 'Regras')", zh: "该规则已存在（「规则」页面）", es: "Esta regla ya existe (página «Reglas»)", de: "Diese Regel gibt es bereits (Seite „Regeln“)", fr: "Cette règle existe déjà (page « Règles »)", tr: "Bu kural zaten var ('Kurallar' sayfası)", tw: "此規則已存在（「規則」頁面）", uk: "Таке правило вже існує (сторінка «Правила»)").to_string()
                    } else {
                        d.rules.push(store::Rule { proc: name.clone(), cpu: 25.0, secs: 60, act, hits: 0, enabled: true });
                        tf!("Правило добавлено: «{name}» — ЦП > 25% дольше 60 с", "Rule added: '{name}' - CPU > 25% for over 60 s", ja: "ルールを追加しました: '{name}' - CPU が 60 秒を超えて 25% 超", pt: "Regra adicionada: '{name}' - CPU > 25% por mais de 60 s", zh: "已添加规则：「{name}」——CPU 超过 25% 持续 60 秒以上", es: "Regla añadida: «{name}»: CPU > 25% durante más de 60 s", de: "Regel hinzugefügt: „{name}“ - CPU > 25 % länger als 60 s", fr: "Règle ajoutée : « {name} » — processeur > 25 % pendant plus de 60 s", tr: "Kural eklendi: '{name}' - CPU 60 saniyeden uzun süre %25'i aştı", tw: "已新增規則：「{name}」——CPU > 25% 持續超過 60 秒", uk: "Правило додано: «{name}» — ЦП > 25% довше 60 с")
                    }
                };
                self.save_settings();
                self.toast(&msg);
            }
            _ => {}
        }
    }

    pub(super) fn act_service(&self, row: &Row, act: Act) {
        let start = match act {
            Act::SvcStart => true,
            Act::SvcStop => false,
            _ => return,
        };
        let n = row.aux.clone();
        self.toast(&match sys::service_ctl(&n, start) {
            Ok(()) => tf!("Служба {n}: команда отправлена", "Service {n}: command sent", ja: "サービス {n}: コマンドを送信しました", pt: "Serviço {n}: comando enviado", zh: "服务 {n}：命令已发送", es: "Servicio {n}: orden enviada", de: "Dienst {n}: Befehl gesendet", fr: "Service {n} : commande envoyée", tr: "Hizmet {n}: komut gönderildi", tw: "服務 {n}：已傳送命令", uk: "Служба {n}: команду надіслано"),
            Err(5) => tf!("Служба {n}: отказано в доступе — запустите от администратора", "Service {n}: access denied - run as administrator", ja: "サービス {n}: アクセスが拒否されました。管理者として実行してください", pt: "Serviço {n}: acesso negado - execute como administrador", zh: "服务 {n}：拒绝访问——请以管理员身份运行", es: "Servicio {n}: acceso denegado; ejecuta como administrador", de: "Dienst {n}: Zugriff verweigert - als Administrator ausführen", fr: "Service {n} : accès refusé — exécutez en tant qu’administrateur", tr: "Hizmet {n}: erişim reddedildi; yönetici olarak aç", tw: "服務 {n}：存取被拒——請以系統管理員身分執行", uk: "Служба {n}: відмовлено в доступі — запустіть від імені адміністратора"),
            Err(e) => tf!("Служба {n}: ошибка Win32 {e}", "Service {n}: Win32 error {e}", ja: "サービス {n}: Win32 エラー {e}", pt: "Serviço {n}: erro Win32 {e}", zh: "服务 {n}：Win32 错误 {e}", es: "Servicio {n}: error de Win32 {e}", de: "Dienst {n}: Win32-Fehler {e}", fr: "Service {n} : erreur Win32 {e}", tr: "Hizmet {n}: Win32 hatası {e}", tw: "服務 {n}：Win32 錯誤 {e}", uk: "Служба {n}: помилка Win32 {e}"),
        });
    }

    pub(super) fn act_startup(&self, row: &Row, act: Act) {
        let on = match act {
            Act::StartEnable => true,
            Act::StartDisable => false,
            Act::OpenDir => {
                if let Some(p) = &row.icon_path { winrust_common::reveal(p); }
                return;
            }
            _ => return,
        };
        let msg = {
            let d = self.data.borrow();
            match d.startup.iter().find(|s| s.key() == row.key) {
                Some(it) => match startup::set_enabled(it, on) {
                    Ok(()) => format!("«{}»: {}", it.name, if on { t!("включено", "enabled", ja: "有効", pt: "ativado", zh: "已启用", es: "habilitado", de: "aktiviert", fr: "activé", tr: "etkin", tw: "已啟用", uk: "увімкнено") } else { t!("отключено — не будет запускаться при входе в Windows", "disabled - will not start with Windows", ja: "無効 - Windows と同時に起動しません", pt: "desativado - não vai iniciar com o Windows", zh: "已禁用——不会随 Windows 启动", es: "deshabilitado: no se iniciará con Windows", de: "deaktiviert - startet nicht mit Windows", fr: "désactivé — ne démarrera pas avec Windows", tr: "devre dışı; Windows ile başlamayacak", tw: "已停用——不會隨 Windows 啟動", uk: "вимкнено — не запускатиметься під час входу до Windows") }),
                    Err(5) => tf!("«{}»: нужны права администратора", "'{}': administrator rights needed", ja: "'{}': 管理者権限が必要です", pt: "'{}': direitos de administrador necessários", zh: "「{}」：需要管理员权限", es: "«{}»: se necesitan permisos de administrador", de: "„{}“: Administratorrechte erforderlich", fr: "« {} » : droits d’administrateur requis", tr: "'{}': yönetici izni gerekiyor", tw: "「{}」：需要系統管理員權限", uk: "«{}»: потрібні права адміністратора", it.name),
                    Err(e) => tf!("«{}»: ошибка Win32 {e}", "'{}': Win32 error {e}", ja: "'{}': Win32 エラー {e}", pt: "'{}': erro Win32 {e}", zh: "「{}」：Win32 错误 {e}", es: "«{}»: error de Win32 {e}", de: "„{}“: Win32-Fehler {e}", fr: "« {} » : erreur Win32 {e}", tr: "'{}': Win32 hatası {e}", tw: "「{}」：Win32 錯誤 {e}", uk: "«{}»: помилка Win32 {e}", it.name),
                },
                None => return,
            }
        };
        self.data.borrow_mut().load_startup();
        self.rebuild();
        self.toast(&msg);
    }

    pub(super) fn act_boost(&self, row: &Row, act: Act) {
        let on = match act {
            Act::BoostOn => true,
            Act::BoostOff => false,
            _ => return,
        };
        let Some(id) = crate::boost::Id::from_key(&row.key) else { return };
        if on && matches!(id, crate::boost::Id::Game | crate::boost::Id::Work) {
            // Name what may be closed before closing it (A3-25); only this session/user,
            // graceful close first, protected processes (sshd/Tailscale/Unity/Bee) never.
            let names = crate::boost::profile_proc_names(id).join(", ");
            if !self.confirm(&tf!("Профиль закроет (сначала обычным закрытием окна) программы текущего пользователя, если они запущены: {}. Чужие сеансы и защищённые процессы (sshd, Tailscale, Unity, Bee) не затрагиваются. Включить?", "The profile will close (gracefully first) these programs of the current user if they are running: {}. Other sessions and protected processes (sshd, Tailscale, Unity, Bee) are never touched. Enable?", tw: "設定檔將關閉（先以正常方式）目前使用者的這些程式（如正在執行）：{}。其他工作階段和受保護的處理程序（sshd、Tailscale、Unity、Bee）永遠不會被觸碰。啟用嗎？", names)) {
                return;
            }
        }
        if on && id == crate::boost::Id::Defender && !self.confirm(t!("Defender перестанет проверять кэши сборки и библиотеки игр (cargo, npm, pip, Steam, Epic…). Вредоносный файл в этих папках не будет найден при открытии. Включить?", "Defender will stop scanning build caches and game libraries (cargo, npm, pip, Steam, Epic…). A malicious file in those folders will not be caught when opened. Enable?", ja: "Defender はビルド キャッシュとゲーム ライブラリ (cargo、npm、pip、Steam、Epic…) のスキャンを停止します。これらのフォルダー内の悪意のあるファイルは、開いても検出されません。有効にしますか?", pt: "O Defender vai deixar de verificar caches de compilação e bibliotecas de jogos (cargo, npm, pip, Steam, Epic…). Um arquivo malicioso nessas pastas não será detectado ao ser aberto. Ativar?", zh: "Defender 将不再扫描编译缓存和游戏库（cargo、npm、pip、Steam、Epic…）。这些文件夹中的恶意文件在被打开时不会被拦截。要启用吗？", es: "Defender dejará de analizar las cachés de compilación y las bibliotecas de juegos (cargo, npm, pip, Steam, Epic…). Un archivo malicioso en esas carpetas no se detectará al abrirlo. ¿Activar?", de: "Defender prüft die Caches von Builds und Spielebibliotheken (cargo, npm, pip, Steam, Epic …) nicht mehr. Eine schädliche Datei in diesen Ordnern wird beim Öffnen nicht erkannt. Aktivieren?", fr: "Defender cessera d’analyser les caches de compilation et les bibliothèques de jeux (cargo, npm, pip, Steam, Epic…). Les fichiers malveillants présents dans ces dossiers ne seront pas détectés à leur ouverture. Activer ?", tr: "Defender derleme önbelleklerini ve oyun kitaplıklarını (cargo, npm, pip, Steam, Epic…) taramayı bırakacak. Bu klasörlerdeki kötü amaçlı dosyalar açıldığında yakalanmayabilir. Etkinleştirilsin mi?", tw: "Defender 將停止掃描建置快取與遊戲庫（cargo、npm、pip、Steam、Epic…）。開啟這些資料夾中的惡意檔案時將不會被攔截。確定要啟用嗎？", uk: "Defender перестане перевіряти кеші збірки та бібліотеки ігор (cargo, npm, pip, Steam, Epic…). Шкідливий файл у цих теках не буде виявлено під час відкриття. Увімкнути?")) {
            return;
        }
        if on && id == crate::boost::Id::Vbs && !self.confirm(t!("Безопасность на основе виртуализации и целостность памяти выключатся после перезагрузки: вредоносному драйверу будет проще попасть в ядро. Включить?", "Virtualization-based security and memory integrity turn off after a reboot: a malicious driver gets into the kernel more easily. Turn on?", ja: "再起動後に仮想化ベースのセキュリティとメモリ整合性がオフになり、悪意のあるドライバーがカーネルに入り込みやすくなります。有効にしますか?", pt: "A segurança baseada em virtualização e a integridade de memória serão desligadas após reiniciar: um driver malicioso entra no kernel com mais facilidade. Ativar?", zh: "重启后将关闭基于虚拟化的安全性和内存完整性：恶意驱动更容易进入内核。要开启吗？", es: "La seguridad basada en virtualización y la integridad de memoria se desactivan tras reiniciar: un controlador malicioso entra en el kernel con más facilidad. ¿Activar?", de: "Die virtualisierungsbasierte Sicherheit und die Speicherintegrität werden nach einem Neustart ausgeschaltet: Ein schädlicher Treiber gelangt leichter in den Kernel. Einschalten?", fr: "La sécurité basée sur la virtualisation et l’intégrité de la mémoire seront désactivées après un redémarrage : un pilote malveillant pourra plus facilement accéder au noyau. Activer ?", tr: "Sanallaştırma tabanlı güvenlik ve bellek bütünlüğü yeniden başlatınca kapanır; kötü amaçlı sürücülerin çekirdeğe erişmesi kolaylaşır. Etkinleştirilsin mi?", tw: "重新啟動後將關閉虛擬化型安全性與記憶體完整性：惡意驅動程式將更容易進入核心。確定要開啟嗎？", uk: "Безпека на основі віртуалізації та цілісність пам'яті вимкнуться після перезавантаження: шкідливому драйверу буде простіше потрапити в ядро. Увімкнути?")) {
            return;
        }
        // донор токена для программ, которые профиль запустит обратно: sihost.exe работает в каждом сеансе без повышения
        let donors: Vec<sys::ProcId> = self.data.borrow().procs.iter().filter(|p| p.name.eq_ignore_ascii_case("sihost.exe")).map(|p| p.id()).collect();
        match crate::boost::start(id, on, donors) {
            Ok(()) => self.toast(&tf!("{}: выполняется…", "{}: running…", ja: "{}: 実行中…", pt: "{}: executando…", zh: "{}：正在运行…", es: "{}: en curso…", de: "{}: wird ausgeführt …", fr: "{} : en cours d’exécution…", tr: "{}: çalışıyor…", tw: "{}：正在執行…", uk: "{}: виконується…", id.title())),
            Err(e) => self.toast(&format!("{}: {e}", id.title())),
        }
        self.rebuild();
    }

}

/// pid -> родитель только для настоящих и не критичных потомков: Windows переиспользует PID, поэтому «родитель»,
/// стартовавший позже процесса (или с неизвестным временем), ему не родитель. Завершать csrss и т.п. нельзя (BSOD).
pub(super) fn tree_parents<'a>(procs: impl Iterator<Item = (u32, u32, &'a str)>, start: impl Fn(u32) -> u64) -> HashMap<u32, u32> {
    procs
        .filter(|&(pid, ppid, name)| start(ppid) != 0 && start(pid) >= start(ppid) && !CRITICAL.contains(&name.to_lowercase().as_str()))
        .map(|(pid, ppid, _)| (pid, ppid))
        .collect()
}

/// pid + все его потомки (по таблице pid -> родитель).
pub fn descendants(parent_of: &HashMap<u32, u32>, roots: &[u32]) -> Vec<u32> {
    let mut out: Vec<u32> = roots.to_vec();
    let mut i = 0;
    while i < out.len() {
        let cur = out[i];
        for (&pid, &par) in parent_of {
            if par == cur && !out.contains(&pid) {
                out.push(pid);
            }
        }
        i += 1;
    }
    out
}

