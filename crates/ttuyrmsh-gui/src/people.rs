//! People: finding someone for a new chat or group, presence, the profile
//! card, a group's members (rename, add, remove, leave), and your status,
//! as the TUI's people panel and status menu.

use std::collections::HashMap;

use serde::Serialize;
use tauri::{AppHandle, Manager};
use ttuyrmsh_core::profiles;
use ttuyrmsh_core::teams;

use crate::live::{client_of, err, live, resolve};
use crate::App;

#[derive(Serialize)]
pub struct Person {
    mri: String,
    name: String,
    /// their address or job, to tell people with one name apart
    detail: String,
    /// for invitations
    email: Option<String>,
}

/// People whose name matches: the ones known here first, then the
/// organization's (Teams' "new chat" search). Not you.
#[tauri::command]
pub async fn people_search(h: AppHandle, q: String) -> Result<Vec<Person>, String> {
    let app = h.state::<App>();
    let fold = |s: &str| s.to_lowercase();
    let want = fold(q.trim());
    if want.is_empty() {
        return Ok(Vec::new());
    }
    let mut out: Vec<Person> = {
        let names = app.names.read().map_err(|_| "names")?;
        let mut known: Vec<Person> = names
            .iter()
            .filter(|(m, n)| *m != app.me && m.starts_with("8:") && fold(n).contains(&want))
            .map(|(m, n)| Person { mri: m.to_string(), name: n.to_string(), detail: String::new(), email: None })
            .collect();
        known.sort_by(|a, b| a.name.cmp(&b.name));
        known.truncate(8);
        known
    };
    if let Ok(b) = live(&app) {
        let s = b.session.lock().await.clone();
        if let Ok(found) = profiles::search(&b.http, &s, q.trim()).await {
            for p in found {
                if p.mri == app.me {
                    continue;
                }
                let name = p.display_name.clone().unwrap_or_else(|| p.email.clone().unwrap_or_default());
                if let Ok(mut n) = app.names.write() {
                    if n.get(&p.mri).is_none() && !name.is_empty() {
                        n.insert(p.mri.clone(), name.clone());
                    }
                }
                let detail = [p.job_title.clone(), p.email.clone()].into_iter().flatten().find(|d| !d.is_empty()).unwrap_or_default();
                let email = p.email.clone().filter(|e| e.contains('@'));
                // known here, but the organization knows the address
                if let Some(known) = out.iter_mut().find(|o| o.mri == p.mri) {
                    known.email = email;
                    continue;
                }
                out.push(Person { mri: p.mri, name, detail, email });
                if out.len() >= 16 {
                    break;
                }
            }
        }
    }
    Ok(out)
}

#[derive(Serialize, Default, Clone)]
pub struct PresenceRow {
    /// Available, Busy, DoNotDisturb, Away, BeRightBack, Offline…
    availability: String,
    activity: String,
    note: Option<String>,
    out_of_office: bool,
}

/// Presence of these people (and yours, when asked for).
#[tauri::command]
pub async fn presence(h: AppHandle, mris: Vec<String>) -> Result<HashMap<String, PresenceRow>, String> {
    let app = h.state::<App>();
    let b = live(&app)?;
    let mut s = b.session.lock().await;
    let found = teams::presence(&b.http, &mut s, &mris).await.map_err(err)?;
    drop(s);
    // changes come by push from now on
    b.follow_presence(&mris);
    Ok(found.into_iter().map(|(m, p)| (m, p.into())).collect())
}

impl From<teams::Presence> for PresenceRow {
    fn from(p: teams::Presence) -> Self {
        PresenceRow { availability: p.availability, activity: p.activity, note: p.note, out_of_office: p.out_of_office }
    }
}

#[derive(Serialize)]
pub struct Card {
    mri: String,
    name: String,
    email: Option<String>,
    job: Option<String>,
    department: Option<String>,
    company: Option<String>,
    guest: bool,
    presence: Option<PresenceRow>,
}

/// Someone's profile card: name, job, address, presence and status message.
#[tauri::command]
pub async fn profile(h: AppHandle, mri: String) -> Result<Card, String> {
    let app = h.state::<App>();
    let b = live(&app)?;
    let s = crate::live::fresh_session(&b).await?;
    let p = profiles::fetch_short_profiles(&b.http, &s, std::slice::from_ref(&mri)).await.map_err(err)?.into_iter().next();
    let presence = {
        let mut s = b.session.lock().await;
        teams::presence(&b.http, &mut s, std::slice::from_ref(&mri)).await.ok().and_then(|mut m| m.remove(&mri))
    };
    let name = app
        .names
        .read()
        .ok()
        .and_then(|n| n.get(&mri).map(str::to_string))
        .or_else(|| p.as_ref().and_then(|p| p.display_name.clone()))
        .unwrap_or_else(|| "Someone".into());
    let nonempty = |s: Option<String>| s.filter(|s| !s.trim().is_empty());
    Ok(Card {
        email: nonempty(p.as_ref().and_then(|p| p.email.clone())),
        job: nonempty(p.as_ref().and_then(|p| p.job_title.clone())),
        department: nonempty(p.as_ref().and_then(|p| p.department.clone())),
        company: nonempty(p.as_ref().and_then(|p| p.company_name.clone())),
        guest: p.as_ref().and_then(|p| p.user_type.as_deref()) == Some("Guest"),
        presence: presence.map(|p| PresenceRow { availability: p.availability, activity: p.activity, note: p.note, out_of_office: p.out_of_office }),
        mri,
        name,
    })
}

/// A new group with these people (you too), named when `topic` is given:
/// its id. Made by the page on its first message, as Teams.
#[tauri::command]
pub async fn create_group(h: AppHandle, members: Vec<String>, topic: Option<String>) -> Result<String, String> {
    let (b, c) = client_of(&h).await?;
    let id = c.create_group(&members, topic.as_deref().filter(|t| !t.trim().is_empty())).await.map_err(err)?;
    let app = h.state::<App>();
    resolve(&app, &b, members).await;
    b.wake.notify_one();
    Ok(id)
}

/// Renames a group ("" goes back to the members' names).
#[tauri::command]
pub async fn rename(h: AppHandle, conv: String, topic: String) -> Result<(), String> {
    let (b, c) = client_of(&h).await?;
    c.rename(&conv, topic.trim()).await.map_err(err)?;
    b.wake.notify_one();
    Ok(())
}

#[tauri::command]
pub async fn add_member(h: AppHandle, conv: String, mri: String) -> Result<(), String> {
    let (_, c) = client_of(&h).await?;
    c.add_member(&conv, &mri).await.map_err(err)
}

#[tauri::command]
pub async fn remove_member(h: AppHandle, conv: String, mri: String) -> Result<(), String> {
    let (_, c) = client_of(&h).await?;
    c.remove_member(&conv, &mri).await.map_err(err)
}

/// Leaves a group: you stop getting its messages.
#[tauri::command]
pub async fn leave(h: AppHandle, conv: String) -> Result<(), String> {
    let (_, c) = client_of(&h).await?;
    let app = h.state::<App>();
    c.remove_member(&conv, &app.me).await.map_err(err)
}

/// Your status (`None`: reset, back to what your activity says).
#[tauri::command]
pub async fn set_status(h: AppHandle, availability: Option<String>) -> Result<(), String> {
    let app = h.state::<App>();
    let b = live(&app)?;
    let mut s = b.session.lock().await;
    teams::set_status(&b.http, &mut s, availability.as_deref(), None).await.map_err(err)
}

/// Your status message ("" clears it).
#[tauri::command]
pub async fn set_note(h: AppHandle, note: String) -> Result<(), String> {
    let app = h.state::<App>();
    let b = live(&app)?;
    let mut s = b.session.lock().await;
    teams::set_status_message(&b.http, &mut s, note.trim(), None).await.map_err(err)
}

/// (label, availability) of the statuses you can set, as Teams offers them.
#[tauri::command]
pub fn statuses() -> Vec<(&'static str, &'static str)> {
    teams::STATUSES.to_vec()
}
