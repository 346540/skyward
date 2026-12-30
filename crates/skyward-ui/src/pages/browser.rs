use super::*;
use crate::app::{BrowserAction as Do, WEB_LINK_ROWS, WEB_TEXT_CHARS};
use skyward_net::web::{Opened, CLOUD_GENSHIN};
use texts::browser as words;

// Remote titles, URLs and errors must not allocate an arbitrarily tall
// canvas. Only their labels are shortened; requests keep the full URL.
fn excerpt(text: &str, limit: usize) -> String {
    let mut chars = text.chars();
    let mut label: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() {
        label.push('…');
    }
    label
}

// Measure without a pixel allocation, then draw the selected page.
// Long web text and link lists are paged independently.
fn measured(cx: &Ctx, title: &str, draw: impl Fn(&mut Canvas) -> (Vec<Hit>, f32)) -> Frame {
    let t = cx.t;
    let mut measure = Canvas::band(t.m.w, t.m.h, 0..0, 0..0, t.pal.bg);
    let (_, bottom) = draw(&mut measure);
    let mut c = sheet(cx, fitted(t, bottom), t.pal.bg);
    let (out, _) = draw(&mut c);
    Frame::new(t, c, out, title.to_owned(), t.m.content_top)
}

fn row(cx: &Ctx, c: &mut Canvas, y: f32, label: &str, action: Action, out: &mut Vec<Hit>) -> f32 {
    let list = widgets::list(c, cx.t, cx.f, y, &[Row::new(label)]);
    out.extend(hits(&list.rows, &[action]));
    list.bottom
}

pub(super) fn render(cx: &Ctx) -> Frame {
    let (t, f, s, l) = (cx.t, cx.f, cx.state, cx.state.lang);
    let b = &s.browser;
    measured(cx, l.pick(words::TITLE), |c| {
        let mut out = Vec::new();
        let mut y = t.m.content_top;
        let address = excerpt(b.url().unwrap_or_else(|| l.pick(words::ADDRESS)), 180);
        let list = widgets::list(c, t, f, y, &[Row::new(l.pick(words::ADDRESS)).subtitle(&address).icon(BLUE, Icon::Globe)]);
        if !b.busy() {
            out.extend(hits(&list.rows, &[Action::Open(Screen::BrowserAddress)]));
        }
        y = list.bottom;
        if b.busy() {
            let heading = if b.downloading { words::DOWNLOADING } else { words::LOADING };
            let detail = match b.total {
                Some(total) => format!("{} / {}", fmt::bytes(b.done), fmt::bytes(total)),
                None if b.downloading => fmt::bytes(b.done),
                None => excerpt(&b.address, 180),
            };
            let fraction = b.total.filter(|n| *n > 0).map(|n| b.done as f32 / n as f32);
            y = widgets::progress_card(c, t, f, y + t.m.card_gap, l.pick(heading), &detail, fraction);
            let stop = if b.stopping { words::STOPPING } else { words::STOP };
            y = row(cx, c, y + t.m.card_gap, l.pick(stop), Action::Browser(Do::Stop), &mut out);
            return (out, y);
        }
        if let Some(why) = &b.error {
            y = widgets::paragraph(c, t, f, y, &format!("{}\n\n{}", l.pick(words::FAILED), excerpt(why, 400)));
        }
        if let Some(path) = &b.saved {
            y = widgets::paragraph(c, t, f, y, &format!("{}\n\n{path}", l.pick(words::SAVED)));
        }
        let mut nav = Vec::new();
        let mut actions = Vec::new();
        if !b.history.is_empty() {
            nav.push(Row::new(l.pick(words::PREVIOUS)));
            actions.push(Action::Browser(Do::Previous));
        }
        if b.showing.is_some() {
            nav.push(Row::new(l.pick(words::RELOAD)));
            actions.push(Action::Browser(Do::Reload));
            nav.push(Row::new(l.pick(words::DOWNLOAD)));
            actions.push(Action::Browser(Do::Download));
        }
        if !nav.is_empty() {
            let list = widgets::list(c, t, f, y + t.m.card_gap, &nav);
            out.extend(hits(&list.rows, &actions));
            y = list.bottom;
        }
        match &b.showing {
            Some(Opened::Page(page)) => {
                y = widgets::section(c, t, f, y, &excerpt(&page.title, 120));
                if !page.links.is_empty() {
                    let label = format!("{} ({})", l.pick(words::LINKS), page.links.len());
                    y = row(cx, c, y, &label, Action::Open(Screen::BrowserLinks), &mut out);
                }
                let text: String = page.text.chars().skip(b.text_page * WEB_TEXT_CHARS).take(WEB_TEXT_CHARS).collect();
                let text = if text.is_empty() { l.pick(words::EMPTY_TEXT) } else { text.as_str() };
                y = widgets::paragraph(c, t, f, y, text);
                let last = page.text.chars().count().saturating_sub(1) / WEB_TEXT_CHARS;
                if b.text_page > 0 {
                    y = row(cx, c, y + t.m.card_gap, l.pick(words::PREVIOUS_TEXT), Action::Browser(Do::TextPage(false)), &mut out);
                }
                if b.text_page < last {
                    y = row(cx, c, y + t.m.card_gap, l.pick(words::NEXT_TEXT), Action::Browser(Do::TextPage(true)), &mut out);
                }
            }
            Some(Opened::File(file)) => {
                y = widgets::section(c, t, f, y, l.pick(words::FILE));
                let size = file.length.map(fmt::bytes).unwrap_or_else(|| l.pick(words::UNKNOWN_SIZE).into());
                y = widgets::info_card(c, t, f, y, &[(l.pick(words::FILE), file.name.clone()), (l.pick(texts::common::SIZE), size), ("Content-Type", excerpt(&file.content_type, 80))]);
            }
            None => y = widgets::paragraph(c, t, f, y, l.pick(words::INTRO)),
        }
        y = widgets::footnote(c, t, f, y, l.pick(words::LIMITS));
        y = widgets::footnote(c, t, f, y, l.pick(words::DOWNLOAD_NOTE));
        y = row(cx, c, y + t.m.card_gap, l.pick(words::DOWNLOADS), Action::Browser(Do::Downloads), &mut out);
        y = row(cx, c, y + t.m.card_gap, l.pick(words::CLOUD_PLAN), Action::Open(Screen::BrowserCloud), &mut out);
        (out, y)
    })
}

pub(super) fn address(cx: &Ctx) -> Frame {
    let (t, f, s, l) = (cx.t, cx.f, cx.state, cx.state.lang);
    let mut c = page(cx);
    let top = t.m.content_top;
    let field = widgets::text_field(&mut c, t, f, top, &s.browser.address, false);
    let mut out = vec![Hit { rect: field.text.rect, action: Action::Caret }];
    widgets::footnote(&mut c, t, f, field.bottom, l.pick(words::ADDRESS_NOTE));
    keyboard_hits(&mut c, t, f, s, l.pick(words::GO), &mut out);
    Frame { caret: Some(field.caret), fields: vec![(Action::Caret, field.text)], ..Frame::new(t, c, out, l.pick(words::ADDRESS), top) }
}

pub(super) fn links(cx: &Ctx) -> Frame {
    let (t, f, l) = (cx.t, cx.f, cx.state.lang);
    let b = &cx.state.browser;
    measured(cx, l.pick(words::LINKS), |c| {
        let mut out = Vec::new();
        let mut y = t.m.content_top;
        let Some(Opened::Page(page)) = &b.showing else { return (out, y) };
        let first = b.link_page * WEB_LINK_ROWS;
        let shown: Vec<_> = page.links.iter().skip(first).take(WEB_LINK_ROWS).collect();
        let labels: Vec<_> = shown.iter().map(|link| (excerpt(&link.text, 120), excerpt(&link.url, 180))).collect();
        let rows: Vec<_> = labels.iter().map(|(title, url)| Row::new(title).subtitle(url)).collect();
        let actions: Vec<_> = (first..first + shown.len()).map(|k| Action::Browser(Do::Link(k))).collect();
        let list = widgets::list(c, t, f, y, &rows);
        out.extend(hits(&list.rows, &actions));
        y = list.bottom;
        if first > 0 {
            y = row(cx, c, y + t.m.card_gap, l.pick(words::PREVIOUS_TEXT), Action::Browser(Do::LinkPage(false)), &mut out);
        }
        if first + shown.len() < page.links.len() {
            y = row(cx, c, y + t.m.card_gap, l.pick(words::NEXT_TEXT), Action::Browser(Do::LinkPage(true)), &mut out);
        }
        (out, y)
    })
}

pub(super) fn cloud(cx: &Ctx) -> Frame {
    let (t, f, l) = (cx.t, cx.f, cx.state.lang);
    measured(cx, l.pick(words::CLOUD_PLAN), |c| {
        let mut out = Vec::new();
        let mut y = widgets::paragraph(c, t, f, t.m.content_top, l.pick(words::CLOUD_NOTE));
        y = widgets::paragraph(c, t, f, y, CLOUD_GENSHIN);
        y = row(cx, c, y + t.m.card_gap, l.pick(words::CLOUD_TEXT), Action::Browser(Do::CloudText), &mut out);
        (out, y)
    })
}
