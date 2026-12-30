//! A small, GET-only text web reader and downloads to a caller-chosen folder.
//! Pages run no scripts, submit no forms and have no access to local files.

use anyhow::{bail, ensure, Context, Result};
use scraper::{ElementRef, Html, Selector};
use std::collections::HashSet;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use url::Url;

pub const CLOUD_GENSHIN: &str = "https://ys.mihoyo.com/cloud/";
const PAGE_BYTES: usize = 512 * 1024;
const TEXT_CHARS: usize = 64 * 1024;
const LINKS: usize = 200;
// Bound tree construction and ancestor checks as well as response bytes.
// A small body can otherwise contain thousands of nested elements.
const MARKUP_STARTS: usize = 8192;
const DOM_NODES: usize = 16 * 1024;
const DOM_DEPTH: usize = 128;
// A response without an end must eventually stop, even with space left.
const DOWNLOAD_BYTES: u64 = 64 * 1024 * 1024 * 1024;
const CHUNK: usize = 64 * 1024;
static NEXT_FILE: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Link {
    pub text: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    pub url: String,
    pub title: String,
    pub text: String,
    pub links: Vec<Link>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileInfo {
    pub url: String,
    pub name: String,
    pub content_type: String,
    pub length: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Opened {
    Page(Page),
    File(FileInfo),
}

/// Normalize a web address, adding HTTPS when only a host was entered.
/// Credentials, control characters and every non-web scheme are refused.
pub fn address(input: &str) -> Result<String> {
    let input = input.trim();
    ensure!(!input.is_empty() && input.len() <= 8192, "enter a web address of at most 8192 bytes");
    ensure!(!input.chars().any(char::is_control), "a web address contains a control character");
    let mut url = match Url::parse(input) {
        Ok(url) => url,
        Err(url::ParseError::RelativeUrlWithoutBase) => Url::parse(&format!("https://{input}")).context("read the web address")?,
        Err(e) => return Err(e).context("read the web address"),
    };
    ensure!(matches!(url.scheme(), "http" | "https") && url.host_str().is_some(), "only HTTP and HTTPS web addresses can be opened");
    ensure!(url.username().is_empty() && url.password().is_none(), "web addresses with credentials cannot be opened");
    url.set_fragment(None);
    Ok(url.into())
}

fn running(stop: &AtomicBool) -> Result<()> {
    ensure!(!stop.load(Ordering::Relaxed), crate::Stopped);
    Ok(())
}

/// Follow redirects ourselves so that each destination is checked before
/// a request is sent. No local, authenticated or executable URL is followed.
fn get(agent: &ureq::Agent, input: &str, stop: &AtomicBool) -> Result<(String, ureq::http::Response<ureq::Body>)> {
    let mut current = address(input)?;
    for _ in 0..=10 {
        running(stop)?;
        let response = agent.get(&current)
            .header("User-Agent", "Skyward text reader")
            .header("Accept-Encoding", "identity")
            .config().max_redirects(0).http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(15)))
            .timeout_per_read(Some(Duration::from_secs(30)))
            .timeout_global(Some(Duration::from_secs(4 * 60 * 60)))
            .build().call().with_context(|| format!("open {current}"))?;
        running(stop)?;
        if matches!(response.status().as_u16(), 301 | 302 | 303 | 307 | 308) {
            let location = response.headers().get("Location").context("the redirect names no destination")?.to_str().context("read the redirect destination")?;
            let destination = Url::parse(&current)?.join(location).context("read the redirect destination")?;
            current = address(destination.as_str())?;
            continue;
        }
        ensure!(response.status().as_u16() == 200, "the server answered {}", response.status());
        ensure!(response.headers().get("Content-Encoding").is_none_or(|v| v.as_bytes().eq_ignore_ascii_case(b"identity")), "the server sent an unsupported content encoding");
        return Ok((current, response));
    }
    bail!("the page redirected more than ten times")
}

fn length(headers: &ureq::http::HeaderMap) -> Result<Option<u64>> {
    headers.get("Content-Length").map(|v| v.to_str().context("read the content length")?.parse().context("read the content length")).transpose()
}

fn kind(headers: &ureq::http::HeaderMap) -> String {
    headers.get("Content-Type").and_then(|v| v.to_str().ok()).unwrap_or("application/octet-stream").split(';').next().unwrap_or_default().trim().to_ascii_lowercase()
}

/// Read a limited HTML/plain-text page, or describe a file without saving
/// it. A separate, explicit call to [`save`] starts a download.
pub fn open(agent: &ureq::Agent, url: &str, stop: &AtomicBool) -> Result<Opened> {
    let (url, mut response) = get(agent, url, stop)?;
    let content_type = kind(response.headers());
    let length = length(response.headers())?;
    let attachment = response.headers().get("Content-Disposition").and_then(|v| v.to_str().ok()).is_some_and(|v| v.split(';').next().unwrap_or_default().trim().eq_ignore_ascii_case("attachment"));
    if attachment || !matches!(content_type.as_str(), "text/html" | "application/xhtml+xml" | "text/plain") {
        return Ok(Opened::File(FileInfo { name: filename(response.headers(), &url), url, content_type, length }));
    }
    ensure!(length.is_none_or(|n| n <= PAGE_BYTES as u64), "the page is larger than 512 KiB");
    let mut body = response.body_mut().with_config().limit(PAGE_BYTES as u64 + 1).reader();
    let mut data = Vec::new();
    let mut chunk = [0; 8192];
    loop {
        running(stop)?;
        let n = body.read(&mut chunk).context("read the page")?;
        if n == 0 { break; }
        ensure!(data.len() + n <= PAGE_BYTES, "the page is larger than 512 KiB");
        data.extend_from_slice(&chunk[..n]);
    }
    running(stop)?;
    let source = String::from_utf8_lossy(&data);
    let page = if content_type == "text/plain" {
        Page { title: url.clone(), url, text: source.chars().take(TEXT_CHARS).collect(), links: Vec::new() }
    } else {
        parse(&url, &source, stop)?
    };
    Ok(Opened::Page(page))
}

fn selector(css: &str) -> Selector {
    Selector::parse(css).expect("the web reader's selectors are valid")
}

fn text(element: ElementRef<'_>, limit: usize, stop: &AtomicBool) -> Result<String> {
    let mut out = String::new();
    let mut chars = 0;
    for node in element.descendants() {
        running(stop)?;
        let Some(value) = node.value().as_text() else { continue };
        if node.ancestors().filter_map(ElementRef::wrap).any(|e| matches!(e.value().name(), "script" | "style" | "noscript" | "template")) { continue; }
        for word in value.split_whitespace() {
            running(stop)?;
            if !out.is_empty() && chars < limit { out.push(' '); chars += 1; }
            for ch in word.chars() {
                if chars >= limit { return Ok(out); }
                if !ch.is_control() { out.push(ch); chars += 1; }
            }
        }
    }
    Ok(out)
}

fn parse(url: &str, source: &str, stop: &AtomicBool) -> Result<Page> {
    running(stop)?;
    ensure!(source.len() <= PAGE_BYTES, "the page is larger than 512 KiB");
    let mut starts = 0;
    for chunk in source.as_bytes().chunks(4096) {
        running(stop)?;
        starts += chunk.iter().filter(|&&b| b == b'<').count();
        ensure!(starts <= MARKUP_STARTS, "the page contains too much HTML markup");
    }
    // html5ever's bounded parse is synchronous. Check cancellation on
    // either side and throughout the subsequent tree/text extraction.
    let document = Html::parse_document(source);
    running(stop)?;
    ensure!(document.tree.nodes().len() <= DOM_NODES, "the page contains too many HTML nodes");
    for node in document.tree.nodes() {
        running(stop)?;
        ensure!(node.ancestors().take(DOM_DEPTH + 1).count() <= DOM_DEPTH, "the page's HTML is nested too deeply");
    }
    let current = Url::parse(url)?;
    let base = document.select(&selector("base[href]")).next().and_then(|e| current.join(e.value().attr("href")?).ok()).and_then(|u| address(u.as_str()).ok()).and_then(|s| Url::parse(&s).ok()).unwrap_or(current);
    let title = document.select(&selector("title")).next().map(|e| text(e, 512, stop)).transpose()?.filter(|s| !s.is_empty()).unwrap_or_else(|| url.to_owned());
    let body = document.select(&selector("body")).next().unwrap_or_else(|| document.root_element());
    let mut seen = HashSet::new();
    let mut links = Vec::new();
    for element in document.select(&selector("a[href]")) {
        running(stop)?;
        if links.len() >= LINKS { break; }
        if element.ancestors().filter_map(ElementRef::wrap).any(|e| matches!(e.value().name(), "script" | "style" | "noscript" | "template")) { continue; }
        let Some(href) = element.value().attr("href") else { continue };
        if href.trim().starts_with('#') { continue; }
        let Some(url) = base.join(href).ok().and_then(|u| address(u.as_str()).ok()) else { continue };
        if !seen.insert(url.clone()) { continue; }
        let label = text(element, 512, stop)?;
        links.push(Link { text: if label.is_empty() { url.clone() } else { label }, url });
    }
    Ok(Page { url: url.to_owned(), title, text: text(body, TEXT_CHARS, stop)?, links })
}

fn unescape_filename(value: &str) -> Option<String> {
    let (_, encoded) = value.split_once("''")?;
    if !value[..value.len() - encoded.len() - 2].eq_ignore_ascii_case("utf-8") { return None; }
    // Form parsing supplies percent decoding; literal plus is a filename
    // character rather than a form's space.
    Some(url::form_urlencoded::parse(format!("x={}", encoded.replace('+', "%2B")).as_bytes()).next()?.1.into_owned())
}

fn filename(headers: &ureq::http::HeaderMap, url: &str) -> String {
    let disposition = headers.get("Content-Disposition").and_then(|v| v.to_str().ok()).unwrap_or_default();
    let parameters: Vec<_> = disposition.split(';').filter_map(|p| p.trim().split_once('=')).collect();
    let extended = parameters.iter().find(|(key, _)| key.trim().eq_ignore_ascii_case("filename*")).and_then(|(_, value)| unescape_filename(value.trim().trim_matches('"')));
    let ordinary = parameters.iter().find(|(key, _)| key.trim().eq_ignore_ascii_case("filename")).map(|(_, value)| value.trim().trim_matches('"').to_owned());
    let fallback = Url::parse(url).ok().and_then(|u| u.path_segments().and_then(|mut p| p.next_back()).map(str::to_owned)).unwrap_or_default();
    let raw = extended.or(ordinary).filter(|s| !s.is_empty()).unwrap_or(fallback);
    safe_name(&raw)
}

fn safe_name(raw: &str) -> String {
    // Keep the final component even when a server uses another platform's
    // path separators. Do not allow hidden files or Windows device names.
    let leaf = raw.rsplit(|c| c == '/' || c == char::from(92)).next().unwrap_or_default();
    let mut name: String = leaf.chars().filter(|c| !c.is_control() && *c != char::from(92) && !matches!(c, '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|')).take(120).collect();
    while name.len() > 180 { name.pop(); }
    name = name.trim_matches(['.', ' ']).to_owned();
    let stem = name.split('.').next().unwrap_or_default().to_ascii_uppercase();
    let reserved = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL") || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && matches!(stem.as_bytes()[3], b'1'..=b'9'));
    if name.is_empty() || reserved { "download".to_owned() } else { name }
}

struct Temporary(PathBuf);
impl Drop for Temporary {
    fn drop(&mut self) { let _ = fs::remove_file(&self.0); }
}

fn temporary(dir: &Path) -> Result<(Temporary, File)> {
    for _ in 0..100 {
        let path = dir.join(format!(".skyward-download-{}-{}.part", std::process::id(), NEXT_FILE.fetch_add(1, Ordering::Relaxed)));
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => return Ok((Temporary(path), file)),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e).context("create the temporary download"),
        }
    }
    bail!("could not choose an unused temporary filename")
}

fn completed(part: &Path, dir: &Path, name: &str) -> Result<PathBuf> {
    let name_path = Path::new(name);
    let stem = name_path.file_stem().and_then(|s| s.to_str()).unwrap_or("download");
    let extension = name_path.extension().and_then(|s| s.to_str()).map(|s| format!(".{s}")).unwrap_or_default();
    for number in 0..10000 {
        let path = dir.join(if number == 0 { name.to_owned() } else { format!("{stem} ({number}){extension}") });
        match fs::hard_link(part, &path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e).context("give the completed download its name"),
        }
    }
    bail!("there are too many files with that name")
}

/// Save a fresh GET response without buffering it in memory. Temporary
/// files are removed on error/cancel. Existing names, including symlinks,
/// are never replaced: the complete file is linked to a new name atomically.
pub fn save(agent: &ureq::Agent, url: &str, dir: &Path, stop: &AtomicBool, progress: &mut dyn FnMut(u64, Option<u64>)) -> Result<PathBuf> {
    running(stop)?;
    let (url, mut response) = get(agent, url, stop)?;
    let total = length(response.headers())?;
    ensure!(total.is_none_or(|n| n <= DOWNLOAD_BYTES), "a download cannot exceed 64 GiB");
    let name = filename(response.headers(), &url);
    fs::create_dir_all(dir).with_context(|| format!("make {}", dir.display()))?;
    let dir = fs::canonicalize(dir).context("find the download folder")?;
    let free = skyward_block::mount::space(&dir).context("read the free space for the download")?.available;
    ensure!(total.is_none_or(|n| n <= free), "there is not enough space for the download");
    let (part, mut file) = temporary(&dir)?;
    let mut body = response.body_mut().with_config().limit(DOWNLOAD_BYTES + 1).reader();
    let mut buffer = [0; CHUNK];
    let mut done = 0;
    progress(done, total);
    loop {
        running(stop)?;
        let n = body.read(&mut buffer).context("download the file")?;
        if n == 0 { break; }
        ensure!(done + n as u64 <= DOWNLOAD_BYTES && total.is_none_or(|n| done < n), "the server sent more than the permitted file length");
        let free = skyward_block::mount::space(&dir).context("read the free space for the download")?.available;
        ensure!(n as u64 <= free, "there is not enough space for the download");
        file.write_all(&buffer[..n]).context("write the downloaded file")?;
        done += n as u64;
        ensure!(total.is_none_or(|n| done <= n), "the server sent more than its declared file length");
        progress(done, total);
    }
    ensure!(total.is_none_or(|n| done == n), "the server stopped before the file was complete");
    running(stop)?;
    file.sync_all().context("write the completed download through")?;
    drop(file);
    running(stop)?;
    completed(&part.0, &dir, &name)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{Ipv4Addr, TcpListener};
    use std::thread;

    struct Folder(PathBuf);
    impl Folder {
        fn new() -> Self {
            let at = std::env::temp_dir().join(format!("skyward-web-test-{}-{}", std::process::id(), NEXT_FILE.fetch_add(1, Ordering::Relaxed)));
            fs::create_dir(&at).unwrap();
            Self(at)
        }
    }
    impl Drop for Folder {
        fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
    }

    fn serving(responses: Vec<String>) -> (String, thread::JoinHandle<Vec<String>>) {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let worker = thread::spawn(move || {
            let mut requests = Vec::new();
            for response in responses {
                let (mut stream, _) = listener.accept().unwrap();
                stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
                let mut request = Vec::new();
                let mut b = [0; 1];
                while !request.ends_with(b"\r\n\r\n") {
                    assert_eq!(stream.read(&mut b).unwrap(), 1);
                    request.push(b[0]);
                }
                requests.push(String::from_utf8(request).unwrap());
                let _ = stream.write_all(response.as_bytes());
            }
            requests
        });
        (url, worker)
    }

    fn agent() -> ureq::Agent {
        ureq::Agent::config_builder().proxy(None).build().into()
    }

    #[test]
    fn only_web_addresses_without_credentials_are_accepted() {
        assert_eq!(address("example.com/a#b").unwrap(), "https://example.com/a");
        for bad in ["", "file:///data/media/0/a", "data:text/plain,hello", "javascript:alert(1)", "ftp://example.com/a", "https://user:password@example.com/", "https://a.example/\nfile"] {
            assert!(address(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn html_is_text_only_and_links_use_the_final_page_and_base() {
        let stop = AtomicBool::new(false);
        let page = parse("https://example.com/redirected/index.html", r##"<title>A &amp; B</title><body>Hello <b>world</b><script>secret</script><style>hidden</style><noscript>fallback</noscript><template>template</template><a href="../file.zip">Get &amp; save</a><a href="javascript:alert(1)">bad</a><a href="file:///data/x">local</a><a href="https://user:pass@example.com/">credentials</a><a href="#section">fragment</a></body>"##, &stop).unwrap();
        assert_eq!(page.title, "A & B");
        for hidden in ["secret", "hidden", "fallback", "template"] { assert!(!page.text.contains(hidden)); }
        assert_eq!(page.links, [Link { text: "Get & save".into(), url: "https://example.com/file.zip".into() }]);
        let based = parse("https://example.com/a/", "<base href='/downloads/'><a href='a.zip'>A</a>", &stop).unwrap();
        assert_eq!(based.links[0].url, "https://example.com/downloads/a.zip");
        let many = (0..300).map(|i| format!("<a href='/{i}'>x</a>")).collect::<String>();
        assert_eq!(parse("https://example.com/", &many, &stop).unwrap().links.len(), LINKS);
        assert_eq!(parse("https://example.com/", &"x".repeat(TEXT_CHARS + 100), &stop).unwrap().text.chars().count(), TEXT_CHARS);
    }

    #[test]
    fn small_but_deep_or_markup_heavy_pages_are_refused() {
        let stop = AtomicBool::new(false);
        let deep = format!("{}text{}", "<div>".repeat(DOM_DEPTH + 1), "</div>".repeat(DOM_DEPTH + 1));
        assert!(deep.len() < PAGE_BYTES);
        assert!(parse("https://example.com/", &deep, &stop).unwrap_err().to_string().contains("nested too deeply"));
        let ordinary = format!("{}text{}", "<div>".repeat(32), "</div>".repeat(32));
        assert_eq!(parse("https://example.com/", &ordinary, &stop).unwrap().text, "text");
        let crowded = "<br>".repeat(MARKUP_STARTS + 1);
        assert!(crowded.len() < PAGE_BYTES);
        assert!(parse("https://example.com/", &crowded, &stop).unwrap_err().to_string().contains("too much HTML markup"));
    }

    #[test]
    fn parsing_and_text_extraction_heed_cancellation() {
        let source = "<body>Hello <b>world</b></body>";
        let document = Html::parse_document(source);
        let stop = AtomicBool::new(true);
        assert!(parse("https://example.com/", source, &stop).unwrap_err().is::<crate::Stopped>());
        assert!(text(document.root_element(), TEXT_CHARS, &stop).unwrap_err().is::<crate::Stopped>());
    }

    #[test]
    fn redirects_are_checked_and_resolve_relative_links_at_the_final_url() {
        let body = "<title>Page</title><a href='file.zip'>file</a>";
        let (url, worker) = serving(vec!["HTTP/1.1 302 Found\r\nLocation: /next/index.html\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(), format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())]);
        let Opened::Page(page) = open(&agent(), &url, &AtomicBool::new(false)).unwrap() else { panic!("a page") };
        assert_eq!(page.url, format!("{url}/next/index.html"));
        assert_eq!(page.links[0].url, format!("{url}/next/file.zip"));
        assert!(worker.join().unwrap().iter().all(|r| r.starts_with("GET ")));
        let (url, worker) = serving(vec!["HTTP/1.1 302 Found\r\nLocation: file:///data/private\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()]);
        assert!(open(&agent(), &url, &AtomicBool::new(false)).is_err());
        worker.join().unwrap();
    }

    #[test]
    fn a_file_is_only_described_until_save_is_called() {
        let (url, worker) = serving(vec!["HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Disposition: attachment; filename=../../rom.zip\r\nContent-Length: 3\r\nConnection: close\r\n\r\nzip".into()]);
        let Opened::File(info) = open(&agent(), &url, &AtomicBool::new(false)).unwrap() else { panic!("a file") };
        assert_eq!(info.name, "rom.zip");
        assert_eq!(info.length, Some(3));
        worker.join().unwrap();
    }

    #[test]
    fn large_pages_are_refused_before_they_are_buffered() {
        let (url, worker) = serving(vec![format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", PAGE_BYTES + 1)]);
        assert!(open(&agent(), &url, &AtomicBool::new(false)).is_err());
        worker.join().unwrap();
    }

    #[test]
    fn chunked_files_stream_to_a_new_name_without_clobbering() {
        let dir = Folder::new();
        fs::write(dir.0.join("rom.zip"), "keep").unwrap();
        let (url, worker) = serving(vec!["HTTP/1.1 200 OK\r\nContent-Type: application/zip\r\nContent-Disposition: attachment; filename*=UTF-8''..%2F..%2From.zip\r\nTransfer-Encoding: chunked\r\nConnection: close\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n".into()]);
        let mut updates = Vec::new();
        let path = save(&agent(), &url, &dir.0, &AtomicBool::new(false), &mut |n, total| updates.push((n, total))).unwrap();
        assert_eq!(path.file_name().unwrap(), "rom (1).zip");
        assert_eq!(fs::read(path).unwrap(), b"abcde");
        assert_eq!(fs::read(dir.0.join("rom.zip")).unwrap(), b"keep");
        assert_eq!(updates.last(), Some(&(5, None)));
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 2);
        worker.join().unwrap();
    }

    #[test]
    fn cancellation_and_short_files_leave_no_partial_download() {
        let dir = Folder::new();
        let stop = AtomicBool::new(false);
        let (url, worker) = serving(vec!["HTTP/1.1 200 OK\r\nContent-Length: 3\r\nConnection: close\r\n\r\nabc".into()]);
        let result = save(&agent(), &url, &dir.0, &stop, &mut |_, _| stop.store(true, Ordering::Relaxed));
        assert!(result.unwrap_err().is::<crate::Stopped>());
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
        worker.join().unwrap();
        let (url, worker) = serving(vec!["HTTP/1.1 200 OK\r\nContent-Length: 5\r\nConnection: close\r\n\r\nabc".into()]);
        assert!(save(&agent(), &url, &dir.0, &AtomicBool::new(false), &mut |_, _| {}).is_err());
        assert_eq!(fs::read_dir(&dir.0).unwrap().count(), 0);
        worker.join().unwrap();
    }

    #[test]
    fn filenames_never_name_directories_or_reserved_entries() {
        for raw in ["..", "/", "\\", "CON", "NUL.zip", "COM1"] { assert_eq!(safe_name(raw), "download"); }
        assert_eq!(safe_name("..\\folder\\file.zip"), "file.zip");
        assert!(!safe_name(".hidden").starts_with('.'));
        assert!(safe_name(&"文".repeat(200)).len() <= 180);
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_destination_is_never_followed() {
        let dir = Folder::new();
        let outside = Folder::new();
        let private = outside.0.join("private");
        fs::write(&private, "keep").unwrap();
        std::os::unix::fs::symlink(&private, dir.0.join("file")).unwrap();
        let (part, mut file) = temporary(&dir.0).unwrap();
        file.write_all(b"download").unwrap();
        let path = completed(&part.0, &dir.0, "file").unwrap();
        assert_eq!(path.file_name().unwrap(), "file (1)");
        assert_eq!(fs::read(private).unwrap(), b"keep");
        assert!(fs::symlink_metadata(dir.0.join("file")).unwrap().file_type().is_symlink());
    }
}
