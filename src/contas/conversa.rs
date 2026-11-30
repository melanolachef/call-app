//! A group's text channel (#223), like Discord's #geral: any member reads
//! and writes it from anywhere, also without being in one of the group's
//! rooms. Kept in SQLite for 30 days like the direct messages (#180): text,
//! and pictures pasted in (a print of the game), shrunk by the page first.
//! The list only says a message has a picture; the picture itself comes from
//! its own route, so polling stays light. Pages ask for what is new every few
//! seconds while the channel is on screen; nothing is pushed.

use axum::{
    body::Bytes,
    extract::{FromRef, Path, RawQuery, State},
    http::{header, HeaderMap},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use rusqlite::{params, OptionalExtension};
use serde::Deserialize;
use serde_json::{json, Value};

use super::grupos::{db_err, no_member, with_member, Member};
use super::mensagens::{clean_text, KEEP_SECS};
use super::perfil::chat_gif_url;
use super::{now, off, Contas, ContasState, Problem};

/// Messages per page (older ones on scroll), and at most this many new ones
/// per poll.
const PAGE: i64 = 50;
const NEWER_MAX: i64 = 100;
/// A picture in the channel, already shrunk by the page.
pub const IMAGE_MAX: usize = 512 * 1024;
/// Pictures one person may send to a group in 10 minutes.
const IMAGES_PER_10_MIN: i64 = 20;

/// The picture's type from its first bytes (the request's header isn't
/// trusted): JPEG, PNG, GIF or WebP, nothing else.
pub fn image_type(bytes: &[u8]) -> Option<&'static str> {
    match bytes {
        [0xFF, 0xD8, 0xFF, ..] => Some("image/jpeg"),
        [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, ..] => Some("image/png"),
        [b'G', b'I', b'F', b'8', b'7' | b'9', b'a', ..] => Some("image/gif"),
        [b'R', b'I', b'F', b'F', _, _, _, _, b'W', b'E', b'B', b'P', ..] => Some("image/webp"),
        _ => None,
    }
}

#[derive(Debug, PartialEq)]
pub struct GroupMessage {
    pub id: i64,
    /// The author's member id in the group (`membros[].id`).
    pub member: i64,
    /// The author's name when they wrote it.
    pub nick: String,
    pub text: String,
    pub at: i64,
    /// It carries a picture (`GET .../imagens/{id}`).
    pub image: bool,
    /// Animated GIF URL from the picker service, if any.
    pub gif: String,
}

impl GroupMessage {
    fn json(&self, me: i64) -> Value {
        json!({
            "id": self.id,
            "membro": self.member,
            "nick": self.nick,
            "texto": self.text,
            "em": self.at,
            "imagem": self.image,
            "gif": self.gif,
            "voce": self.member == me,
        })
    }
}

/// Which page of the channel.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Page {
    /// The newest messages.
    Latest,
    /// Older than this id (scrolling up).
    Before(i64),
    /// Newer than this id (the poll).
    After(i64),
}

impl Contas {
    /// The asking member's id in `group` and the name shown for them; only
    /// for members.
    fn me_in_group(&self, member: &Member, group: i64) -> Result<(i64, String), Problem> {
        self.group_of(member, group)?;
        self.db()
            .query_row(
                "SELECT m.rowid, COALESCE(NULLIF(u.nick, ''), m.nick)
                 FROM group_members m LEFT JOIN users u ON m.member = 'u:' || u.id
                 WHERE m.group_id = ?1 AND m.member = ?2",
                params![group, member.key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(db_err)?
            .ok_or(Problem::NoGroup)
    }

    /// Resolves `channel` inside `group`, defaulting to the group's first text
    /// channel when omitted (keeps older clients working on #geral).
    fn resolve_channel(&self, group: i64, channel: Option<i64>) -> Result<i64, Problem> {
        let db = self.db();
        match channel {
            Some(id) => db
                .query_row(
                    "SELECT id FROM group_channels WHERE id = ?1 AND group_id = ?2",
                    params![id, group],
                    |r| r.get(0),
                )
                .optional()
                .map_err(db_err)?
                .ok_or(Problem::NoGroup),
            None => db
                .query_row(
                    "SELECT id FROM group_channels WHERE group_id = ?1 ORDER BY position, id LIMIT 1",
                    params![group],
                    |r| r.get(0),
                )
                .optional()
                .map_err(db_err)?
                .ok_or(Problem::NoGroup),
        }
    }

    /// Writes `text` in one of the group's text channels (first channel if `None`).
    pub fn send_to_group_channel(
        &self,
        member: &Member,
        group: i64,
        channel: Option<i64>,
        text: &str,
    ) -> Result<(GroupMessage, i64), Problem> {
        let (me, nick) = self.me_in_group(member, group)?;
        let channel_id = self.resolve_channel(group, channel)?;
        let text = clean_text(text).ok_or(Problem::EmptyMessage)?;
        let at = now();
        let db = self.db();
        db.execute(
            "DELETE FROM group_messages WHERE created_at < ?1",
            params![at - KEEP_SECS],
        )
        .map_err(db_err)?;
        db.execute(
            "INSERT INTO group_messages (group_id, channel_id, member, nick, body, created_at) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![group, channel_id, me, nick, text, at],
        )
        .map_err(db_err)?;
        let message = GroupMessage {
            id: db.last_insert_rowid(),
            member: me,
            nick,
            text,
            at,
            image: false,
            gif: String::new(),
        };
        Ok((message, me))
    }

    /// Posts a GIF from the picker service in one of the group's text channels.
    pub fn send_gif_to_group_channel(
        &self,
        member: &Member,
        group: i64,
        channel: Option<i64>,
        gif: &str,
    ) -> Result<(GroupMessage, i64), Problem> {
        let (me, nick) = self.me_in_group(member, group)?;
        let channel_id = self.resolve_channel(group, channel)?;
        let gif = gif.trim();
        if !chat_gif_url(gif) {
            return Err(Problem::BadImage);
        }
        let at = now();
        let db = self.db();
        db.execute(
            "DELETE FROM group_messages WHERE created_at < ?1",
            params![at - KEEP_SECS],
        )
        .map_err(db_err)?;
        db.execute(
            "INSERT INTO group_messages (group_id, channel_id, member, nick, body, created_at, gif)
             VALUES (?1, ?2, ?3, ?4, '', ?5, ?6)",
            params![group, channel_id, me, nick, at, gif],
        )
        .map_err(db_err)?;
        let message = GroupMessage {
            id: db.last_insert_rowid(),
            member: me,
            nick,
            text: String::new(),
            at,
            image: false,
            gif: gif.to_owned(),
        };
        Ok((message, me))
    }

    #[cfg(test)]
    pub fn send_gif_to_group(
        &self,
        member: &Member,
        group: i64,
        gif: &str,
    ) -> Result<(GroupMessage, i64), Problem> {
        self.send_gif_to_group_channel(member, group, None, gif)
    }

    /// Writes `text` in the group's default channel.
    #[cfg(test)]
    pub fn send_to_group(
        &self,
        member: &Member,
        group: i64,
        text: &str,
    ) -> Result<(GroupMessage, i64), Problem> {
        self.send_to_group_channel(member, group, None, text)
    }

    /// Posts a picture in one of the group's text channels (a message of its own).
    pub fn send_image_to_group_channel(
        &self,
        member: &Member,
        group: i64,
        channel: Option<i64>,
        bytes: &[u8],
    ) -> Result<(GroupMessage, i64), Problem> {
        let (me, nick) = self.me_in_group(member, group)?;
        let channel_id = self.resolve_channel(group, channel)?;
        if bytes.len() > IMAGE_MAX {
            return Err(Problem::Limit("A imagem é grande demais (até 512 KB)."));
        }
        let kind = image_type(bytes).ok_or(Problem::BadImage)?;
        let at = now();
        let db = self.db();
        db.execute(
            "DELETE FROM group_messages WHERE created_at < ?1",
            params![at - KEEP_SECS],
        )
        .map_err(db_err)?;
        let recent: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM group_messages
                 WHERE group_id = ?1 AND member = ?2 AND image IS NOT NULL AND created_at > ?3",
                params![group, me, at - 600],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        if recent >= IMAGES_PER_10_MIN {
            return Err(Problem::Limit(
                "Muitas imagens em pouco tempo. Espere uns minutos.",
            ));
        }
        db.execute(
            "INSERT INTO group_messages (group_id, channel_id, member, nick, body, created_at, image, image_type)
             VALUES (?1, ?2, ?3, ?4, '', ?5, ?6, ?7)",
            params![group, channel_id, me, nick, at, bytes, kind],
        )
        .map_err(db_err)?;
        let message = GroupMessage {
            id: db.last_insert_rowid(),
            member: me,
            nick,
            text: String::new(),
            at,
            image: true,
            gif: String::new(),
        };
        Ok((message, me))
    }

    #[cfg(test)]
    pub fn send_image_to_group(
        &self,
        member: &Member,
        group: i64,
        bytes: &[u8],
    ) -> Result<(GroupMessage, i64), Problem> {
        self.send_image_to_group_channel(member, group, None, bytes)
    }

    /// A picture of the channel and its type; only for members.
    pub fn group_image(
        &self,
        member: &Member,
        group: i64,
        message: i64,
    ) -> Result<(Vec<u8>, String), Problem> {
        self.me_in_group(member, group)?;
        self.db()
            .query_row(
                "SELECT image, image_type FROM group_messages
                 WHERE id = ?1 AND group_id = ?2 AND image IS NOT NULL AND created_at >= ?3",
                params![message, group, now() - KEEP_SECS],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(db_err)?
            .ok_or(Problem::NoImage)
    }

    /// A page of one of the group's text channels, oldest first, and the asker's member id.
    pub fn group_channel_messages(
        &self,
        member: &Member,
        group: i64,
        channel: Option<i64>,
        page: Page,
    ) -> Result<(Vec<GroupMessage>, i64), Problem> {
        let (me, _) = self.me_in_group(member, group)?;
        let channel_id = self.resolve_channel(group, channel)?;
        let since = now() - KEEP_SECS;
        let (sql, mark, limit) = match page {
            Page::Latest => ("id < ?3 ORDER BY id DESC", i64::MAX, PAGE),
            Page::Before(id) => ("id < ?3 ORDER BY id DESC", id, PAGE),
            Page::After(id) => ("id > ?3 ORDER BY id ASC", id, NEWER_MAX),
        };
        let db = self.db();
        let mut stmt = db
            .prepare(&format!(
                "SELECT id, member, nick, body, created_at, image IS NOT NULL, gif FROM group_messages
                 WHERE group_id = ?1 AND channel_id = ?2 AND created_at >= ?4 AND {sql} LIMIT ?5"
            ))
            .map_err(db_err)?;
        let mut list: Vec<GroupMessage> = stmt
            .query_map(params![group, channel_id, mark, since, limit], |r| {
                Ok(GroupMessage {
                    id: r.get(0)?,
                    member: r.get(1)?,
                    nick: r.get(2)?,
                    text: r.get(3)?,
                    at: r.get(4)?,
                    image: r.get(5)?,
                    gif: r.get(6)?,
                })
            })
            .map_err(db_err)?
            .collect::<Result<_, _>>()
            .map_err(db_err)?;
        if !matches!(page, Page::After(_)) {
            list.reverse();
        }
        Ok((list, me))
    }

    #[cfg(test)]
    pub fn group_messages(
        &self,
        member: &Member,
        group: i64,
        page: Page,
    ) -> Result<(Vec<GroupMessage>, i64), Problem> {
        self.group_channel_messages(member, group, None, page)
    }

    /// Deletes one message: its author or the group's owner.
    pub fn delete_group_message(
        &self,
        member: &Member,
        group: i64,
        message: i64,
    ) -> Result<(), Problem> {
        let (_, owner) = self.group_of(member, group)?;
        let (me, _) = self.me_in_group(member, group)?;
        let author: Option<i64> = self
            .db()
            .query_row(
                "SELECT member FROM group_messages WHERE id = ?1 AND group_id = ?2",
                params![message, group],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        match author {
            None => Ok(()), // already gone
            Some(author) if author == me || owner == member.key => {
                self.db()
                    .execute("DELETE FROM group_messages WHERE id = ?1", params![message])
                    .map_err(db_err)?;
                Ok(())
            }
            Some(_) => Err(Problem::NotOwner),
        }
    }
}

// ---------- rotas ----------

pub fn routes<S>() -> Router<S>
where
    S: Clone + Send + Sync + 'static,
    ContasState: FromRef<S>,
{
    Router::new()
        .route("/api/grupos/{id}/mensagens", get(read).post(write))
        .route("/api/grupos/{id}/mensagens/{msg}", delete(remove))
        .route("/api/grupos/{id}/imagens", post(upload))
        .route("/api/grupos/{id}/imagens/{msg}", get(image))
}

fn query_i64(query: &str, name: &str) -> Option<i64> {
    query
        .split('&')
        .find_map(|p| p.strip_prefix(name)?.strip_prefix('='))
        .and_then(|v| v.parse::<i64>().ok())
}

fn page(query: Option<String>) -> Page {
    let query = query.unwrap_or_default();
    match (query_i64(&query, "depois"), query_i64(&query, "antes")) {
        (Some(id), _) => Page::After(id),
        (None, Some(id)) => Page::Before(id),
        (None, None) => Page::Latest,
    }
}

/// `GET /api/grupos/{id}/mensagens[?canal=<id>&antes=<id>|depois=<id>]` ->
/// `{"mensagens": [{id, membro, nick, texto, em, voce}]}`, oldest first.
async fn read(
    State(contas): State<ContasState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    RawQuery(query): RawQuery,
) -> Response {
    let channel = query.as_deref().and_then(|q| query_i64(q, "canal"));
    with_member(contas, &headers, |contas, member| {
        let (list, me) = contas.group_channel_messages(member, id, channel, page(query))?;
        Ok(json!({ "mensagens": list.iter().map(|m| m.json(me)).collect::<Vec<_>>() }))
    })
}

#[derive(Deserialize)]
struct Write {
    #[serde(default)]
    texto: String,
    #[serde(default)]
    gif: String,
    #[serde(default)]
    canal: Option<i64>,
}

/// `POST /api/grupos/{id}/mensagens {"texto"|"gif", "canal"?}` -> the message.
async fn write(
    State(contas): State<ContasState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<Write>,
) -> Response {
    with_member(contas, &headers, |contas, member| {
        let (message, me) = if !body.gif.trim().is_empty() {
            contas.send_gif_to_group_channel(member, id, body.canal, &body.gif)?
        } else {
            contas.send_to_group_channel(member, id, body.canal, &body.texto)?
        };
        Ok(message.json(me))
    })
}

/// `POST /api/grupos/{id}/imagens[?canal=<id>]` with the picture's bytes as the body
/// (JPEG, PNG, GIF or WebP, up to 512 KB) -> the new message.
async fn upload(
    State(contas): State<ContasState>,
    headers: HeaderMap,
    Path(id): Path<i64>,
    RawQuery(query): RawQuery,
    body: Bytes,
) -> Response {
    let channel = query.as_deref().and_then(|q| query_i64(q, "canal"));
    with_member(contas, &headers, |contas, member| {
        let (message, me) = contas.send_image_to_group_channel(member, id, channel, &body)?;
        Ok(message.json(me))
    })
}

/// `GET /api/grupos/{id}/imagens/{msg}` -> the picture (members only; the
/// page fetches it with its member header and shows a blob).
async fn image(
    State(contas): State<ContasState>,
    headers: HeaderMap,
    Path((id, msg)): Path<(i64, i64)>,
) -> Response {
    let Some(contas) = contas else { return off() };
    let Some(member) = contas.member(&headers, None) else {
        return no_member();
    };
    match contas.group_image(&member, id, msg) {
        Ok((bytes, kind)) => (
            [
                (header::CONTENT_TYPE, kind),
                // Never changes; private: it's behind the member check.
                (
                    header::CACHE_CONTROL,
                    "private, max-age=2592000, immutable".to_owned(),
                ),
            ],
            bytes,
        )
            .into_response(),
        Err(problem) => problem.into_response(),
    }
}

/// `DELETE /api/grupos/{id}/mensagens/{msg}`: the author or the owner.
async fn remove(
    State(contas): State<ContasState>,
    headers: HeaderMap,
    Path((id, msg)): Path<(i64, i64)>,
) -> Response {
    with_member(contas, &headers, |contas, member| {
        contas.delete_group_message(member, id, msg)?;
        Ok(json!({}))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contas::grupos::device_key;
    use crate::contas::tests::memory;

    fn device(n: u8) -> Member {
        let key = device_key(&format!("{n:02x}").repeat(16)).unwrap();
        Member {
            device: Some(key.clone()),
            key,
        }
    }

    #[test]
    fn knows_picture_types_by_their_bytes() {
        assert_eq!(image_type(&[0xFF, 0xD8, 0xFF, 0xE0, 0]), Some("image/jpeg"));
        assert_eq!(image_type(b"\x89PNG\r\n\x1a\nxxxx"), Some("image/png"));
        assert_eq!(image_type(b"GIF89a....."), Some("image/gif"));
        assert_eq!(image_type(b"RIFF\0\0\0\0WEBPVP8 "), Some("image/webp"));
        assert_eq!(image_type(b"<svg onload=alert(1)>"), None);
        assert_eq!(image_type(b"RIFF\0\0\0\0WAVEfmt "), None);
        assert_eq!(image_type(&[]), None);
    }

    #[test]
    fn members_send_and_see_pictures() {
        let contas = memory("http://nada");
        let (ana, beto, caio) = (device(1), device(2), device(3));
        let group = contas.create_group(&ana, "Turma", "Ana").unwrap();
        let invite = contas.group(&ana, group).unwrap()["convite"]
            .as_str()
            .unwrap()
            .to_owned();
        contas.accept_invite(&beto, &invite, "Beto").unwrap();
        let jpeg = [0xFF, 0xD8, 0xFF, 0xE0, 1, 2, 3, 4];

        assert_eq!(
            contas
                .send_image_to_group(&ana, group, b"<html>")
                .map(|_| ()),
            Err(Problem::BadImage)
        );
        assert!(contas
            .send_image_to_group(&ana, group, &vec![0xFF; IMAGE_MAX + 1])
            .is_err());
        assert_eq!(
            contas.send_image_to_group(&caio, group, &jpeg).map(|_| ()),
            Err(Problem::NoGroup)
        );
        let (sent, _) = contas.send_image_to_group(&ana, group, &jpeg).unwrap();
        assert!(sent.image && sent.text.is_empty());

        // In the list only as "has a picture"; the bytes for members only.
        let (list, _) = contas.group_messages(&beto, group, Page::Latest).unwrap();
        assert!(list[0].image);
        assert_eq!(
            contas.group_image(&beto, group, sent.id),
            Ok((jpeg.to_vec(), "image/jpeg".to_owned()))
        );
        assert_eq!(
            contas.group_image(&caio, group, sent.id),
            Err(Problem::NoGroup)
        );
        let (text, _) = contas.send_to_group(&ana, group, "oi").unwrap();
        assert_eq!(
            contas.group_image(&beto, group, text.id),
            Err(Problem::NoImage)
        );

        // At most 20 in 10 minutes per person.
        for _ in 1..20 {
            contas.send_image_to_group(&ana, group, &jpeg).unwrap();
        }
        assert!(matches!(
            contas.send_image_to_group(&ana, group, &jpeg),
            Err(Problem::Limit(_))
        ));
        assert!(contas.send_image_to_group(&beto, group, &jpeg).is_ok());
    }

    #[test]
    fn members_write_read_and_delete() {
        let contas = memory("http://nada");
        let (ana, beto, caio) = (device(1), device(2), device(3));
        let group = contas.create_group(&ana, "Turma", "Ana").unwrap();
        let invite = contas.group(&ana, group).unwrap()["convite"]
            .as_str()
            .unwrap()
            .to_owned();
        contas.accept_invite(&beto, &invite, "Beto").unwrap();

        // Not a member: neither reads nor writes.
        assert_eq!(
            contas.send_to_group(&caio, group, "oi"),
            Err(Problem::NoGroup)
        );
        assert!(contas.group_messages(&caio, group, Page::Latest).is_err());
        assert_eq!(
            contas.send_to_group(&ana, group, "   "),
            Err(Problem::EmptyMessage)
        );

        let (first, ana_id) = contas.send_to_group(&ana, group, " bora jogar? ").unwrap();
        assert_eq!(first.text, "bora jogar?");
        assert_eq!(first.nick, "Ana");
        let (second, beto_id) = contas.send_to_group(&beto, group, "bora").unwrap();
        assert_ne!(ana_id, beto_id);

        let (list, me) = contas.group_messages(&beto, group, Page::Latest).unwrap();
        assert_eq!(me, beto_id);
        assert_eq!(
            list.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(),
            ["bora jogar?", "bora"]
        );
        let (newer, _) = contas
            .group_messages(&ana, group, Page::After(first.id))
            .unwrap();
        assert_eq!(newer, [second]);
        let (older, _) = contas
            .group_messages(&ana, group, Page::Before(first.id))
            .unwrap();
        assert!(older.is_empty());

        // Beto can't delete Ana's; the owner deletes anyone's.
        assert_eq!(
            contas.delete_group_message(&beto, group, first.id),
            Err(Problem::NotOwner)
        );
        let (list, _) = contas.group_messages(&ana, group, Page::Latest).unwrap();
        contas
            .delete_group_message(&ana, group, list[1].id)
            .unwrap();
        contas
            .delete_group_message(&beto, group, list[0].id)
            .unwrap_err();
        contas
            .delete_group_message(&ana, group, list[0].id)
            .unwrap();
        assert!(contas
            .group_messages(&ana, group, Page::Latest)
            .unwrap()
            .0
            .is_empty());

        // Deleting the group takes its channel with it.
        contas.send_to_group(&beto, group, "tchau").unwrap();
        contas.delete_group(&ana, group).unwrap();
        let left: i64 = contas
            .db()
            .query_row("SELECT COUNT(*) FROM group_messages", [], |r| r.get(0))
            .unwrap();
        assert_eq!(left, 0);
    }

    #[test]
    fn leaving_takes_your_messages_and_signing_in_keeps_them() {
        let contas = memory("http://nada");
        let (ana, beto, caio, dani) = (device(1), device(2), device(3), device(4));
        let group = contas.create_group(&ana, "Turma", "Ana").unwrap();
        let invite = contas.group(&ana, group).unwrap()["convite"]
            .as_str()
            .unwrap()
            .to_owned();
        let texts = |who: &Member| -> Vec<String> {
            let (list, _) = contas.group_messages(who, group, Page::Latest).unwrap();
            list.into_iter().map(|m| m.text).collect()
        };
        for (who, nick) in [(&beto, "Beto"), (&caio, "Caio"), (&dani, "Dani")] {
            contas.accept_invite(who, &invite, nick).unwrap();
            contas
                .send_to_group(who, group, &format!("oi do {nick}"))
                .unwrap();
        }

        contas.leave_group(&beto, group).unwrap();
        let caio_id = contas.group_messages(&caio, group, Page::Latest).unwrap().1;
        contas.remove_member(&ana, group, caio_id).unwrap();
        assert_eq!(texts(&ana), ["oi do Dani"]);

        // Dani signs in, and her account already was in the group: her
        // browser's messages become the account's.
        let account = Member {
            key: "u:77".into(),
            device: None,
        };
        contas.accept_invite(&account, &invite, "Dani").unwrap();
        let signed_in = Member {
            key: "u:77".into(),
            device: dani.device.clone(),
        };
        contas.claim_device(&signed_in).unwrap();
        let (list, me) = contas
            .group_messages(&signed_in, group, Page::Latest)
            .unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].member, me);
        contas
            .delete_group_message(&signed_in, group, list[0].id)
            .unwrap();
    }

    #[test]
    fn pages_of_fifty() {
        let contas = memory("http://nada");
        let ana = device(1);
        let group = contas.create_group(&ana, "Turma", "Ana").unwrap();
        for i in 0..60 {
            contas.send_to_group(&ana, group, &format!("m{i}")).unwrap();
        }
        let (latest, _) = contas.group_messages(&ana, group, Page::Latest).unwrap();
        assert_eq!(latest.len(), 50);
        assert_eq!(latest[0].text, "m10");
        assert_eq!(latest[49].text, "m59");
        let (older, _) = contas
            .group_messages(&ana, group, Page::Before(latest[0].id))
            .unwrap();
        assert_eq!(older.len(), 10);
        assert_eq!(older[0].text, "m0");
    }

    #[test]
    fn page_from_the_query() {
        assert_eq!(page(None), Page::Latest);
        assert_eq!(page(Some("antes=12".into())), Page::Before(12));
        assert_eq!(page(Some("depois=7".into())), Page::After(7));
        assert_eq!(page(Some("antesx=3".into())), Page::Latest);
    }

    #[test]
    fn members_send_and_see_gifs_only_from_the_service() {
        let contas = memory("http://nada");
        let ana = device(1);
        let group = contas.create_group(&ana, "Turma", "Ana").unwrap();

        let ok = "https://static.klipy.com/ii/abc123/funny.gif";
        let (sent, _) = contas.send_gif_to_group(&ana, group, ok).unwrap();
        assert_eq!(sent.gif, ok);
        assert!(sent.text.is_empty());
        assert!(!sent.image);

        let (list, _) = contas.group_messages(&ana, group, Page::Latest).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].gif, ok);

        for bad in [
            "http://static.klipy.com/a.gif",
            "https://evil.example/a.gif",
            "https://static.klipy.com/a.png",
            "https://static.klipy.com/a.gif#p=1,2,3",
        ] {
            assert_eq!(
                contas.send_gif_to_group(&ana, group, bad).unwrap_err(),
                Problem::BadImage
            );
        }
    }

    #[test]
    fn multiple_text_channels_keep_messages_separate() {
        let contas = memory("http://nada");
        let (ana, beto) = (device(1), device(2));
        let group = contas.create_group(&ana, "Turma", "Ana").unwrap();
        let invite = contas.group(&ana, group).unwrap()["convite"]
            .as_str()
            .unwrap()
            .to_owned();
        contas.accept_invite(&beto, &invite, "Beto").unwrap();

        // Starts with one default #geral channel.
        let canais = contas.group(&ana, group).unwrap()["canais"]
            .as_array()
            .unwrap()
            .clone();
        assert_eq!(canais.len(), 1);
        let geral = canais[0]["id"].as_i64().unwrap();
        assert_eq!(canais[0]["nome"], "geral");

        // Only the owner can create, rename or delete text channels.
        assert_eq!(
            contas.add_channel(&beto, group, "memes").unwrap_err(),
            Problem::NotOwner
        );
        assert!(matches!(
            contas.delete_channel(&ana, group, geral),
            Err(Problem::Limit(_))
        ));

        let memes = contas.add_channel(&ana, group, "memes").unwrap();
        contas
            .rename_channel(&ana, group, memes, "clipes e memes")
            .unwrap();
        let updated = contas.group(&ana, group).unwrap();
        assert_eq!(updated["canais"][1]["nome"], "clipes e memes");

        // Messages stay isolated per channel.
        contas
            .send_to_group_channel(&ana, group, Some(geral), "oi geral")
            .unwrap();
        contas
            .send_to_group_channel(&beto, group, Some(memes), "olha esse clipe")
            .unwrap();

        let (m_geral, _) = contas
            .group_channel_messages(&ana, group, Some(geral), Page::Latest)
            .unwrap();
        let (m_memes, _) = contas
            .group_channel_messages(&ana, group, Some(memes), Page::Latest)
            .unwrap();
        assert_eq!(m_geral.len(), 1);
        assert_eq!(m_geral[0].text, "oi geral");
        assert_eq!(m_memes.len(), 1);
        assert_eq!(m_memes[0].text, "olha esse clipe");

        // Deleting a channel clears only its own messages.
        contas.delete_channel(&ana, group, memes).unwrap();
        assert_eq!(
            contas
                .group_channel_messages(&ana, group, Some(memes), Page::Latest)
                .unwrap_err(),
            Problem::NoGroup
        );
        let (still, _) = contas
            .group_channel_messages(&ana, group, Some(geral), Page::Latest)
            .unwrap();
        assert_eq!(still.len(), 1);
        assert_eq!(still[0].text, "oi geral");
    }
}
