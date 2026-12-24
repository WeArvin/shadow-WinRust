//! WLAN XML profile generation (PSK/WEP/open and 802.1X PEAP-MSCHAPv2) and profile installation.

use super::{Client, Sec, connect, forget, open_all, reason_text, same_iface, wide};
use std::ptr::{null, null_mut};
use windows_sys::{
    Win32::{Foundation::ERROR_ACCESS_DENIED, NetworkManagement::WiFi::*},
    core::GUID,
};

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

/// A WLAN profile (schema v1) for one network. The SSID goes in as hex too, so any bytes are matched exactly;
/// every text is escaped, a password with `<` or `&` cannot change the document.
pub(super) fn profile_xml(name: &str, raw: &[u8], sec: Sec, key: &str, key_type: &str, hidden: bool) -> String {
    let hex: String = raw.iter().map(|b| format!("{b:02X}")).collect();
    let (auth, enc) = sec.names();
    let name = xml_escape(name);
    let hidden = if hidden { "<nonBroadcast>true</nonBroadcast>" } else { "" };
    let shared = if sec.needs_key() {
        let idx = if matches!(sec, Sec::Wep { .. }) { "<keyIndex>0</keyIndex>" } else { "" };
        format!("<sharedKey><keyType>{key_type}</keyType><protected>false</protected><keyMaterial>{}</keyMaterial></sharedKey>{idx}", xml_escape(key))
    } else {
        String::new()
    };
    format!(
        r#"<?xml version="1.0"?><WLANProfile xmlns="http://www.microsoft.com/networking/WLAN/profile/v1"><name>{name}</name><SSIDConfig><SSID><hex>{hex}</hex><name>{name}</name></SSID>{hidden}</SSIDConfig><connectionType>ESS</connectionType><connectionMode>auto</connectionMode><MSM><security><authEncryption><authentication>{auth}</authentication><encryption>{enc}</encryption><useOneX>false</useOneX></authEncryption>{shared}</security></MSM></WLANProfile>"#
    )
}

/// Saves a profile for a network that has none and starts connecting. Ok: the profile's name (delete it if the connection
/// fails, so a wrong password is not kept). Err: a text for the user.
pub fn add_and_connect(ssid: &str, raw: &[u8], sec: Sec, key: &str, hidden: bool, iface: Option<&GUID>) -> Result<String, String> {
    let kt = sec.key_type(key)?;
    let Some((c, guid)) = pick(iface) else { return Err(t!("Нет адаптера Wi-Fi", "No Wi-Fi adapter", ja: "Wi-Fi アダプターがありません", pt: "Sem adaptador Wi-Fi", zh: "没有 Wi-Fi 适配器", es: "No hay adaptador Wi-Fi", de: "Kein Wi-Fi-Adapter", fr: "Aucun adaptateur Wi-Fi", tr: "Wi-Fi bağdaştırıcısı yok", tw: "沒有 Wi-Fi 介面卡", uk: "Немає адаптера Wi-Fi").into()) };
    let mut xml = wide(&profile_xml(ssid, raw, sec, key, kt, hidden));
    let mut reason = 0u32;
    let rc = unsafe { WlanSetProfile(c.0, &guid, 0, xml.as_ptr(), null(), 1, null(), &mut reason) };
    xml.iter_mut().for_each(|w| *w = 0); // the password is in there: not left in freed memory
    if rc != 0 {
        return Err(if rc == ERROR_ACCESS_DENIED { t!("Windows запретила сохранять сети (политика)", "Windows refused to save networks (policy)", ja: "Windows がネットワークの保存を拒否しました (ポリシー)", pt: "O Windows recusou salvar redes (política)", zh: "Windows 拒绝保存网络（策略限制）", es: "Windows se negó a guardar redes (directiva)", de: "Windows verweigert das Speichern von Netzwerken (Richtlinie)", fr: "Windows a refusé d’enregistrer les réseaux (stratégie)", tr: "Windows ağları kaydetmeyi reddetti (ilke)", tw: "Windows 拒絕儲存網路（原則）", uk: "Windows заборонила зберігати мережі (політика)").into() } else { tf!("Профиль не принят: {}", "Profile rejected: {}", ja: "プロファイルが受け付けられませんでした: {}", pt: "Perfil rejeitado: {}", zh: "配置文件被拒绝：{}", es: "Perfil rechazado: {}", de: "Profil abgelehnt: {}", fr: "Profil refusé : {}", tr: "Profil reddedildi: {}", tw: "設定檔遭到拒絕：{}", uk: "Профіль відхилено: {}", reason_text(reason)) });
    }
    if !connect(ssid, &guid) {
        forget(ssid);
        return Err(t!("Не удалось начать подключение", "Could not start connecting", ja: "接続を開始できませんでした", pt: "Não foi possível iniciar a conexão", zh: "无法开始连接", es: "No se pudo iniciar la conexión", de: "Verbindungsaufbau konnte nicht gestartet werden", fr: "Impossible de démarrer la connexion", tr: "Bağlantı başlatılamadı", tw: "無法開始連線", uk: "Не вдалося розпочати підключення").into());
    }
    Ok(ssid.to_string())
}

/// The adapter that has a saved profile of this name, if there is one.
pub fn saved(profile: &str, iface: Option<&GUID>) -> Option<GUID> {
    let (c, guid) = pick(iface)?;
    let mut xml = null_mut();
    if unsafe { WlanGetProfile(c.0, &guid, wide(profile).as_ptr(), null(), &mut xml, null_mut(), null_mut()) } != 0 {
        return None;
    }
    unsafe { WlanFreeMemory(xml as _) };
    Some(guid)
}

/// The handle and the adapter to use: `iface` when it is still there, else the first one.
fn pick(iface: Option<&GUID>) -> Option<(Client, GUID)> {
    let (c, guids) = open_all()?;
    let g = iface.and_then(|w| guids.iter().find(|g| same_iface(g, w))).or(guids.first()).copied()?;
    Some((c, g))
}

/// A RADIUS server name we are willing to pin validation to: a plain host name.
pub(super) fn valid_server_name(s: &str) -> bool {
    let s = s.trim();
    !s.is_empty() && s.len() <= 253 && !s.starts_with(['.', '-']) && !s.ends_with(['.', '-'])
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_')
        && !s.contains("..")
}

/// The profile of an 802.1X network: WPA/WPA2-Enterprise with PEAP and MSCHAPv2 inside; the credentials come separately (user data).
/// Server-certificate validation is ON (A3-32): the certificate must chain to a system-trusted
/// root AND name `server`, and Windows may prompt rather than silently accept a mismatch.
/// An empty/invalid server name is refused by the caller, never written as validation-off.
pub(super) fn eap_profile_xml(name: &str, raw: &[u8], auth: &str, hidden: bool, server: &str) -> String {
    let hex: String = raw.iter().map(|b| format!("{b:02X}")).collect();
    let name = xml_escape(name);
    let enc = if auth == "WPA" { "TKIP" } else { "AES" };
    let hidden = if hidden { "<nonBroadcast>true</nonBroadcast>" } else { "" };
    let server = xml_escape(server.trim());
    format!(
        r#"<?xml version="1.0"?><WLANProfile xmlns="http://www.microsoft.com/networking/WLAN/profile/v1"><name>{name}</name><SSIDConfig><SSID><hex>{hex}</hex><name>{name}</name></SSID>{hidden}</SSIDConfig><connectionType>ESS</connectionType><connectionMode>auto</connectionMode><MSM><security><authEncryption><authentication>{auth}</authentication><encryption>{enc}</encryption><useOneX>true</useOneX></authEncryption><OneX xmlns="http://www.microsoft.com/networking/OneX/v1"><authMode>user</authMode><EAPConfig><EapHostConfig xmlns="http://www.microsoft.com/provisioning/EapHostConfig" xmlns:eapCommon="http://www.microsoft.com/provisioning/EapCommon" xmlns:baseEap="http://www.microsoft.com/provisioning/BaseEapConnectionPropertiesV1"><EapMethod><eapCommon:Type>25</eapCommon:Type><eapCommon:AuthorId>0</eapCommon:AuthorId></EapMethod><Config xmlns:baseEap="http://www.microsoft.com/provisioning/BaseEapConnectionPropertiesV1" xmlns:msPeap="http://www.microsoft.com/provisioning/MsPeapConnectionPropertiesV1" xmlns:msChapV2="http://www.microsoft.com/provisioning/MsChapV2ConnectionPropertiesV1"><baseEap:Eap><baseEap:Type>25</baseEap:Type><msPeap:EapType><msPeap:ServerValidation><msPeap:DisableUserPromptForServerValidation>false</msPeap:DisableUserPromptForServerValidation><msPeap:ServerNames>{server}</msPeap:ServerNames></msPeap:ServerValidation><msPeap:FastReconnect>true</msPeap:FastReconnect><msPeap:InnerEapOptional>false</msPeap:InnerEapOptional><baseEap:Eap><baseEap:Type>26</baseEap:Type><msChapV2:EapType><msChapV2:UseWinLogonCredentials>false</msChapV2:UseWinLogonCredentials></msChapV2:EapType></baseEap:Eap><msPeap:EnableQuarantineChecks>false</msPeap:EnableQuarantineChecks><msPeap:RequireCryptoBinding>false</msPeap:RequireCryptoBinding><msPeap:PeapExtensions/></msPeap:EapType></baseEap:Eap></Config></EapHostConfig></EAPConfig></OneX></security></MSM></WLANProfile>"#
    )
}

/// The per-user credentials of a PEAP-MSCHAPv2 profile (`domain\user` is split; every text is escaped).
pub(super) fn eap_user_xml(user: &str, pass: &str) -> String {
    let (domain, user) = user.split_once('\\').unwrap_or(("", user));
    let (d, u, p) = (xml_escape(domain), xml_escape(user), xml_escape(pass));
    format!(
        r#"<?xml version="1.0"?><EapHostUserCredentials xmlns="http://www.microsoft.com/provisioning/EapHostUserCredentials" xmlns:eapCommon="http://www.microsoft.com/provisioning/EapCommon" xmlns:baseEap="http://www.microsoft.com/provisioning/BaseEapMethodUserCredentials"><EapMethod><eapCommon:Type>25</eapCommon:Type><eapCommon:AuthorId>0</eapCommon:AuthorId></EapMethod><Credentials xmlns:eapUser="http://www.microsoft.com/provisioning/EapUserPropertiesV1" xmlns:baseEap="http://www.microsoft.com/provisioning/BaseEapUserPropertiesV1" xmlns:MsPeap="http://www.microsoft.com/provisioning/MsPeapUserPropertiesV1" xmlns:MsChapV2="http://www.microsoft.com/provisioning/MsChapV2UserPropertiesV1"><baseEap:Eap><baseEap:Type>25</baseEap:Type><MsPeap:EapType><baseEap:Eap><baseEap:Type>26</baseEap:Type><MsChapV2:EapType><MsChapV2:Username>{u}</MsChapV2:Username><MsChapV2:Password>{p}</MsChapV2:Password><MsChapV2:LogonDomain>{d}</MsChapV2:LogonDomain></MsChapV2:EapType></baseEap:Eap></MsPeap:EapType></baseEap:Eap></Credentials></EapHostUserCredentials>"#
    )
}

/// Saves an 802.1X profile with the user's credentials and starts connecting. Ok: the profile's name (deleted again if the
/// connection fails, so wrong credentials are not kept).
pub fn add_eap_and_connect(ssid: &str, raw: &[u8], auth: &str, user: &str, pass: &str, server: &str, hidden: bool, iface: Option<&GUID>) -> Result<String, String> {
    if !valid_server_name(server) {
        return Err(t!("Укажите имя сервера RADIUS: без него сертификат сервера проверить нельзя, а отключать проверку мы не будем", "Enter the RADIUS server name: without it the server certificate cannot be validated, and we will not disable validation", tw: "請輸入 RADIUS 伺服器名稱：沒有它就無法驗證伺服器憑證，而我們不會停用驗證").into());
    }
    let Some((c, guid)) = pick(iface) else { return Err(t!("Нет адаптера Wi-Fi", "No Wi-Fi adapter", ja: "Wi-Fi アダプターがありません", pt: "Sem adaptador Wi-Fi", zh: "没有 Wi-Fi 适配器", es: "No hay adaptador Wi-Fi", de: "Kein Wi-Fi-Adapter", fr: "Aucun adaptateur Wi-Fi", tr: "Wi-Fi bağdaştırıcısı yok", tw: "沒有 Wi-Fi 介面卡", uk: "Немає адаптера Wi-Fi").into()) };
    let xml = wide(&eap_profile_xml(ssid, raw, auth, hidden, server));
    let mut reason = 0u32;
    let rc = unsafe { WlanSetProfile(c.0, &guid, 0, xml.as_ptr(), null(), 1, null(), &mut reason) };
    if rc != 0 {
        return Err(if rc == ERROR_ACCESS_DENIED { t!("Windows запретила сохранять сети (политика)", "Windows refused to save networks (policy)", ja: "Windows がネットワークの保存を拒否しました (ポリシー)", pt: "O Windows recusou salvar redes (política)", zh: "Windows 拒绝保存网络（策略限制）", es: "Windows se negó a guardar redes (directiva)", de: "Windows verweigert das Speichern von Netzwerken (Richtlinie)", fr: "Windows a refusé d’enregistrer les réseaux (stratégie)", tr: "Windows ağları kaydetmeyi reddetti (ilke)", tw: "Windows 拒絕儲存網路（原則）", uk: "Windows заборонила зберігати мережі (політика)").into() } else { tf!("Профиль не принят: {}", "Profile rejected: {}", ja: "プロファイルが受け付けられませんでした: {}", pt: "Perfil rejeitado: {}", zh: "配置文件被拒绝：{}", es: "Perfil rechazado: {}", de: "Profil abgelehnt: {}", fr: "Profil refusé : {}", tr: "Profil reddedildi: {}", tw: "設定檔遭到拒絕：{}", uk: "Профіль відхилено: {}", reason_text(reason)) });
    }
    let mut creds = wide(&eap_user_xml(user, pass));
    let rc = unsafe { WlanSetProfileEapXmlUserData(c.0, &guid, wide(ssid).as_ptr(), 0, creds.as_ptr(), null()) };
    creds.fill(0); // the password is in there: not left in freed memory
    if rc != 0 {
        forget(ssid);
        return Err(tf!("Не удалось сохранить учётные данные: {}", "Could not save the credentials: {}", ja: "資格情報を保存できませんでした: {}", pt: "Não foi possível salvar as credenciais: {}", zh: "无法保存凭据：{}", es: "No se pudieron guardar las credenciales: {}", de: "Die Anmeldeinformationen konnten nicht gespeichert werden: {}", fr: "Impossible d’enregistrer les identifiants : {}", tr: "Kimlik bilgileri kaydedilemedi: {}", tw: "無法儲存認證：{}", uk: "Не вдалося зберегти облікові дані: {}", reason_text(rc)));
    }
    if !connect(ssid, &guid) {
        forget(ssid);
        return Err(t!("Не удалось начать подключение", "Could not start connecting", ja: "接続を開始できませんでした", pt: "Não foi possível iniciar a conexão", zh: "无法开始连接", es: "No se pudo iniciar la conexión", de: "Verbindungsaufbau konnte nicht gestartet werden", fr: "Impossible de démarrer la connexion", tr: "Bağlantı başlatılamadı", tw: "無法開始連線", uk: "Не вдалося розпочати підключення").into());
    }
    Ok(ssid.to_string())
}
