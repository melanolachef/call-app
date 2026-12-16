//! Minimal HTTP/1.1 + HTTPS (rustls) JSON client for the CPX Call REST APIs.
//!
//! Zero external HTTP client dependency: speaks HTTP/1.1 directly over TCP or
//! `rustls` (already locked in `desktop/Cargo.lock`), supporting both local
//! `http://localhost:3001` and production `https://cpx-call.fly.dev`.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

use rustls::{ClientConfig, ClientConnection, RootCertStore, StreamOwned};
use rustls_pki_types::ServerName;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use url::Url;

use crate::protocol::{FriendWhere, IceServer};

/// Signed-in CPX Call account returned by `GET /api/me`.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AccountUser {
    pub id: i64,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub nick: String,
}

/// One accepted account friend returned by `GET /api/amigos`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AccountFriend {
    pub id: i64,
    #[serde(default)]
    pub username: Option<String>,
    #[serde(default)]
    pub nick: String,
    #[serde(default)]
    pub online: bool,
    #[serde(default)]
    pub sala: Option<String>,
    #[serde(default)]
    pub pessoas: Option<u32>,
    #[serde(default)]
    pub nao_lidas: u32,
    #[serde(default)]
    pub ultima_msg: Option<String>,
    #[serde(default)]
    pub ultima_minha: bool,
}

/// Full friends + pending requests payload returned by `GET /api/amigos`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct AccountFriendsResp {
    #[serde(default)]
    pub amigos: Vec<AccountFriend>,
    #[serde(default)]
    pub recebidos: Vec<AccountUser>,
    #[serde(default)]
    pub enviados: Vec<AccountUser>,
}

/// One 30-day direct message returned by `GET /api/mensagens/{id}`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct DirectMessage {
    pub id: i64,
    pub de: i64,
    #[serde(default)]
    pub texto: String,
    #[serde(default)]
    pub em: i64,
}

/// One voice room inside a CPX Call group.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GroupRoomInfo {
    pub id: String,
    #[serde(default)]
    pub nome: String,
}

/// One persistent text channel inside a CPX Call group.
#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct GroupChannelInfo {
    pub id: i64,
    #[serde(default)]
    pub nome: String,
}

/// Summary of a CPX Call group returned by `GET /api/grupos` or `POST /api/grupos`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GroupSummary {
    pub id: i64,
    #[serde(default)]
    pub nome: String,
    #[serde(default)]
    pub icone: String,
    #[serde(default)]
    pub dono: bool,
    #[serde(default)]
    pub convite: String,
    #[serde(default)]
    pub membros: i64,
    #[serde(default)]
    pub salas: Vec<GroupRoomInfo>,
    #[serde(default)]
    pub canais: Vec<GroupChannelInfo>,
}

/// One message in a group text channel (`GET /api/grupos/{id}/mensagens`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GroupMessage {
    pub id: i64,
    #[serde(default)]
    pub membro: i64,
    #[serde(default)]
    pub nick: String,
    #[serde(default)]
    pub texto: String,
    #[serde(default)]
    pub imagem: bool,
    #[serde(default)]
    pub gif: String,
    #[serde(default)]
    pub em: i64,
    #[serde(default)]
    pub voce: bool,
}

/// One member returned by `GET /api/grupos/{id}`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GroupMemberInfo {
    pub id: i64,
    #[serde(default)]
    pub nick: String,
    #[serde(default)]
    pub usuario: Option<String>,
    #[serde(default)]
    pub dono: bool,
    #[serde(default)]
    pub voce: bool,
}

/// Detailed group payload returned by `GET /api/grupos/{id}`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GroupDetail {
    pub id: i64,
    #[serde(default)]
    pub nome: String,
    #[serde(default)]
    pub icone: String,
    #[serde(default)]
    pub dono: bool,
    #[serde(default)]
    pub convite: String,
    #[serde(default)]
    pub salas: Vec<GroupRoomInfo>,
    #[serde(default)]
    pub canais: Vec<GroupChannelInfo>,
    #[serde(default)]
    pub membros: Vec<GroupMemberInfo>,
}

/// One GIF media rendition returned by `GET /api/gifs`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GifMedia {
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub w: u32,
    #[serde(default)]
    pub h: u32,
}

/// One GIF search result returned by `GET /api/gifs`.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GifResult {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub preview: GifMedia,
    #[serde(default)]
    pub gif: GifMedia,
}

/// One participant currently inside a group's voice room (`GET /api/grupos/{id}/agora`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GroupNowPerson {
    #[serde(default)]
    pub nick: String,
    #[serde(default)]
    pub membro: Option<i64>,
}

/// Live occupancy snapshot of a group (`GET /api/grupos/{id}/agora`).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct GroupNow {
    #[serde(default)]
    pub salas: BTreeMap<String, Vec<GroupNowPerson>>,
    #[serde(default)]
    pub online: Vec<i64>,
}

const IO_TIMEOUT: Duration = Duration::from_secs(10);

/// Client for `/api/*` endpoints on a CPX Call server.
#[derive(Clone)]
pub struct ApiClient {
    base_url: String,
    device_key: String,
    session_token: Option<String>,
    tls: Arc<ClientConfig>,
}

impl ApiClient {
    pub fn new(base_url: &str, device_key: &str) -> Self {
        Self::with_session(base_url, device_key, None)
    }

    pub fn with_session(base_url: &str, device_key: &str, session_token: Option<&str>) -> Self {
        let token = session_token
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(str::to_owned);
        Self {
            base_url: base_url.trim_end_matches('/').to_owned(),
            device_key: device_key.to_owned(),
            session_token: token,
            tls: build_tls_config(),
        }
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    /// `GET /api/ice` — STUN/TURN configuration.
    pub fn fetch_ice(&self) -> Result<Vec<IceServer>, String> {
        #[derive(serde::Deserialize)]
        struct Resp {
            #[serde(rename = "iceServers")]
            ice_servers: Vec<IceServer>,
        }
        let resp: Resp = self.get_json("/api/ice")?;
        Ok(resp.ice_servers)
    }

    /// `GET /api/rooms?ids=a,b` — active participant counts per room.
    pub fn fetch_room_counts(&self, ids: &[String]) -> Result<BTreeMap<String, u32>, String> {
        if ids.is_empty() {
            return Ok(BTreeMap::new());
        }
        let query = ids.join(",");
        self.get_json(&format!("/api/rooms?ids={query}"))
    }

    /// `GET /api/friends?codes=A,B` — where each friend code is online right now.
    pub fn fetch_friends(
        &self,
        codes: &[String],
    ) -> Result<BTreeMap<String, Option<FriendWhere>>, String> {
        if codes.is_empty() {
            return Ok(BTreeMap::new());
        }
        let query = codes.join(",");
        self.get_json(&format!("/api/friends?codes={query}"))
    }

    /// `GET /api/me` — signed-in account info, or `Ok(None)` when signed out / disabled.
    pub fn fetch_me(&self) -> Result<Option<AccountUser>, String> {
        let (status, body) = self.request("GET", "/api/me", None)?;
        if status == 401 || status == 404 {
            return Ok(None);
        }
        if !(200..300).contains(&status) {
            return Err(format!("HTTP {status}: {}", String::from_utf8_lossy(&body)));
        }
        let user: AccountUser =
            serde_json::from_slice(&body).map_err(|e| format!("JSON inválido: {e}"))?;
        Ok(Some(user))
    }

    /// `POST /api/me` — updates account `@username` and/or display `nick`.
    pub fn update_me(
        &self,
        username: Option<&str>,
        nick: Option<&str>,
    ) -> Result<AccountUser, String> {
        let mut body = json!({});
        if let Some(u) = username.map(str::trim).filter(|s| !s.is_empty()) {
            body["username"] = json!(u);
        }
        if let Some(n) = nick.map(str::trim).filter(|s| !s.is_empty()) {
            body["nick"] = json!(n);
        }
        self.post_json("/api/me", &body)
    }

    /// `POST /auth/sair` — invalidates this session token on the server.
    pub fn logout(&self) -> Result<(), String> {
        let _ = self.request("POST", "/auth/sair", Some(b"{}"))?;
        Ok(())
    }

    /// `GET /api/amigos` — account friends (with live online/room/unread DM info) + pending requests.
    pub fn fetch_account_friends(&self) -> Result<AccountFriendsResp, String> {
        self.get_json("/api/amigos")
    }

    /// `POST /api/amigos {"username": ...}` — sends a friend request by exact `@username`.
    pub fn request_account_friend(&self, username: &str) -> Result<Value, String> {
        self.post_json("/api/amigos", &json!({ "username": username.trim() }))
    }

    /// `POST /api/amigos/{id}/aceitar` — accepts a received friend request.
    pub fn accept_account_friend(&self, user_id: i64) -> Result<(), String> {
        let _: Value = self.post_json(&format!("/api/amigos/{user_id}/aceitar"), &json!({}))?;
        Ok(())
    }

    /// `DELETE /api/amigos/{id}` — declines/cancels a request or unfriends.
    pub fn remove_account_friend(&self, user_id: i64) -> Result<(), String> {
        let _: Value = self.delete_json(&format!("/api/amigos/{user_id}"))?;
        Ok(())
    }

    /// `GET /api/mensagens/{id}` — loads recent 30-day direct messages with a friend.
    pub fn fetch_dm(&self, friend_id: i64) -> Result<Vec<DirectMessage>, String> {
        #[derive(Deserialize)]
        struct Resp {
            #[serde(default)]
            mensagens: Vec<DirectMessage>,
        }
        let resp: Resp = self.get_json(&format!("/api/mensagens/{friend_id}"))?;
        Ok(resp.mensagens)
    }

    /// `POST /api/mensagens/{id} {"texto": ...}` — sends a direct message to a friend.
    pub fn send_dm(&self, friend_id: i64, text: &str) -> Result<DirectMessage, String> {
        self.post_json(
            &format!("/api/mensagens/{friend_id}"),
            &json!({ "texto": text }),
        )
    }

    /// `GET /api/grupos` — groups this device belongs to (when accounts/groups are enabled).
    pub fn list_groups(&self) -> Result<Value, String> {
        self.get_json("/api/grupos")
    }

    /// Typed `GET /api/grupos` returning every group this device/account belongs to.
    pub fn fetch_groups(&self) -> Result<Vec<GroupSummary>, String> {
        #[derive(Deserialize)]
        struct Resp {
            #[serde(default)]
            grupos: Vec<GroupSummary>,
        }
        let resp: Resp = self.get_json("/api/grupos")?;
        Ok(resp.grupos)
    }

    /// `POST /api/grupos` — creates a new group with its default `#geral` channel and voice room.
    pub fn create_group(&self, name: &str, nick: &str) -> Result<GroupSummary, String> {
        self.post_json("/api/grupos", &json!({ "nome": name, "nick": nick }))
    }

    /// `POST /api/convites/{code}` — joins a group by invite code.
    pub fn accept_invite(&self, code: &str, nick: &str) -> Result<GroupSummary, String> {
        let clean: String = code
            .trim()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
            .collect();
        if clean.is_empty() {
            return Err("código de convite inválido".to_owned());
        }
        self.post_json(&format!("/api/convites/{clean}"), &json!({ "nick": nick }))
    }

    /// `POST /api/grupos/{id}/salas` — creates a new voice room inside a group (owner only).
    pub fn add_group_room(&self, group_id: i64, name: &str) -> Result<GroupSummary, String> {
        self.post_json(
            &format!("/api/grupos/{group_id}/salas"),
            &json!({ "nome": name }),
        )
    }

    /// `POST /api/grupos/{id}/canais` — creates a new text channel inside a group (owner only).
    pub fn add_group_channel(&self, group_id: i64, name: &str) -> Result<GroupSummary, String> {
        self.post_json(
            &format!("/api/grupos/{group_id}/canais"),
            &json!({ "nome": name }),
        )
    }

    /// `PUT /api/grupos/nick` — updates your displayed nick across every group.
    pub fn update_group_nick(&self, nick: &str) -> Result<(), String> {
        let _: Value = self.put_json("/api/grupos/nick", &json!({ "nick": nick }))?;
        Ok(())
    }

    /// `PUT /api/grupos/{id}` — renames a group (owner only).
    pub fn rename_group(&self, group_id: i64, name: &str) -> Result<GroupSummary, String> {
        self.put_json(&format!("/api/grupos/{group_id}"), &json!({ "nome": name }))
    }

    /// `PUT /api/grupos/{id}/icone` — updates or clears a group's icon data URL (owner only).
    pub fn set_group_icon(
        &self,
        group_id: i64,
        icon_data_url: &str,
    ) -> Result<GroupSummary, String> {
        self.put_json(
            &format!("/api/grupos/{group_id}/icone"),
            &json!({ "icone": icon_data_url }),
        )
    }

    /// `POST /api/grupos/{id}/convite` — rotates a group's invite code (owner only).
    pub fn reinvite_group(&self, group_id: i64) -> Result<GroupSummary, String> {
        self.post_json(&format!("/api/grupos/{group_id}/convite"), &json!({}))
    }

    /// `POST /api/grupos/{id}/sair` — leaves a group (non-owner).
    pub fn leave_group(&self, group_id: i64) -> Result<(), String> {
        let _: Value = self.post_json(&format!("/api/grupos/{group_id}/sair"), &json!({}))?;
        Ok(())
    }

    /// `DELETE /api/grupos/{id}` — deletes a group (owner only).
    pub fn delete_group(&self, group_id: i64) -> Result<(), String> {
        let _: Value = self.delete_json(&format!("/api/grupos/{group_id}"))?;
        Ok(())
    }

    /// `DELETE /api/grupos/{id}/canais/{cid}` — removes a text channel (owner only).
    pub fn remove_group_channel(
        &self,
        group_id: i64,
        channel_id: i64,
    ) -> Result<GroupSummary, String> {
        self.delete_json(&format!("/api/grupos/{group_id}/canais/{channel_id}"))
    }

    /// `DELETE /api/grupos/{id}/salas/{rid}` — removes a voice room (owner only).
    pub fn remove_group_room(&self, group_id: i64, room_id: &str) -> Result<GroupSummary, String> {
        self.delete_json(&format!("/api/grupos/{group_id}/salas/{room_id}"))
    }

    /// `DELETE /api/grupos/{id}/membros/{mid}` — kicks a member from a group (owner only).
    pub fn kick_group_member(&self, group_id: i64, member_id: i64) -> Result<(), String> {
        let _: Value = self.delete_json(&format!("/api/grupos/{group_id}/membros/{member_id}"))?;
        Ok(())
    }

    /// `GET /api/grupos/{id}/agora` — live voice occupancy and online members.
    pub fn group_now(&self, group_id: &str) -> Result<Value, String> {
        self.get_json(&format!("/api/grupos/{group_id}/agora"))
    }

    /// Typed `GET /api/grupos/{id}/agora`.
    pub fn fetch_group_now(&self, group_id: i64) -> Result<GroupNow, String> {
        self.get_json(&format!("/api/grupos/{group_id}/agora"))
    }

    /// Typed `GET /api/grupos/{id}` including the full member list.
    pub fn fetch_group_detail(&self, group_id: i64) -> Result<GroupDetail, String> {
        self.get_json(&format!("/api/grupos/{group_id}"))
    }

    /// Downloads raw image bytes for a group chat picture (`GET /api/grupos/{id}/imagens/{msg_id}`).
    pub fn fetch_group_image_bytes(&self, group_id: i64, msg_id: i64) -> Result<Vec<u8>, String> {
        let path = format!("/api/grupos/{group_id}/imagens/{msg_id}");
        let (status, body) = self.request("GET", &path, None)?;
        if !(200..300).contains(&status) {
            return Err(format!("HTTP {status}"));
        }
        Ok(body)
    }

    /// Downloads raw image/GIF bytes from an absolute `http://` or `https://` URL
    /// (with up to 3 redirects and a 3 MB safety cap).
    pub fn fetch_url_bytes(&self, full_url: &str) -> Result<Vec<u8>, String> {
        let mut current = full_url.trim().to_owned();
        for _ in 0..4 {
            let url = Url::parse(&current).map_err(|e| format!("URL inválida: {e}"))?;
            if url.scheme() != "https" && url.scheme() != "http" {
                return Err("esquema não suportado".to_owned());
            }
            let host = url
                .host_str()
                .ok_or_else(|| "URL sem host".to_owned())?
                .to_owned();
            let port = url
                .port_or_known_default()
                .ok_or_else(|| "porta desconhecida".to_owned())?;
            let host_header = match url.port() {
                Some(p) => format!("{host}:{p}"),
                None => host.clone(),
            };
            let target = match url.query() {
                Some(q) => format!("{}?{}", url.path(), q),
                None => url.path().to_owned(),
            };
            let req = format!(
                "GET {target} HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: CPX-Call-Native/1.0\r\nAccept: image/*,*/*;q=0.8\r\nConnection: close\r\n\r\n"
            );
            let tcp = TcpStream::connect((host.as_str(), port))
                .map_err(|e| format!("conexão falhou: {e}"))?;
            let _ = tcp.set_read_timeout(Some(IO_TIMEOUT));
            let _ = tcp.set_write_timeout(Some(IO_TIMEOUT));

            let (status, location, body) = if url.scheme() == "https" {
                let server_name =
                    ServerName::try_from(host).map_err(|e| format!("TLS host inválido: {e}"))?;
                let conn = ClientConnection::new(self.tls.clone(), server_name)
                    .map_err(|e| format!("TLS: {e}"))?;
                let mut stream = StreamOwned::new(conn, tcp);
                write_and_read_with_location(&mut stream, req.as_bytes(), None, 3 * 1024 * 1024)?
            } else {
                let mut stream = tcp;
                write_and_read_with_location(&mut stream, req.as_bytes(), None, 3 * 1024 * 1024)?
            };

            if matches!(status, 301 | 302 | 303 | 307 | 308) {
                if let Some(loc) = location {
                    if let Ok(next) = url.join(&loc) {
                        current = next.to_string();
                        continue;
                    }
                }
                return Err(format!("redirecionamento HTTP {status} sem destino"));
            }
            if !(200..300).contains(&status) {
                return Err(format!("HTTP {status}"));
            }
            return Ok(body);
        }
        Err("muitos redirecionamentos".to_owned())
    }

    /// `GET /api/grupos/{id}/mensagens` — recent text messages of a group channel.
    pub fn group_messages(&self, group_id: &str, channel: Option<&str>) -> Result<Value, String> {
        let path = match channel {
            Some(ch) if !ch.is_empty() => format!("/api/grupos/{group_id}/mensagens?canal={ch}"),
            _ => format!("/api/grupos/{group_id}/mensagens"),
        };
        self.get_json(&path)
    }

    /// Typed `GET /api/grupos/{id}/mensagens?canal=<id>`.
    pub fn fetch_group_messages(
        &self,
        group_id: i64,
        channel_id: Option<i64>,
    ) -> Result<Vec<GroupMessage>, String> {
        #[derive(Deserialize)]
        struct Resp {
            #[serde(default)]
            mensagens: Vec<GroupMessage>,
        }
        let path = match channel_id {
            Some(ch) if ch > 0 => format!("/api/grupos/{group_id}/mensagens?canal={ch}"),
            _ => format!("/api/grupos/{group_id}/mensagens"),
        };
        let resp: Resp = self.get_json(&path)?;
        Ok(resp.mensagens)
    }

    /// `POST /api/grupos/{id}/mensagens` — posts a text message in a group channel.
    pub fn send_group_message(
        &self,
        group_id: &str,
        channel: Option<&str>,
        text: &str,
    ) -> Result<Value, String> {
        let mut body = json!({ "texto": text });
        if let Some(ch) = channel.filter(|s| !s.is_empty()) {
            if let Ok(n) = ch.parse::<i64>() {
                body["canal"] = json!(n);
            }
        }
        self.post_json(&format!("/api/grupos/{group_id}/mensagens"), &body)
    }

    /// Typed `POST /api/grupos/{id}/mensagens`.
    pub fn post_group_message(
        &self,
        group_id: i64,
        channel_id: Option<i64>,
        text: &str,
    ) -> Result<GroupMessage, String> {
        let mut body = json!({ "texto": text });
        if let Some(ch) = channel_id.filter(|&id| id > 0) {
            body["canal"] = json!(ch);
        }
        self.post_json(&format!("/api/grupos/{group_id}/mensagens"), &body)
    }

    /// `POST /api/grupos/{id}/mensagens {"gif": ...}` — sends a GIF to a group channel.
    pub fn post_group_gif(
        &self,
        group_id: i64,
        channel_id: Option<i64>,
        gif_url: &str,
    ) -> Result<GroupMessage, String> {
        let mut body = json!({ "gif": gif_url });
        if let Some(ch) = channel_id.filter(|&id| id > 0) {
            body["canal"] = json!(ch);
        }
        self.post_json(&format!("/api/grupos/{group_id}/mensagens"), &body)
    }

    /// `POST /api/grupos/{id}/imagens[?canal=<id>]` — uploads a PNG/JPEG/WebP picture (<= 512 KB).
    pub fn upload_group_image(
        &self,
        group_id: i64,
        channel_id: Option<i64>,
        bytes: &[u8],
        content_type: &str,
    ) -> Result<GroupMessage, String> {
        let path = match channel_id {
            Some(ch) if ch > 0 => format!("/api/grupos/{group_id}/imagens?canal={ch}"),
            _ => format!("/api/grupos/{group_id}/imagens"),
        };
        let (status, resp) =
            self.request_with_content_type("POST", &path, Some(bytes), content_type)?;
        if !(200..300).contains(&status) {
            return Err(extract_error_msg(status, &resp));
        }
        serde_json::from_slice(&resp).map_err(|e| format!("JSON inválido: {e}"))
    }

    /// `GET /api/gifs[?q=...]` — trending or searched GIFs proxied by the CPX Call server.
    pub fn search_gifs(&self, query: &str) -> Result<Vec<GifResult>, String> {
        #[derive(Deserialize)]
        struct Resp {
            #[serde(default)]
            results: Vec<GifResult>,
        }
        let q = query.trim();
        let path = if q.is_empty() {
            "/api/gifs".to_owned()
        } else {
            format!("/api/gifs?q={}", percent_encode(q))
        };
        let resp: Resp = self.get_json(&path)?;
        Ok(resp.results)
    }

    pub fn get_json<T: DeserializeOwned>(&self, path_and_query: &str) -> Result<T, String> {
        let (status, body) = self.request("GET", path_and_query, None)?;
        if !(200..300).contains(&status) {
            return Err(extract_error_msg(status, &body));
        }
        serde_json::from_slice(&body).map_err(|e| format!("JSON inválido: {e}"))
    }

    pub fn post_json<T: DeserializeOwned>(
        &self,
        path_and_query: &str,
        payload: &Value,
    ) -> Result<T, String> {
        let bytes = serde_json::to_vec(payload).map_err(|e| e.to_string())?;
        let (status, body) = self.request("POST", path_and_query, Some(&bytes))?;
        if !(200..300).contains(&status) {
            return Err(extract_error_msg(status, &body));
        }
        serde_json::from_slice(&body).map_err(|e| format!("JSON inválido: {e}"))
    }

    pub fn put_json<T: DeserializeOwned>(
        &self,
        path_and_query: &str,
        payload: &Value,
    ) -> Result<T, String> {
        let bytes = serde_json::to_vec(payload).map_err(|e| e.to_string())?;
        let (status, body) = self.request("PUT", path_and_query, Some(&bytes))?;
        if !(200..300).contains(&status) {
            return Err(extract_error_msg(status, &body));
        }
        serde_json::from_slice(&body).map_err(|e| format!("JSON inválido: {e}"))
    }

    pub fn delete_json<T: DeserializeOwned>(&self, path_and_query: &str) -> Result<T, String> {
        let (status, body) = self.request("DELETE", path_and_query, None)?;
        if !(200..300).contains(&status) {
            return Err(extract_error_msg(status, &body));
        }
        serde_json::from_slice(&body).map_err(|e| format!("JSON inválido: {e}"))
    }

    fn request(
        &self,
        method: &str,
        path_and_query: &str,
        body: Option<&[u8]>,
    ) -> Result<(u16, Vec<u8>), String> {
        self.request_with_content_type(method, path_and_query, body, "application/json")
    }

    fn request_with_content_type(
        &self,
        method: &str,
        path_and_query: &str,
        body: Option<&[u8]>,
        content_type: &str,
    ) -> Result<(u16, Vec<u8>), String> {
        let full = format!("{}{}", self.base_url, path_and_query);
        let url = Url::parse(&full).map_err(|e| format!("URL inválida: {e}"))?;
        let host = url
            .host_str()
            .ok_or_else(|| "URL sem host".to_owned())?
            .to_owned();
        let port = url
            .port_or_known_default()
            .ok_or_else(|| "porta desconhecida".to_owned())?;
        let host_header = match url.port() {
            Some(p) => format!("{host}:{p}"),
            None => host.clone(),
        };
        let origin = format!("{}://{}", url.scheme(), host_header);
        let target = match url.query() {
            Some(q) => format!("{}?{}", url.path(), q),
            None => url.path().to_owned(),
        };

        let mut req = format!(
            "{method} {target} HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: cpx-call-native\r\nOrigin: {origin}\r\nAccept: application/json\r\nConnection: close\r\n"
        );
        if !self.device_key.is_empty() {
            req.push_str(&format!("X-Cpx-Aparelho: {}\r\n", self.device_key));
        }
        if let Some(tok) = self.session_token.as_deref() {
            req.push_str(&format!("Cookie: cpx_sessao={tok}\r\n"));
        }
        if let Some(b) = body {
            req.push_str(&format!(
                "Content-Type: {content_type}\r\nContent-Length: {}\r\n",
                b.len()
            ));
        }
        req.push_str("\r\n");

        let tcp = TcpStream::connect((host.as_str(), port))
            .map_err(|e| format!("não deu para conectar em {host}:{port}: {e}"))?;
        let _ = tcp.set_read_timeout(Some(IO_TIMEOUT));
        let _ = tcp.set_write_timeout(Some(IO_TIMEOUT));

        if url.scheme() == "https" {
            let server_name =
                ServerName::try_from(host).map_err(|e| format!("nome TLS inválido: {e}"))?;
            let conn = ClientConnection::new(self.tls.clone(), server_name)
                .map_err(|e| format!("erro TLS: {e}"))?;
            let mut stream = StreamOwned::new(conn, tcp);
            write_and_read(&mut stream, req.as_bytes(), body)
        } else {
            let mut stream = tcp;
            write_and_read(&mut stream, req.as_bytes(), body)
        }
    }
}

fn percent_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for &b in input.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else if b == b' ' {
            out.push('+');
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn extract_error_msg(status: u16, body: &[u8]) -> String {
    if let Ok(v) = serde_json::from_slice::<Value>(body) {
        if let Some(msg) = v.get("error").and_then(Value::as_str) {
            return msg.to_owned();
        }
    }
    format!("HTTP {status}: {}", String::from_utf8_lossy(body))
}

fn write_and_read<S: Read + Write>(
    stream: &mut S,
    head: &[u8],
    body: Option<&[u8]>,
) -> Result<(u16, Vec<u8>), String> {
    let (status, _loc, bytes) = write_and_read_with_location(stream, head, body, 8 * 1024 * 1024)?;
    Ok((status, bytes))
}

fn write_and_read_with_location<S: Read + Write>(
    stream: &mut S,
    head: &[u8],
    body: Option<&[u8]>,
    max_bytes: usize,
) -> Result<(u16, Option<String>, Vec<u8>), String> {
    stream
        .write_all(head)
        .map_err(|e| format!("erro ao enviar requisição: {e}"))?;
    if let Some(b) = body {
        stream
            .write_all(b)
            .map_err(|e| format!("erro ao enviar corpo: {e}"))?;
    }
    stream.flush().map_err(|e| format!("flush: {e}"))?;

    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    reader
        .read_line(&mut status_line)
        .map_err(|e| format!("erro lendo resposta HTTP: {e}"))?;
    let status: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| format!("status HTTP inválido: {status_line:?}"))?;

    let mut chunked = false;
    let mut content_length: Option<usize> = None;
    let mut location: Option<String> = None;
    loop {
        let mut line = String::new();
        reader
            .read_line(&mut line)
            .map_err(|e| format!("erro lendo cabeçalhos: {e}"))?;
        let trimmed = line.trim();
        if trimmed.is_empty() {
            break;
        }
        if let Some((k, v)) = trimmed.split_once(':') {
            if k.eq_ignore_ascii_case("transfer-encoding")
                && v.to_ascii_lowercase().contains("chunked")
            {
                chunked = true;
            } else if k.eq_ignore_ascii_case("content-length") {
                content_length = v.trim().parse().ok();
            } else if k.eq_ignore_ascii_case("location") {
                location = Some(v.trim().to_owned());
            }
        }
    }

    let out = if chunked {
        read_chunked(&mut reader)?
    } else if let Some(len) = content_length {
        if len > max_bytes {
            return Err("resposta grande demais".to_owned());
        }
        let mut buf = vec![0u8; len];
        reader
            .read_exact(&mut buf)
            .map_err(|e| format!("erro lendo corpo: {e}"))?;
        buf
    } else {
        let mut buf = Vec::new();
        reader
            .take(max_bytes as u64)
            .read_to_end(&mut buf)
            .map_err(|e| format!("erro lendo corpo: {e}"))?;
        buf
    };
    Ok((status, location, out))
}

fn read_chunked<R: BufRead>(reader: &mut R) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    loop {
        let mut line = String::new();
        reader
            .read_line(&mut line)
            .map_err(|e| format!("erro lendo tamanho de chunk: {e}"))?;
        let size_hex = line.trim().split(';').next().unwrap_or("");
        let size = usize::from_str_radix(size_hex, 16)
            .map_err(|_| format!("tamanho de chunk inválido: {size_hex:?}"))?;
        if size == 0 {
            break;
        }
        let start = out.len();
        out.resize(start + size, 0);
        reader
            .read_exact(&mut out[start..])
            .map_err(|e| format!("erro lendo chunk: {e}"))?;
        let mut crlf = String::new();
        let _ = reader.read_line(&mut crlf);
    }
    Ok(out)
}

/// Shared TLS configuration using the OS native root certificate store.
pub(crate) fn build_tls_config() -> Arc<ClientConfig> {
    let mut roots = RootCertStore::empty();
    let loaded = rustls_native_certs::load_native_certs();
    for cert in loaded.certs {
        let _ = roots.add(cert);
    }
    let config =
        ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
            .with_safe_default_protocol_versions()
            .expect("TLS versions")
            .with_root_certificates(roots)
            .with_no_client_auth();
    Arc::new(config)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn reads_content_length_and_chunked_json_responses() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();

        let server = std::thread::spawn(move || {
            for i in 0..2 {
                let (mut sock, _) = listener.accept().unwrap();
                let mut req_buf = [0u8; 1024];
                let _ = sock.read(&mut req_buf);
                if i == 0 {
                    let body = r#"{"iceServers":[{"urls":"stun:stun.l.google.com:19302"}]}"#;
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
                        body.len(),
                        body
                    );
                    sock.write_all(resp.as_bytes()).unwrap();
                } else {
                    let resp = "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n9\r\n{\"sala\":2\r\n1\r\n}\r\n0\r\n\r\n";
                    sock.write_all(resp.as_bytes()).unwrap();
                }
            }
        });

        let api = ApiClient::new(
            &format!("http://{addr}"),
            "00112233445566778899aabbccddeeff",
        );
        let ice = api.fetch_ice().unwrap();
        assert_eq!(ice.len(), 1);
        assert_eq!(ice[0].stun_urls(), vec!["stun:stun.l.google.com:19302"]);

        let counts = api.fetch_room_counts(&["sala".to_owned()]).unwrap();
        assert_eq!(counts.get("sala"), Some(&2));
        server.join().unwrap();
    }
}
