//! Teams services beyond chat: chat folders (the sections of the chat list)
//! from the chat aggregation service, and presence.

use std::collections::HashMap;

use anyhow::{bail, Context, Result};
use reqwest::Client;
use serde_json::{json, Value};

use crate::session::Session;

const CSA_RESOURCE: &str = "https://chatsvcagg.teams.microsoft.com";
const PRESENCE_RESOURCE: &str = "https://presence.teams.microsoft.com";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderKind {
    /// "Favorites": the pinned section (VIPs in Teams' UI)
    Favorites,
    UserCreated,
    /// everything not in another section
    RecentChats,
    MeetingChats,
    MutedChats,
    /// Saved, drafts, … (shown by clients their own way)
    QuickViews,
    TeamsAndChannels,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderSort {
    MostRecent,
    Custom,
    Alphabetical,
}

#[derive(Debug, Clone)]
pub struct Folder {
    pub id: String,
    pub name: String,
    pub kind: FolderKind,
    pub sort: FolderSort,
    /// "Unread only" of the section's View
    pub unread_only: bool,
    /// conversation ids, in the user's order
    pub items: Vec<String>,
    pub expanded: bool,
}

/// The sections' address, or one section's.
fn folders_url(session: &Session, id: Option<&str>) -> String {
    let base = format!(
        "https://teams.microsoft.com/api/csa/{}/api/v1/teams/users/me/conversationFolders?supportsAdditionalSystemGeneratedFolders=true&supportsSliceItems=true",
        session.api_region()
    );
    let mut url = reqwest::Url::parse(&base).expect("a fixed address");
    if let (Some(id), Ok(mut path)) = (id, url.path_segments_mut()) {
        path.push(id);
    }
    url.into()
}

/// The user's chat list sections, in their order.
pub async fn folders(http: &Client, session: &mut Session) -> Result<Vec<Folder>> {
    let token = session.token_for(http, CSA_RESOURCE).await?;
    let url = folders_url(session, None);
    let v = get(http, &url, &token).await?;
    Ok(parse_folders(&v))
}

/// A change to the sections, as Teams web sends it.
pub enum FolderAction<'a> {
    /// a chat into a section
    Add { folder: &'a str, item: &'a str },
    /// a chat out of a section (back to Chats)
    Remove { folder: &'a str, item: &'a str },
    /// a section's chats in this order (custom order)
    Reorder { folder: &'a str, items: &'a [String] },
}

impl FolderAction<'_> {
    fn json(&self) -> Value {
        match self {
            FolderAction::Add { folder, item } => json!({ "action": "AddItem", "folderId": folder, "itemId": item }),
            FolderAction::Remove { folder, item } => json!({ "action": "RemoveItem", "folderId": folder, "itemId": item }),
            FolderAction::Reorder { folder, items } => json!({ "action": "ReorderItems", "folderId": folder, "newItemsOrder": items }),
        }
    }
}

/// `items` with `item` before `before` (none, or one that isn't there: last).
fn moved(items: &[String], item: &str, before: Option<&str>) -> Vec<String> {
    let mut order: Vec<String> = items.iter().filter(|i| *i != item).cloned().collect();
    let at = before.and_then(|b| order.iter().position(|i| i == b)).unwrap_or(order.len());
    order.insert(at, item.to_string());
    order
}

/// Puts chat `item` before `before` (none: last) in section `folder`, in
/// the order it has on the server now: another app may have changed it.
pub async fn reorder_folder(http: &Client, session: &mut Session, folder: &str, item: &str, before: Option<&str>) -> Result<()> {
    let token = session.token_for(http, CSA_RESOURCE).await?;
    let url = folders_url(session, None);
    let now = get(http, &url, &token).await?;
    let items = parse_folders(&now).into_iter().find(|f| f.id == folder).map(|f| f.items).unwrap_or_default();
    if !items.iter().any(|i| i == item) {
        bail!("the chat is no longer in this section");
    }
    let order = moved(&items, item, before);
    if order == items {
        return Ok(());
    }
    send_actions(http, &url, &token, &now["folderHierarchyVersion"], &[FolderAction::Reorder { folder, items: &order }]).await
}

/// Changes the sections: moving a chat is an `Add` to the new one and a
/// `Remove` from the old one, in one call. The service wants the folders'
/// current `folderHierarchyVersion`, so they are read first.
pub async fn change_folders(http: &Client, session: &mut Session, actions: &[FolderAction<'_>]) -> Result<()> {
    let token = session.token_for(http, CSA_RESOURCE).await?;
    let url = folders_url(session, None);
    let version = get(http, &url, &token).await?["folderHierarchyVersion"].clone();
    send_actions(http, &url, &token, &version, actions).await
}

async fn send_actions(http: &Client, url: &str, token: &str, version: &Value, actions: &[FolderAction<'_>]) -> Result<()> {
    let body = json!({
        "folderHierarchyVersion": version,
        "supportsAdditionalSystemGeneratedFolders": true,
        "supportsSliceItems": true,
        "actions": actions.iter().map(FolderAction::json).collect::<Vec<_>>(),
    });
    let resp = http.post(url).bearer_auth(token).json(&body).send().await?;
    let status = resp.status();
    if !status.is_success() {
        bail!("sections: HTTP {status}: {}", resp.text().await.unwrap_or_default());
    }
    Ok(())
}

/// A new section of yours, last in the list; its id. Teams wants the name
/// beside the actions, not in one (an `AddFolder` with no more).
pub async fn add_folder(http: &Client, session: &mut Session, name: &str) -> Result<String> {
    let name = name.trim();
    if name.is_empty() {
        bail!("a section needs a name");
    }
    let token = session.token_for(http, CSA_RESOURCE).await?;
    let url = folders_url(session, None);
    let before = get(http, &url, &token).await?;
    let known: Vec<String> = parse_folders(&before).into_iter().map(|f| f.id).collect();
    let body = json!({
        "folderHierarchyVersion": before["folderHierarchyVersion"],
        "supportsAdditionalSystemGeneratedFolders": true,
        "supportsSliceItems": true,
        "folderName": name,
        "actions": [{ "action": "AddFolder" }],
    });
    let resp = http.post(&url).bearer_auth(&token).json(&body).send().await?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        bail!("{}", folder_refusal(&text).unwrap_or_else(|| format!("new section: HTTP {status}: {text}")));
    }
    let after: Value = serde_json::from_str(&text).context("new section: the answer")?;
    parse_folders(&after)
        .into_iter()
        .find(|f| f.kind == FolderKind::UserCreated && f.name == name && !known.contains(&f.id))
        .map(|f| f.id)
        .context("new section: not in Teams' answer")
}

/// Why Teams said no to a section, when it is something to tell.
fn folder_refusal(body: &str) -> Option<String> {
    let v: Value = serde_json::from_str(body).ok()?;
    let why = match v["error"]["errorCode"].as_str()? {
        "DuplicateFolderNamesNotAllowed" => "there is a section with that name already",
        "MaxFolderThreshold" => "Teams allows no more sections",
        "InvalidFolderName" => "Teams won't take that name",
        "SystemGeneratedFolderReadOnly" => "Teams keeps this section as it is",
        _ => return None,
    };
    Some(why.to_string())
}

/// What changes in a section; what is `None` stays as it is.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct FolderChange {
    pub name: Option<String>,
    pub sort: Option<FolderSort>,
    pub unread_only: Option<bool>,
}

impl FolderChange {
    fn json(&self, version: &Value) -> Value {
        let mut v = json!({
            "folderHierarchyVersion": version,
            "supportsAdditionalSystemGeneratedFolders": true,
            "supportsSliceItems": true,
        });
        if let Some(name) = &self.name {
            v["folderName"] = json!(name.trim());
        }
        if let Some(sort) = self.sort {
            v["sortType"] = json!(match sort {
                FolderSort::MostRecent => "MostRecent",
                FolderSort::Custom => "UserDefinedCustomOrder",
                FolderSort::Alphabetical => "NameAlphabetical",
            });
        }
        if let Some(only) = self.unread_only {
            v["viewType"] = json!(if only { "UnreadOnly" } else { "All" });
        }
        v
    }
}

/// Renames a section, or changes its order or what it shows.
pub async fn update_folder(http: &Client, session: &mut Session, id: &str, change: &FolderChange) -> Result<()> {
    if change.name.as_ref().is_some_and(|n| n.trim().is_empty()) {
        bail!("a section needs a name");
    }
    let token = session.token_for(http, CSA_RESOURCE).await?;
    let version = get(http, &folders_url(session, None), &token).await?["folderHierarchyVersion"].clone();
    let resp = http.put(folders_url(session, Some(id))).bearer_auth(&token).json(&change.json(&version)).send().await?;
    let status = resp.status();
    if !status.is_success() {
        let text = resp.text().await.unwrap_or_default();
        bail!("{}", folder_refusal(&text).unwrap_or_else(|| format!("section: HTTP {status}: {text}")));
    }
    Ok(())
}

/// Takes a section of yours away (its chats go back to Chats).
pub async fn delete_folder(http: &Client, session: &mut Session, id: &str) -> Result<()> {
    let token = session.token_for(http, CSA_RESOURCE).await?;
    let list = folders_url(session, None);
    let version = get(http, &list, &token).await?["folderHierarchyVersion"].clone();
    let url = folders_url(session, Some(id));
    let body = json!({ "folderHierarchyVersion": version, "supportsAdditionalSystemGeneratedFolders": true, "supportsSliceItems": true });
    let resp = http.delete(&url).bearer_auth(&token).json(&body).send().await?;
    let status = resp.status();
    if !status.is_success() {
        bail!("delete section: HTTP {status}: {}", resp.text().await.unwrap_or_default());
    }
    Ok(())
}

fn parse_folders(v: &Value) -> Vec<Folder> {
    let mut folders: Vec<Folder> = v["conversationFolders"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|f| !f["isDeleted"].as_bool().unwrap_or(false))
        .map(|f| {
            let s = |k: &str| f[k].as_str().unwrap_or("").to_string();
            Folder {
                id: s("id"),
                name: s("name"),
                kind: match f["folderType"].as_str().unwrap_or("") {
                    "Favorites" => FolderKind::Favorites,
                    "UserCreated" => FolderKind::UserCreated,
                    "RecentChats" => FolderKind::RecentChats,
                    "MeetingChats" => FolderKind::MeetingChats,
                    "MutedChats" => FolderKind::MutedChats,
                    "QuickViews" => FolderKind::QuickViews,
                    "TeamsAndChannels" => FolderKind::TeamsAndChannels,
                    _ => FolderKind::Other,
                },
                sort: match f["sortType"].as_str().unwrap_or("") {
                    "UserDefinedCustomOrder" => FolderSort::Custom,
                    "NameAlphabetical" => FolderSort::Alphabetical,
                    _ => FolderSort::MostRecent,
                },
                // an older client kept it as a kind of sort; a view, when
                // there is one, is what counts
                unread_only: match f["viewType"].as_str() {
                    Some(view) => view == "UnreadOnly",
                    None => f["sortType"] == "UnreadOnly",
                },
                items: f["conversationFolderItems"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|i| i["conversationId"].as_str().map(str::to_string))
                    .collect(),
                expanded: f["isExpanded"].as_bool().unwrap_or(true),
            }
        })
        .collect();
    let order: Vec<&str> = v["conversationFolderOrder"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    folders.sort_by_key(|f| order.iter().position(|o| *o == f.id).unwrap_or(usize::MAX));
    folders
}

#[derive(Debug, Clone, Default)]
pub struct Presence {
    /// Available, Busy, DoNotDisturb, Away, BeRightBack, Offline, …
    pub availability: String,
    /// InACall, InAMeeting, Presenting, … (often = availability)
    pub activity: String,
    /// the status message people set
    pub note: Option<String>,
    pub out_of_office: bool,
}

/// What you can set your status to, as Teams offers it: (label, the
/// service's availability). "Offline" is "Appear offline".
pub const STATUSES: [(&str, &str); 6] = [
    ("Available", "Available"),
    ("Busy", "Busy"),
    ("Do not disturb", "DoNotDisturb"),
    ("Be right back", "BeRightBack"),
    ("Appear away", "Away"),
    ("Appear offline", "Offline"),
];

/// The body Teams web sends to set your status: "Offline" also says
/// "OffWork"; `until` (RFC 3339) ends it, else it lasts until reset.
fn status_body(availability: &str, until: Option<&str>) -> Value {
    let mut b = json!({ "availability": availability });
    if availability == "Offline" {
        b["activity"] = json!("OffWork");
    }
    if let Some(t) = until {
        b["desiredExpirationTime"] = json!(t);
    }
    b
}

/// The body that sets your status message (`message` empty clears it),
/// with an optional end (RFC 3339).
fn note_body(message: &str, until: Option<&str>) -> Value {
    let mut b = json!({ "message": message });
    if let Some(t) = until {
        b["expiry"] = json!(t);
    }
    b
}

/// Your presence service (regionGtms.presenceUPS), where Teams web sets
/// your status.
fn ups_base(session: &Session) -> String {
    session.presence_ups.clone().unwrap_or_else(|| "https://presence.teams.microsoft.com".to_string())
}

async fn put_presence(http: &Client, session: &mut Session, path: &str, body: Option<Value>) -> Result<()> {
    // a session saved before it was kept: ask authz once
    if session.presence_ups.is_none() {
        if let Ok(st) = crate::auth::skype_token(http, &session.access_token).await {
            session.presence_ups = st.presence_ups;
            let _ = session.save();
        }
    }
    let token = session.token_for(http, PRESENCE_RESOURCE).await?;
    let mut req = http.put(format!("{}/{path}", ups_base(session))).bearer_auth(&token).header("x-ms-client-type", "web");
    req = match body {
        Some(b) => req.json(&b),
        None => req.header("Content-Length", "0"),
    };
    let resp = req.send().await?;
    let status = resp.status();
    if !status.is_success() {
        bail!("{path}: HTTP {status}: {}", resp.text().await.unwrap_or_default());
    }
    Ok(())
}

/// Sets your status (`None`: reset, back to what your activity says), as
/// Teams web's "forceavailability" does.
pub async fn set_status(http: &Client, session: &mut Session, availability: Option<&str>, until: Option<&str>) -> Result<()> {
    put_presence(http, session, "v1/me/forceavailability/", availability.map(|a| status_body(a, until))).await
}

/// Sets your status message ("" clears it), as Teams web's "publishnote".
pub async fn set_status_message(http: &Client, session: &mut Session, message: &str, until: Option<&str>) -> Result<()> {
    put_presence(http, session, "v1/me/publishnote", Some(note_body(message, until))).await
}

/// Presence of people (by MRI).
pub async fn presence(http: &Client, session: &mut Session, mris: &[String]) -> Result<HashMap<String, Presence>> {
    if mris.is_empty() {
        return Ok(HashMap::new());
    }
    let token = session.token_for(http, PRESENCE_RESOURCE).await?;
    let body: Vec<Value> = mris.iter().map(|m| json!({ "mri": m, "source": "ups" })).collect();
    let resp = http
        .post("https://presence.teams.microsoft.com/v1/presence/getpresence/")
        .bearer_auth(&token)
        .json(&body)
        .send()
        .await?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        bail!("presence: HTTP {status}: {text}");
    }
    let v: Value = serde_json::from_str(&text).context("presence: bad JSON")?;
    Ok(v.as_array().into_iter().flatten().filter_map(presence_entry).collect())
}

/// One `{ mri, presence: { availability, activity, note, calendarData } }`,
/// as `getpresence` answers and presence pushes carry.
fn presence_entry(e: &Value) -> Option<(String, Presence)> {
    let p = &e["presence"];
    let mri = e["mri"].as_str()?.to_string();
    let s = |k: &str| p[k].as_str().unwrap_or("").to_string();
    Some((
        mri,
        Presence {
            availability: s("availability"),
            activity: s("activity"),
            note: p["note"]["message"].as_str().map(crate::html::to_plain).filter(|n| !n.trim().is_empty()),
            out_of_office: p["calendarData"]["isOutOfOffice"].as_bool().unwrap_or(false),
        },
    ))
}

/// The presences a pushed event carries (`{ presence: [...] }`, from a
/// subscription of [`subscribe_presence`]); `None` for any other event.
pub fn presence_push(body: &Value) -> Option<HashMap<String, Presence>> {
    let list = body["presence"].as_array()?;
    Some(list.iter().filter_map(presence_entry).collect())
}

/// Asks the presence service to push changes of `mris` to the push
/// connection `surl` of endpoint `epid` (100 a request, as Teams). A new
/// connection needs them again. Changes then come as events that
/// [`presence_push`] reads, so presence needs no polling.
pub async fn subscribe_presence(http: &Client, session: &mut Session, epid: &str, surl: &str, mris: &[String]) -> Result<()> {
    if mris.is_empty() {
        return Ok(());
    }
    let token = session.token_for(http, PRESENCE_RESOURCE).await?;
    for batch in mris.chunks(100) {
        let resp = http
            .post(format!("https://presence.teams.microsoft.com/v1/pubsub/subscriptions/{epid}"))
            .bearer_auth(&token)
            .header("x-ms-endpoint-id", epid)
            .header("x-ms-client-user-agent", "Teams-V2-Desktop")
            // required (a request without one is refused)
            .header("x-ms-correlation-id", crate::trouter::new_endpoint_id())
            .header("x-ms-client-version", "49/25113001312")
            .json(&subscription_body(surl, batch))
            .send()
            .await?;
        let status = resp.status();
        if !status.is_success() {
            bail!("presence subscription: HTTP {status}: {}", resp.text().await.unwrap_or_default());
        }
    }
    Ok(())
}

/// Makes this push endpoint one of your devices for presence, as Teams
/// web does: while it is connected you show as available, and as away
/// once [`crate::trouter::Connection`] reports you idle (`user.activity`
/// over the socket: "Transport" reporting). Made again on each connection.
pub async fn presence_endpoint(http: &Client, session: &mut Session, epid: &str) -> Result<()> {
    let token = session.token_for(http, PRESENCE_RESOURCE).await?;
    let resp = http
        .put("https://presence.teams.microsoft.com/v1/me/endpoints/")
        .bearer_auth(&token)
        .header("x-ms-endpoint-id", epid)
        .header("x-ms-client-user-agent", "Teams-V2-Web")
        .header("x-ms-correlation-id", crate::trouter::new_endpoint_id())
        .header("x-ms-client-version", "49/25113001312")
        .json(&endpoint_body(epid))
        .send()
        .await?;
    let status = resp.status();
    if !status.is_success() {
        bail!("presence endpoint: HTTP {status}: {}", resp.text().await.unwrap_or_default());
    }
    Ok(())
}

/// No longer one of your devices (on quitting): presence stops counting it
/// at once, not when the connection is found dead.
pub async fn presence_endpoint_gone(http: &Client, session: &mut Session, epid: &str) -> Result<()> {
    let token = session.token_for(http, PRESENCE_RESOURCE).await?;
    http.delete(format!("https://presence.teams.microsoft.com/v1/me/endpoints/{epid}"))
        .bearer_auth(&token)
        .header("x-ms-endpoint-id", epid)
        .header("x-ms-client-user-agent", "Teams-V2-Web")
        .header("x-ms-correlation-id", crate::trouter::new_endpoint_id())
        .header("x-ms-client-version", "49/25113001312")
        .send()
        .await?
        .error_for_status()?;
    Ok(())
}

fn endpoint_body(epid: &str) -> Value {
    json!({ "id": epid, "availability": "Available", "activity": "Available", "activityReporting": "Transport", "deviceType": "Web" })
}

fn subscription_body(surl: &str, mris: &[String]) -> Value {
    let add: Vec<Value> = mris.iter().map(|m| json!({ "mri": m })).collect();
    json!({
        "trouterUri": format!("{surl}TeamsUnifiedPresenceService"),
        "subscriptionsToAdd": add,
        "subscriptionsToRemove": [],
        "shouldPurgePreviousSubscriptions": false,
    })
}

/// The organization's own emoji, by reaction key (`name;object id`), with
/// their names: what Teams offers beside the standard ones. None when the
/// organization has none (or turned them off: 403).
pub async fn custom_emoji(http: &Client, session: &mut Session) -> Result<Vec<(String, String)>> {
    let token = session.token_for(http, CSA_RESOURCE).await?;
    let url = format!("https://teams.microsoft.com/api/csa/{}/api/v1/customemoji/metadata", session.api_region());
    let resp = http
        .get(&url)
        .bearer_auth(&token)
        .header("Accept", "application/json")
        .header("x-ms-client-type", "web")
        .header("x-ms-request-id", crate::trouter::new_endpoint_id())
        .send()
        .await?;
    if resp.status() == reqwest::StatusCode::FORBIDDEN {
        return Ok(Vec::new());
    }
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        bail!("custom emoji: HTTP {status}");
    }
    Ok(parse_custom_emoji(&serde_json::from_str(&text).context("custom emoji: bad JSON")?))
}

fn parse_custom_emoji(v: &Value) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = v["categories"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|c| c["emoticons"].as_array())
        .flatten()
        .filter(|e| e["isDeleted"] != true)
        .filter_map(|e| {
            let key = e["id"].as_str()?;
            crate::reactions::custom_picture(key, None)?;
            let name = e["shortcuts"][0].as_str().or_else(|| key.split(';').next()).unwrap_or(key);
            Some((key.to_string(), name.to_string()))
        })
        .collect();
    out.sort();
    out.dedup_by(|a, b| a.0 == b.0);
    out
}

async fn get(http: &Client, url: &str, token: &str) -> Result<Value> {
    let resp = http
        .get(url)
        .bearer_auth(token)
        .header("Accept", "application/json")
        .send()
        .await?;
    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        bail!("{url}: HTTP {status}: {text}");
    }
    serde_json::from_str(&text).with_context(|| format!("{url}: bad JSON"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_chat_takes_its_place_in_a_section() {
        let items: Vec<String> = ["a", "b", "c"].map(String::from).to_vec();
        assert_eq!(moved(&items, "c", Some("a")), ["c", "a", "b"]);
        assert_eq!(moved(&items, "a", Some("c")), ["b", "a", "c"]);
        assert_eq!(moved(&items, "a", None), ["b", "c", "a"]);
        // the one it was dropped before has left the section meanwhile
        assert_eq!(moved(&items, "a", Some("z")), ["b", "c", "a"]);
        assert_eq!(moved(&items, "b", Some("c")), items);
    }

    #[test]
    fn a_presence_device() {
        let b = endpoint_body("ep");
        assert_eq!((b["id"].as_str(), b["activityReporting"].as_str(), b["deviceType"].as_str()), (Some("ep"), Some("Transport"), Some("Web")));
    }

    #[test]
    fn the_organizations_emoji() {
        let v = json!({ "categories": [{ "emoticons": [
            { "id": "team-party;0-wus-d1-abc123", "shortcuts": ["team-party"] },
            { "id": "team-party;0-wus-d1-abc123" },
            { "id": "retired;0-wus-d1-def", "isDeleted": true },
            { "id": "like" },
            { "id": "bad;../path" },
        ] }] });
        assert_eq!(parse_custom_emoji(&v), vec![("team-party;0-wus-d1-abc123".to_string(), "team-party".to_string())]);
    }

    #[test]
    fn presence_by_push() {
        let body = json!({ "presence": [
            { "mri": "8:orgid:ana", "etag": "1", "presence": { "availability": "Busy", "activity": "InACall", "note": { "message": "<p>away</p>" }, "calendarData": { "isOutOfOffice": true } } },
            { "etag": "2" },
        ] });
        let p = presence_push(&body).unwrap();
        assert_eq!(p.len(), 1);
        let ana = &p["8:orgid:ana"];
        assert_eq!((ana.availability.as_str(), ana.activity.as_str()), ("Busy", "InACall"));
        assert_eq!(ana.note.as_deref(), Some("away"));
        assert!(ana.out_of_office);
        // a chat event is not presence
        assert!(presence_push(&json!({ "resourceType": "NewMessage" })).is_none());
        let sub = subscription_body("https://pub.example/x/", &["8:orgid:ana".into()]);
        assert_eq!(sub["trouterUri"], "https://pub.example/x/TeamsUnifiedPresenceService");
        assert_eq!(sub["subscriptionsToAdd"], json!([{ "mri": "8:orgid:ana" }]));
        assert_eq!(sub["shouldPurgePreviousSubscriptions"], false);
    }

    #[test]
    fn status_bodies_as_teams_web_sends_them() {
        assert_eq!(status_body("Busy", None), json!({ "availability": "Busy" }));
        assert_eq!(
            status_body("Offline", Some("2026-12-14T18:00:00.000Z")),
            json!({ "availability": "Offline", "activity": "OffWork", "desiredExpirationTime": "2026-12-14T18:00:00.000Z" })
        );
        assert_eq!(note_body("", None), json!({ "message": "" }));
        assert_eq!(note_body("em reunião", Some("2026-12-15T00:00:00.000Z")), json!({ "message": "em reunião", "expiry": "2026-12-15T00:00:00.000Z" }));
    }

    #[test]
    fn folder_actions_as_teams_web_sends_them() {
        let order = vec!["48:notes".to_string(), "19:a@thread.v2".to_string()];
        let got: Vec<Value> = [
            FolderAction::Add { folder: "f1", item: "48:notes" },
            FolderAction::Remove { folder: "f2", item: "48:notes" },
            FolderAction::Reorder { folder: "f1", items: &order },
        ]
        .iter()
        .map(FolderAction::json)
        .collect();
        assert_eq!(
            got,
            vec![
                json!({ "action": "AddItem", "folderId": "f1", "itemId": "48:notes" }),
                json!({ "action": "RemoveItem", "folderId": "f2", "itemId": "48:notes" }),
                json!({ "action": "ReorderItems", "folderId": "f1", "newItemsOrder": ["48:notes", "19:a@thread.v2"] }),
            ]
        );
    }

    #[test]
    fn folders_in_user_order() {
        let v = json!({
            "conversationFolderOrder": ["b", "a"],
            "conversationFolders": [
                {"id": "a", "name": "RecentChats", "folderType": "RecentChats", "sortType": "UnreadOnly", "conversationFolderItems": [], "isExpanded": false},
                {"id": "b", "name": "VIPs", "folderType": "Favorites", "sortType": "UserDefinedCustomOrder",
                 "conversationFolderItems": [{"conversationId": "48:notes"}, {"conversationId": "19:x"}], "isExpanded": true},
                {"id": "c", "name": "Old", "folderType": "UserCreated", "isDeleted": true, "conversationFolderItems": []}
            ]
        });
        let f = parse_folders(&v);
        assert_eq!(f.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), ["VIPs", "RecentChats"]);
        assert_eq!(f[0].kind, FolderKind::Favorites);
        assert_eq!(f[0].sort, FolderSort::Custom);
        assert_eq!(f[0].items, ["48:notes", "19:x"]);
        assert_eq!(f[1].sort, FolderSort::MostRecent);
        assert!(f[1].unread_only && !f[0].unread_only);
    }

    #[test]
    fn a_view_counts_more_than_the_old_unread_sort() {
        let v = json!({ "conversationFolders": [
            {"id": "a", "folderType": "RecentChats", "sortType": "UnreadOnly", "viewType": "All"},
            {"id": "b", "folderType": "UserCreated", "sortType": "MostRecent", "viewType": "UnreadOnly"},
        ]});
        assert_eq!(parse_folders(&v).iter().map(|f| f.unread_only).collect::<Vec<_>>(), [false, true]);
    }

    #[test]
    fn a_section_change_says_only_what_changes() {
        let keys = |c: FolderChange| {
            let mut v = c.json(&json!(42));
            assert_eq!(v["folderHierarchyVersion"], 42);
            let v = v.as_object_mut().unwrap();
            v.retain(|k, _| !k.starts_with("supports") && k != "folderHierarchyVersion");
            json!(v)
        };
        assert_eq!(keys(FolderChange { name: Some(" Projects ".into()), ..Default::default() }), json!({"folderName": "Projects"}));
        assert_eq!(keys(FolderChange { sort: Some(FolderSort::Custom), ..Default::default() }), json!({"sortType": "UserDefinedCustomOrder"}));
        assert_eq!(keys(FolderChange { unread_only: Some(true), ..Default::default() }), json!({"viewType": "UnreadOnly"}));
        assert_eq!(keys(FolderChange { unread_only: Some(false), ..Default::default() }), json!({"viewType": "All"}));
    }

    #[test]
    fn a_refused_section_name_says_why() {
        assert_eq!(folder_refusal(r#"{"error":{"errorCode":"InvalidFolderName"}}"#).as_deref(), Some("Teams won't take that name"));
        assert_eq!(folder_refusal("<html>"), None);
    }
}
