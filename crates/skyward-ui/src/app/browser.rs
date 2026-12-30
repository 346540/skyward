//! Small, read-only web pages and downloads. A full JavaScript and media
//! engine is a separate integration; this page never claims to run one.

use super::*;
use skyward_net::web::{self, Opened};

pub const WEB_DOWNLOADS: &str = "/data/media/0/Download/Skyward";
pub const WEB_TEXT_CHARS: usize = 900;
pub const WEB_LINK_ROWS: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BrowserAction {
    Go,
    Link(usize),
    Previous,
    Reload,
    Download,
    Stop,
    Downloads,
    TextPage(bool),
    LinkPage(bool),
    CloudText,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Browser {
    pub address: Line,
    pub showing: Option<Opened>,
    pub loading: bool,
    pub downloading: bool,
    pub stopping: bool,
    pub done: u64,
    pub total: Option<u64>,
    pub saved: Option<String>,
    pub error: Option<String>,
    pub text_page: usize,
    pub link_page: usize,
    pub history: Vec<String>,
    previous: Option<String>,
    returning: bool,
}

impl Browser {
    pub fn busy(&self) -> bool {
        self.loading || self.downloading
    }

    pub fn url(&self) -> Option<&str> {
        self.showing.as_ref().map(|page| match page {
            Opened::Page(page) => page.url.as_str(),
            Opened::File(file) => file.url.as_str(),
        })
    }
}

impl App {
    pub fn browser_wait(&mut self, now: u64) {
        self.say(self.state.lang.pick(texts::toast::back::WAIT_OR_STOP), now);
    }

    fn browse_to(&mut self, input: &str, remember: bool, now: u64) -> Vec<Effect> {
        if self.state.browser.busy() {
            return Vec::new();
        }
        let url = match web::address(input) {
            Ok(url) => url,
            Err(why) => {
                self.state.browser.error = Some(format!("{why:#}"));
                self.say(self.state.lang.pick(texts::browser::INVALID_ADDRESS), now);
                self.refresh();
                return Vec::new();
            }
        };
        self.state.browser.address = url.as_str().into();
        if !self.state.online() {
            self.open(Screen::Wlan);
            return self.arrive_at(Screen::Wlan);
        }
        // An address, a link list or the cloud-game note is above Browser.
        // It goes away before a request starts; Back can then stop at Browser.
        let mut fx = if self.screen() != Screen::Browser { self.back(now) } else { Vec::new() };
        if self.screen() != Screen::Browser {
            self.open(Screen::Browser);
            fx.extend(self.arrive_at(Screen::Browser));
        }
        let previous = self.state.browser.url().filter(|old| *old != url && remember).map(str::to_owned);
        let b = &mut self.state.browser;
        b.previous = previous;
        b.returning = false;
        b.loading = true;
        b.stopping = false;
        b.done = 0;
        b.total = None;
        b.error = None;
        b.saved = None;
        self.refresh();
        fx.push(Effect::Browse(url));
        fx
    }

    pub(super) fn browser_action(&mut self, action: BrowserAction, now: u64) -> Vec<Effect> {
        let b = &self.state.browser;
        if b.busy() && action != BrowserAction::Stop {
            return Vec::new();
        }
        match action {
            BrowserAction::Go => {
                let url = b.address.to_string();
                return self.browse_to(&url, true, now);
            }
            BrowserAction::Link(k) => {
                let Some(Opened::Page(page)) = &b.showing else { return Vec::new() };
                let Some(link) = page.links.get(k) else { return Vec::new() };
                let url = link.url.clone();
                return self.browse_to(&url, true, now);
            }
            BrowserAction::CloudText => return self.browse_to(web::CLOUD_GENSHIN, true, now),
            BrowserAction::Previous => {
                // Keep the entry until the previous page actually opens.
                let Some(url) = b.history.last().cloned() else { return Vec::new() };
                let fx = self.browse_to(&url, false, now);
                if self.state.browser.loading {
                    self.state.browser.returning = true;
                }
                return fx;
            }
            BrowserAction::Reload => {
                let Some(url) = b.url().map(str::to_owned) else { return Vec::new() };
                return self.browse_to(&url, false, now);
            }
            BrowserAction::Download => {
                let Some(url) = b.url().map(str::to_owned) else { return Vec::new() };
                if !self.state.data.storage_open() {
                    self.open(Screen::Decrypt);
                    return self.arrive_at(Screen::Decrypt);
                }
                if !self.state.online() {
                    self.open(Screen::Wlan);
                    return self.arrive_at(Screen::Wlan);
                }
                let b = &mut self.state.browser;
                b.downloading = true;
                b.stopping = false;
                b.done = 0;
                b.total = None;
                b.saved = None;
                b.error = None;
                self.refresh();
                return vec![Effect::DownloadWeb(url)];
            }
            BrowserAction::Stop if b.busy() && !b.stopping => {
                self.state.browser.stopping = true;
                self.refresh();
                return vec![Effect::StopWeb];
            }
            BrowserAction::Downloads => {
                if !self.state.data.storage_open() {
                    self.open(Screen::Decrypt);
                    return self.arrive_at(Screen::Decrypt);
                }
                self.state.files.path = WEB_DOWNLOADS.into();
                self.open(Screen::Files);
                return self.arrive_at(Screen::Files);
            }
            BrowserAction::TextPage(next) => {
                let Some(Opened::Page(page)) = &b.showing else { return Vec::new() };
                let last = page.text.chars().count().saturating_sub(1) / WEB_TEXT_CHARS;
                let b = &mut self.state.browser;
                b.text_page = if next { (b.text_page + 1).min(last) } else { b.text_page.saturating_sub(1) };
                self.top_mut().1 = 0.0;
            }
            BrowserAction::LinkPage(next) => {
                let Some(Opened::Page(page)) = &b.showing else { return Vec::new() };
                let last = page.links.len().saturating_sub(1) / WEB_LINK_ROWS;
                let b = &mut self.state.browser;
                b.link_page = if next { (b.link_page + 1).min(last) } else { b.link_page.saturating_sub(1) };
                self.top_mut().1 = 0.0;
            }
            BrowserAction::Stop => {}
        }
        self.refresh();
        Vec::new()
    }

    pub fn browser_opened(&mut self, answer: Result<Opened, String>, now: u64) {
        let b = &mut self.state.browser;
        let stopped = b.stopping;
        b.loading = false;
        b.stopping = false;
        match answer {
            Ok(page) if !stopped => {
                if b.returning {
                    b.history.pop();
                }
                if let Some(previous) = b.previous.take() {
                    if b.history.len() == 20 {
                        b.history.remove(0);
                    }
                    b.history.push(previous);
                }
                b.address = match &page {
                    Opened::Page(p) => p.url.as_str().into(),
                    Opened::File(p) => p.url.as_str().into(),
                };
                b.showing = Some(page);
                b.text_page = 0;
                b.link_page = 0;
                self.top_mut().1 = 0.0;
            }
            Err(why) if !stopped => b.error = Some(why),
            _ => {}
        }
        self.state.browser.previous = None;
        self.state.browser.returning = false;
        self.wake(now);
        self.refresh();
    }

    pub fn browser_progress(&mut self, done: u64, total: Option<u64>) {
        self.state.browser.done = done;
        self.state.browser.total = total;
        self.refresh();
    }

    pub fn browser_saved(&mut self, answer: Result<String, String>, now: u64) {
        let b = &mut self.state.browser;
        let stopped = b.stopping;
        b.downloading = false;
        b.stopping = false;
        match answer {
            // A download completed just before Stop still tells where it is.
            Ok(path) => b.saved = Some(path),
            Err(why) if !stopped => b.error = Some(why),
            Err(_) => {}
        }
        self.wake(now);
        self.refresh();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::testing::*;
    use skyward_net::web::{FileInfo, Link, Page};

    fn document() -> Opened {
        Opened::Page(Page {
            url: "https://example.com/".into(),
            title: "Files".into(),
            text: "Download a file".into(),
            links: vec![Link { text: "ROM".into(), url: "https://example.com/rom.zip".into() }],
        })
    }

    #[test]
    fn addresses_and_links_navigate_without_writing_storage() {
        let mut app = App::new(Screen::Browser, W, H, PPD);
        app.state.browser.address = "example.com".into();
        assert!(app.browser_action(BrowserAction::Go, 0).is_empty());
        assert_eq!(app.screen(), Screen::Wlan);
        app.back(0);
        app.set_wlan(connected("Skyward"), 0);
        assert_eq!(app.browser_action(BrowserAction::Go, 0), [Effect::Browse("https://example.com/".into())]);
        app.browser_opened(Ok(document()), 0);
        assert_eq!(app.browser_action(BrowserAction::Link(0), 0), [Effect::Browse("https://example.com/rom.zip".into())]);
        let file = Opened::File(FileInfo { url: "https://example.com/rom.zip".into(), name: "rom.zip".into(), content_type: "application/zip".into(), length: Some(20) });
        app.browser_opened(Ok(file), 0);
        assert!(!app.state.browser.downloading, "a file link waits for an explicit download");
        assert_eq!(app.state.browser.history, ["https://example.com/"]);
        assert_eq!(app.browser_action(BrowserAction::Previous, 0), [Effect::Browse("https://example.com/".into())]);
        app.browser_opened(Err("offline".into()), 0);
        assert_eq!(app.state.browser.history, ["https://example.com/"], "a failed request keeps history");
        assert_eq!(app.browser_action(BrowserAction::Previous, 0), [Effect::Browse("https://example.com/".into())]);
        app.browser_opened(Ok(document()), 0);
        assert!(app.state.browser.history.is_empty());
    }

    #[test]
    fn saving_waits_for_the_owners_storage_and_stays_until_stopped() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Advanced, &f, &i);
        app.act(Action::Open(Screen::Browser), 0);
        app.set_wlan(connected("Skyward"), 0);
        app.browser_opened(Ok(document()), 0);
        app.state.data = Data::Locked { user: 0, keys: Keys::Digits, checking: false };
        assert!(app.browser_action(BrowserAction::Download, 0).is_empty());
        assert_eq!(app.screen(), Screen::Decrypt);
        app.state.data = Data::Open;
        app.act(Action::Skip, 0);
        assert_eq!(app.screen(), Screen::Browser);
        assert_eq!(app.browser_action(BrowserAction::Download, 0), [Effect::DownloadWeb("https://example.com/".into())]);
        assert!(app.back(0).is_empty());
        assert_eq!(app.screen(), Screen::Browser, "cannot leave a download running into a wipe page");
        assert!(app.act(Action::Open(Screen::FactoryReset), 0).is_empty());
        assert_eq!(app.screen(), Screen::Browser);
        assert_eq!(app.browser_action(BrowserAction::Stop, 0), [Effect::StopWeb]);
        assert!(app.browser_action(BrowserAction::Stop, 0).is_empty());
        app.browser_saved(Err("stopped".into()), 0);
        assert!(!app.state.browser.busy());
        assert_eq!(app.state.browser.error, None);
        assert!(app.browser_action(BrowserAction::Downloads, 0).contains(&Effect::ReadDir(WEB_DOWNLOADS.into())));
    }

    #[test]
    fn the_browser_has_an_address_field_and_a_clear_cloud_game_plan() {
        let (f, i) = (fonts(), info());
        let mut app = App::new(Screen::Browser, W, H, PPD);
        assert!(app.frame(&f, &i).hits.iter().any(|h| h.action == Action::Open(Screen::BrowserAddress)));
        tap(&mut app, &f, &i, Action::Open(Screen::BrowserAddress));
        app.state.browser.address = "file:///data/system/locksettings.db".into();
        assert!(app.browser_action(BrowserAction::Go, 0).is_empty());
        assert_eq!(app.screen(), Screen::BrowserAddress);
        assert!(!app.state.browser.busy());
        assert!(app.state.browser.error.is_some());
        assert!(crate::search::find_on("browser", Lang::En, |_| true).iter().any(|e| e.screen == Screen::Browser));
    }

    #[test]
    fn long_remote_labels_are_bounded_without_changing_link_destinations() {
        let (f, i) = (fonts(), info());
        let mut app = opened(Screen::Advanced, &f, &i);
        app.act(Action::Open(Screen::Browser), 0);
        app.set_wlan(connected("Skyward"), 0);
        let url = format!("https://example.com/{}", "a".repeat(8000));
        let page = Page {
            url: url.clone(), title: "标题".repeat(256), text: "文字".repeat(WEB_TEXT_CHARS),
            links: vec![Link { text: "链接".repeat(256), url: url.clone() }; WEB_LINK_ROWS],
        };
        app.browser_opened(Ok(Opened::Page(page)), 0);
        assert!(app.frame(&f, &i).canvas.h < H * 12);
        app.act(Action::Open(Screen::BrowserLinks), 0);
        let frame = app.frame(&f, &i);
        assert!(frame.canvas.h < H * 12);
        assert_eq!(frame.hits.iter().filter(|h| matches!(h.action, Action::Browser(BrowserAction::Link(_)))).count(), WEB_LINK_ROWS);
        assert_eq!(app.browser_action(BrowserAction::Link(0), 0), [Effect::Browse(url)]);
    }
}
