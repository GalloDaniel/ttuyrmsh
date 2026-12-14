//! The chips on top of the chat list, as Teams has them: unread, chats
//! (1:1 and group), meeting chats. One at a time; the list goes flat.

use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ChatFilter {
    /// "Não lido"
    Unread,
    /// "Chats": 1:1 and group chats
    Chats,
    /// "Chats de reunião"
    Meetings,
}

impl ChatFilter {
    const ALL: [ChatFilter; 3] = [ChatFilter::Unread, ChatFilter::Chats, ChatFilter::Meetings];

    fn label(self) -> &'static str {
        match self {
            ChatFilter::Unread => "Unread",
            ChatFilter::Chats => "Chats",
            ChatFilter::Meetings => "Meetings",
        }
    }
}

impl App {
    /// Whether the chip on lets chat `c` through.
    pub(super) fn chat_filter_keeps(&self, c: &Conversation) -> bool {
        match self.chat_filter {
            None => true,
            Some(ChatFilter::Unread) => self.unread.contains(&c.id) || self.mentioned.contains(&c.id),
            Some(ChatFilter::Chats) => matches!(c.kind(), ConversationKind::OneOnOne | ConversationKind::Group),
            Some(ChatFilter::Meetings) => c.kind() == ConversationKind::Meeting,
        }
    }

    /// Turns `f` on (off when it already is), keeping the selected chat.
    pub(super) fn set_chat_filter(&mut self, f: Option<ChatFilter>) {
        let selected = self.selected_id();
        self.chat_filter = if self.chat_filter == f { None } else { f };
        self.list_state.select(Some(0));
        self.select_id(selected.as_deref());
    }

    /// `f`: the next chip, then none.
    pub(super) fn cycle_chat_filter(&mut self) {
        let next = match self.chat_filter {
            None => Some(ChatFilter::Unread),
            Some(ChatFilter::Unread) => Some(ChatFilter::Chats),
            Some(ChatFilter::Chats) => Some(ChatFilter::Meetings),
            Some(ChatFilter::Meetings) => None,
        };
        let selected = self.selected_id();
        self.chat_filter = next;
        self.list_state.select(Some(0));
        self.select_id(selected.as_deref());
    }

    /// The chips row at `area`.
    pub(super) fn draw_chat_chips(&mut self, f: &mut Frame, area: Rect) {
        self.chat_chips.clear();
        let mut spans = vec![Span::raw(" ")];
        let mut x = area.x + 1;
        for c in ChatFilter::ALL {
            let on = self.chat_filter == Some(c);
            let label = format!(" {} ", c.label());
            let st = if on {
                Style::new().bg(Color::Rgb(70, 76, 98)).fg(Color::White).add_modifier(Modifier::BOLD)
            } else {
                Style::new().bg(Color::Rgb(40, 43, 52)).fg(Color::Rgb(200, 200, 200))
            };
            let w = width_of(&label) as u16;
            self.chat_chips.push((x, x + w, c));
            x += w + 1;
            spans.push(Span::styled(label, st));
            spans.push(Span::raw(" "));
        }
        f.render_widget(Paragraph::new(Line::from(spans)), area);
    }

    /// A click on the chips row: true when it was there.
    pub(super) fn click_chat_chips(&mut self, x: u16, y: u16) -> bool {
        if y != self.list_area.y + 1 {
            return false;
        }
        if let Some(&(_, _, c)) = self.chat_chips.iter().find(|(x0, x1, _)| (*x0..*x1).contains(&x)) {
            self.set_chat_filter(Some(c));
        }
        true
    }
}
