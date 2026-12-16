//! `cpx-core`: pure-Rust CPX Call client core (protocol types, WebSocket room
//! client, HTTP/HTTPS REST client, and local configuration/identity storage).

pub mod http_client;
pub mod protocol;
pub mod room;
pub mod storage;

pub use http_client::{
    AccountFriend, AccountFriendsResp, AccountUser, ApiClient, DirectMessage, GifMedia, GifResult,
    GroupChannelInfo, GroupDetail, GroupMemberInfo, GroupMessage, GroupNow, GroupNowPerson,
    GroupRoomInfo, GroupSummary,
};
pub use protocol::{
    ChatEntry, FriendWhere, IceServer, PeerProfile, PeerState, ShareInfo, TurnAwayReason,
    VoiceState,
};
pub use room::{RoomClient, RoomEvent, RoomJoinParams};
pub use storage::{
    default_config_path, format_friend_code, friend_code, generate_room_id, normalize_friend_code,
    AppConfig, QualityPrefs, SavedFriend, SavedRoom, SavedSound, VoicePrefs, DEFAULT_SERVER_URL,
};
