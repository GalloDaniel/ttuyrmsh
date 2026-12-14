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
    /// conversation ids, in the user's order
    pub items: Vec<String>,
    pub expanded: bool,
}

/// The user's chat list sections, in their order.
pub async fn folders(http: &Client, session: &mut Session) -> Result<Vec<Folder>> {
    let token = session.token_for(http, CSA_RESOURCE).await?;
    let url = format!(
        "https://teams.microsoft.com/api/csa/{}/api/v1/teams/users/me/conversationFolders?supportsAdditionalSystemGeneratedFolders=true&supportsSliceItems=true",
        session.api_region()
    );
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

/// Changes the sections: moving a chat is an `Add` to the new one and a
/// `Remove` from the old one, in one call. The service wants the folders'
/// current `folderHierarchyVersion`, so they are read first.
pub async fn change_folders(http: &Client, session: &mut Session, actions: &[FolderAction<'_>]) -> Result<()> {
    let token = session.token_for(http, CSA_RESOURCE).await?;
    let url = format!(
        "https://teams.microsoft.com/api/csa/{}/api/v1/teams/users/me/conversationFolders?supportsAdditionalSystemGeneratedFolders=true&supportsSliceItems=true",
        session.api_region()
    );
    let version = get(http, &url, &token).await?["folderHierarchyVersion"].clone();
    let body = json!({
        "folderHierarchyVersion": version,
        "supportsAdditionalSystemGeneratedFolders": true,
        "supportsSliceItems": true,
        "actions": actions.iter().map(FolderAction::json).collect::<Vec<_>>(),
    });
    let resp = http.post(&url).bearer_auth(&token).json(&body).send().await?;
    let status = resp.status();
    if !status.is_success() {
        bail!("sections: HTTP {status}: {}", resp.text().await.unwrap_or_default());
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
    Ok(v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            let p = &e["presence"];
            let mri = e["mri"].as_str()?.to_string();
            let s = |k: &str| p[k].as_str().unwrap_or("").to_string();
            Some((
                mri,
                Presence {
                    availability: s("availability"),
                    activity: s("activity"),
                    note: p["note"]["message"]
                        .as_str()
                        .map(crate::html::to_plain)
                        .filter(|n| !n.trim().is_empty()),
                    out_of_office: p["calendarData"]["isOutOfOffice"].as_bool().unwrap_or(false),
                },
            ))
        })
        .collect())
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
    }
}
