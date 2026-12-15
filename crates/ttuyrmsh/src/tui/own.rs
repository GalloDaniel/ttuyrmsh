//! Our own layer on top of Teams, only on this computer: nicknames for
//! people and chats, and tags on them (a filter, `/#tag`, and a mention
//! group, `@#tag`). Kept in the cache's `own` table, never sent.

use super::*;

#[derive(Default)]
pub(super) struct Own {
    /// tags by person (MRI) or chat (id)
    pub(super) tags: HashMap<String, Vec<String>>,
}

/// "#billing, backend" as tags: lower case, no '#', no repeats.
pub(super) fn parse_tags(s: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for t in s.split(|c: char| c == ',' || c.is_whitespace()) {
        let t = t.trim().trim_start_matches('#').to_lowercase();
        if !t.is_empty() && !out.contains(&t) {
            out.push(t);
        }
    }
    out
}

impl App {
    /// Nicknames and tags from the cache.
    pub(super) fn load_own(&mut self) {
        let Some(cache) = self.backend.cache.clone() else { return };
        self.names.set_nicks(cache.own("nick").unwrap_or_default().into_iter().collect());
        let mut tags: HashMap<String, Vec<String>> = HashMap::new();
        for (k, t) in cache.own("tag").unwrap_or_default() {
            tags.entry(k).or_default().push(t);
        }
        self.own.tags = tags;
    }

    /// Whom a nickname or tags of chat `conv` are about: the other person
    /// of a 1:1, else the chat.
    pub(super) fn own_key(&self, conv: &str) -> String {
        self.conv(conv)
            .filter(|c| c.kind() == ConversationKind::OneOnOne)
            .and_then(|c| c.other_member(&self.me))
            .unwrap_or_else(|| conv.to_string())
    }

    pub(super) fn set_nick(&mut self, key: &str, nick: &str) {
        let Some(cache) = self.backend.cache.clone() else { return };
        let nick = nick.trim();
        if let Err(e) = cache.set_own("nick", key, &[nick.to_string()]) {
            self.status = format!("nickname: {e:#}");
            return;
        }
        self.load_own();
        self.status = if nick.is_empty() { "nickname removed".into() } else { format!("you call them {nick} (only here)") };
    }

    pub(super) fn set_tags(&mut self, key: &str, tags: &str) {
        let Some(cache) = self.backend.cache.clone() else { return };
        let tags = parse_tags(tags);
        if let Err(e) = cache.set_own("tag", key, &tags) {
            self.status = format!("tags: {e:#}");
            return;
        }
        self.load_own();
        self.status = if tags.is_empty() { "no tags".into() } else { format!("tagged {} (only here)", tags.iter().map(|t| format!("#{t}")).collect::<Vec<_>>().join(" ")) };
    }

    pub(super) fn tags_of(&self, key: &str) -> &[String] {
        self.own.tags.get(key).map_or(&[], Vec::as_slice)
    }

    /// The people (MRIs) tagged `tag`.
    pub(super) fn tagged_people(&self, tag: &str) -> Vec<String> {
        self.own.tags.iter().filter(|(k, t)| k.starts_with("8:") && t.iter().any(|x| x == tag)).map(|(k, _)| k.clone()).collect()
    }

    /// The people tagged `tag` in the open chat, by name (their own): who
    /// is not in it is left out.
    pub(super) fn tagged_here(&self, tag: &str) -> Vec<(String, String)> {
        let open = self.open.as_deref().unwrap_or("");
        let mut members: Vec<String> = self.info.get(open).map(|i| i.thread.members.clone()).unwrap_or_default();
        members.extend(self.conv(open).and_then(|c| c.other_member(&self.me)));
        let mut out: Vec<(String, String)> = self
            .tagged_people(tag)
            .into_iter()
            .filter(|m| *m != self.me && members.contains(m))
            .filter_map(|m| self.names.real(&m).map(|n| (m.clone(), n.to_string())))
            .collect();
        out.sort_by_key(|(_, n)| fold(n));
        out
    }

    /// `@#` suggestions: each tag that starts so, with how many it reaches
    /// here (a tag with no one here is not offered).
    pub(super) fn tag_mentions(&self, start: &str) -> Vec<html::Mention> {
        self.all_tags()
            .into_iter()
            .filter(|t| t.starts_with(start))
            .filter_map(|t| {
                let n = self.tagged_here(&t).len();
                (n > 0).then(|| html::Mention { name: format!("#{t} · {n} here"), mri: format!("#{t}"), contact: false })
            })
            .take(6)
            .collect()
    }

    /// `/#tag`: the chat is tagged, or it is a 1:1 with someone tagged.
    pub(super) fn chat_has_tag(&self, c: &Conversation, tag: &str) -> bool {
        let has = |k: &str| self.tags_of(k).iter().any(|t| t.starts_with(tag));
        has(&c.id) || (c.kind() == ConversationKind::OneOnOne && c.other_member(&self.me).is_some_and(|m| has(&m)))
    }

    /// The list filter: the title you see, Teams' own, or `#tag`.
    pub(super) fn filter_keeps(&self, c: &Conversation, f: &str) -> bool {
        if f.is_empty() {
            return true;
        }
        if let Some(tag) = f.strip_prefix('#') {
            return self.chat_has_tag(c, tag);
        }
        let f = fold(f);
        fold(&self.title(c)).contains(&f) || fold(&c.real_title(&self.me, &self.names)).contains(&f)
    }

    /// A meeting's tags: its chat's (the whole series shares it), and those
    /// of the tagged people who organize or attend it.
    pub(super) fn event_tags(&self, e: &ttuyrmsh_core::calendar::Event) -> Vec<String> {
        let mut out: Vec<String> = e.chat.as_deref().map(|c| self.tags_of(c).to_vec()).unwrap_or_default();
        if self.own.tags.is_empty() {
            return out;
        }
        let names: HashSet<String> = e.people.iter().chain(std::iter::once(&e.organizer)).map(|n| fold(n)).collect();
        for (k, tags) in &self.own.tags {
            if k.starts_with("8:") && self.names.real(k).is_some_and(|n| names.contains(&fold(n))) {
                out.extend(tags.iter().cloned());
            }
        }
        out.sort();
        out.dedup();
        out
    }

    /// Every tag in use, for `@#` and the hints.
    pub(super) fn all_tags(&self) -> Vec<String> {
        let mut v: Vec<String> = self.own.tags.values().flatten().cloned().collect();
        v.sort();
        v.dedup();
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tags_as_typed() {
        assert_eq!(parse_tags("#Billing, backend  #billing,,"), ["billing", "backend"]);
        assert!(parse_tags(" , ").is_empty());
    }
}
