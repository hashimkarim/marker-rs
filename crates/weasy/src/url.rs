//! Addresses, as Python's urllib and WeasyPrint read them.

const RELATIVE: [&str; 20] = [
    "", "ftp", "http", "gopher", "nntp", "imap", "wais", "file", "https", "shttp", "mms", "prospero", "rtsp", "rtsps",
    "rtspu", "sftp", "svn", "svn+ssh", "ws", "wss",
];
const NETLOC: [&str; 27] = [
    "",
    "ftp",
    "http",
    "gopher",
    "nntp",
    "telnet",
    "imap",
    "wais",
    "file",
    "mms",
    "https",
    "shttp",
    "snews",
    "prospero",
    "rtsp",
    "rtsps",
    "rtspu",
    "rsync",
    "svn",
    "svn+ssh",
    "sftp",
    "nfs",
    "git",
    "git+ssh",
    "ws",
    "wss",
    "itms-services",
];

/// The parts of an address. Parameters stay with the path, because only
/// joining an address without a path could tell them apart.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Parts {
    pub scheme: String,
    pub netloc: String,
    pub path: String,
    pub query: String,
    pub fragment: String,
}

pub fn is_absolute(url: &str) -> bool {
    let Some((scheme, _)) = url.split_once(':') else { return false };
    scheme.len() >= 2
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b))
}

pub fn split(url: &str, scheme: &str) -> Parts {
    let url = url.trim_start_matches(|c: char| c <= ' ').replace(['\t', '\r', '\n'], "");
    let mut parts = Parts { scheme: scheme.to_owned(), ..Parts::default() };
    let mut rest = url.as_str();
    if let Some((scheme, after)) = url.split_once(':')
        && scheme.starts_with(|c: char| c.is_ascii_alphabetic())
        && scheme.bytes().all(|b| b.is_ascii_alphanumeric() || b".+-".contains(&b))
    {
        parts.scheme = scheme.to_ascii_lowercase();
        rest = after;
    }
    if let Some(after) = rest.strip_prefix("//") {
        let end = after.find(['/', '?', '#']).unwrap_or(after.len());
        parts.netloc = after[..end].to_owned();
        rest = &after[end..];
    }
    if let Some((before, fragment)) = rest.split_once('#') {
        parts.fragment = fragment.to_owned();
        rest = before;
    }
    if let Some((before, query)) = rest.split_once('?') {
        parts.query = query.to_owned();
        rest = before;
    }
    parts.path = rest.to_owned();
    parts
}

fn unsplit(parts: &Parts) -> String {
    let Parts { scheme, netloc, path, query, fragment } = parts;
    let mut url = String::new();
    if !scheme.is_empty() {
        url += scheme;
        url.push(':');
    }
    if !netloc.is_empty() {
        url += "//";
        url += netloc;
        if !path.is_empty() && !path.starts_with('/') {
            url.push('/');
        }
    } else if path.starts_with("//")
        || (!scheme.is_empty() && NETLOC.contains(&scheme.as_str()) && (path.is_empty() || path.starts_with('/')))
    {
        url += "//";
    }
    url += path;
    if !query.is_empty() {
        url.push('?');
        url += query;
    }
    if !fragment.is_empty() {
        url.push('#');
        url += fragment;
    }
    url
}

pub fn join(base: &str, url: &str) -> String {
    if base.is_empty() {
        return url.to_owned();
    }
    if url.is_empty() {
        return base.to_owned();
    }
    let base = split(base, "");
    let mut parts = split(url, &base.scheme);
    if parts.scheme != base.scheme || !RELATIVE.contains(&parts.scheme.as_str()) {
        return url.to_owned();
    }
    if NETLOC.contains(&parts.scheme.as_str()) {
        if !parts.netloc.is_empty() {
            return unsplit(&parts);
        }
        parts.netloc = base.netloc;
    }
    if parts.path.is_empty() {
        parts.path = base.path;
        if parts.query.is_empty() {
            parts.query = base.query;
        }
        return unsplit(&parts);
    }
    let mut segments: Vec<&str>;
    if parts.path.starts_with('/') {
        segments = parts.path.split('/').collect();
    } else {
        segments = base.path.split('/').collect();
        if segments.last() != Some(&"") {
            segments.pop();
        }
        segments.extend(parts.path.split('/'));
        let last = segments.len() - 1;
        let mut i = 0;
        segments.retain(|segment| {
            i += 1;
            i == 1 || i - 1 == last || !segment.is_empty()
        });
    }
    let mut path = Vec::new();
    for segment in &segments {
        match *segment {
            ".." => {
                path.pop();
            }
            "." => {}
            segment => path.push(segment),
        }
    }
    if matches!(segments.last(), Some(&("." | ".."))) {
        path.push("");
    }
    let path = path.join("/");
    parts.path = if path.is_empty() { "/".to_owned() } else { path };
    unsplit(&parts)
}

/// The address of a file, unless `name` is an address already.
pub fn ensure(name: &str) -> String {
    if is_absolute(name) {
        return name.to_owned();
    }
    let path = std::path::absolute(name).unwrap_or_else(|_| name.into());
    let is_folder = name.ends_with('/') || path.is_dir();
    // `std::path::absolute` keeps `..`, Python's `abspath` does not.
    let mut parts = Vec::new();
    let path = path.to_string_lossy();
    // Windows has `C:\x`, which is `/C:/x` in an address.
    let path = if cfg!(windows) { path.trim_start_matches(r"\\?\").replace('\\', "/") } else { path.into_owned() };
    for part in path.split('/').filter(|part| !part.is_empty() && *part != ".") {
        if part == ".." {
            parts.pop();
        } else {
            parts.push(part);
        }
    }
    let mut url = "file://".to_owned();
    for byte in format!("/{}{}", parts.join("/"), if is_folder && !parts.is_empty() { "/" } else { "" }).bytes() {
        if byte.is_ascii_alphanumeric() || b"_.-~/".contains(&byte) || cfg!(windows) && byte == b':' {
            url.push(byte as char);
        } else {
            url += &format!("%{byte:02X}");
        }
    }
    url
}

/// Escapes what cannot be in an address at all.
pub fn iri_to_uri(url: &str) -> String {
    if url.starts_with("data:") {
        return url.to_owned();
    }
    let mut uri = String::with_capacity(url.len());
    for byte in url.bytes() {
        if byte.is_ascii_alphanumeric() || b"_.-/:?#[]@!$&'()*+,;=~%".contains(&byte) {
            uri.push(byte as char);
        } else {
            uri += &format!("%{byte:02X}");
        }
    }
    uri
}

/// Something that an address gave.
pub struct Fetched {
    pub mime_type: String,
    pub charset: Option<String>,
    pub data: Vec<u8>,
}

/// Marker allows only `data:` addresses.
pub fn fetch(url: &str) -> Option<Fetched> {
    let (scheme, rest) = url.split_once(':')?;
    let (media, data) = rest.split_once(',').filter(|_| scheme.eq_ignore_ascii_case("data"))?;
    let mut data = unquote_bytes(data);
    let mut media = media;
    if let Some(before) = media.strip_suffix(";base64") {
        media = before;
        data = decode_base64(&data)?;
    }
    if media.is_empty() {
        media = "text/plain;charset=US-ASCII";
    }
    let mut parts = media.split(';');
    let mime_type = parts.next().unwrap_or_default().trim().to_lowercase();
    let charset = parts.find_map(|part| {
        let (name, value) = part.split_once('=')?;
        name.trim().eq_ignore_ascii_case("charset").then(|| value.trim().trim_matches('"').to_owned())
    });
    let mime_type = if mime_type.matches('/').count() == 1 { mime_type } else { "text/plain".to_owned() };
    Some(Fetched { mime_type, charset, data })
}

fn unquote_bytes(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut result = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |at: usize| bytes.get(at).and_then(|b| (*b as char).to_digit(16));
        if bytes[i] == b'%'
            && let (Some(high), Some(low)) = (hex(i + 1), hex(i + 2))
        {
            result.push((high * 16 + low) as u8);
            i += 3;
        } else {
            result.push(bytes[i]);
            i += 1;
        }
    }
    result
}

/// Skips what is not base64, as Python does. Fails on wrong padding.
fn decode_base64(data: &[u8]) -> Option<Vec<u8>> {
    let mut result = Vec::with_capacity(data.len() / 4 * 3);
    let (mut bits, mut count, mut pads) = (0u32, 0, 0);
    for byte in data {
        let value = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            b'=' => {
                pads += 1;
                if count >= 2 && count + pads >= 4 {
                    return Some(result);
                }
                continue;
            }
            _ => continue,
        };
        pads = 0;
        bits = bits << 6 | u32::from(value);
        count = (count + 1) % 4;
        match count {
            2 => result.push((bits >> 4) as u8),
            3 => result.push((bits >> 2) as u8),
            0 => result.push(bits as u8),
            _ => {}
        }
    }
    (count == 0).then_some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_like_urllib() {
        for (base, url, expected) in [
            ("http://a/b/c/d;p?q", "../g", "http://a/b/g"),
            ("http://a/b/c/d;p?q", "g;x?y#s", "http://a/b/c/g;x?y#s"),
            ("http://a/b/c/d;p?q", "", "http://a/b/c/d;p?q"),
            ("http://a/b/c/d;p?q", "#s", "http://a/b/c/d;p?q#s"),
            ("http://a/b/c/d;p?q", "../../../g", "http://a/g"),
            ("http://a/b/c/d;p?q", ".", "http://a/b/c/"),
            ("file:///x/y.epub", "ch1.html#a", "file:///x/ch1.html#a"),
            ("http://a/b/c/d;p?q", "mailto:x@y", "mailto:x@y"),
            ("http://a/b/c/d;p?q", "//g", "http://g"),
        ] {
            assert_eq!(join(base, url), expected, "{url}");
        }
    }

    #[test]
    fn reads_data_addresses() {
        let fetched = fetch("data:image/png;base64,aGk=").unwrap();
        assert_eq!((fetched.mime_type.as_str(), fetched.data.as_slice()), ("image/png", &b"hi"[..]));
        assert_eq!(fetch("data:,a%20b").unwrap().data, b"a b");
        assert!(fetch("http://example.com/").is_none());
    }
}
