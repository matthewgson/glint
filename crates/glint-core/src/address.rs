//! Typing an address opens it, as in a browser's address bar.
//!
//! `yahoo.com`, `example.org/a?b=c`, `localhost:3000` and pasted links are
//! addresses; `package.json` and `Budget 2026.xlsx` aren't, because nothing on
//! the internet ends like that. Some endings are both a domain and a kind of
//! file (`.md`, `.rs`, `.sh`): there a file of that name goes first. Only
//! looks at the text: no disk, no network.

/// Countries' domains (every two-letter one in use).
const COUNTRIES: &str = " ac ad ae af ag ai al am ao aq ar as at au aw ax az ba bb bd be bf bg bh bi bj bm bn bo br bs bt bw by bz \
ca cc cd cf cg ch ci ck cl cm cn co cr cu cv cw cx cy cz de dj dk dm do dz ec ee eg er es et eu fi fj fk fm fo fr ga gd ge gf gg gh \
gi gl gm gn gp gq gr gs gt gu gw gy hk hm hn hr ht hu id ie il im in io iq ir is it je jm jo jp ke kg kh ki km kn kp kr kw ky kz la \
lb lc li lk lr ls lt lu lv ly ma mc md me mg mh mk ml mm mn mo mp mq mr ms mt mu mv mw mx my mz na nc ne nf ng ni nl no np nr nu nz \
om pa pe pf pg ph pk pl pm pn pr ps pt pw py qa re ro rs ru rw sa sb sc sd se sg sh si sk sl sm sn so sr ss st su sv sx sy sz tc td \
tf tg th tj tk tl tm tn to tr tt tv tw tz ua ug uk us uy uz va vc ve vg vi vn vu wf ws ye yt za zm zw ";

/// The other endings people meet (⌘L opens any address, listed or not).
const COMMON: &str = " com org net edu gov mil int info biz app dev xyz online site tech store shop blog cloud news club live life \
world today space website page wiki pro mobi jobs travel museum coop aero asia cat tel art design studio agency digital media video \
email academy university school college institute science center foundation finance financial money bank capital fund exchange market \
trade health care clinic games game chat social network systems software solutions services company group team works zone guide help \
support tools run build codes zip mov fun top vip nyc london berlin google arpa ";

/// Domains that are also a kind of file.
const FILE_TYPES: &str = " ai app bz cc cl cr do la md ml mm mov nc pl pm ps py rs sc sh so tf zip ";

fn listed(list: &str, ending: &str) -> bool {
    list.split(' ').any(|e| !e.is_empty() && e == ending)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Address {
    pub url: String,
    /// Set if it might be a file instead: the file type (`md`).
    pub file_type: Option<String>,
}

/// `text` as an address, if it plainly is one.
pub fn parse(text: &str) -> Option<Address> {
    let text = text.trim();
    let (rest, web) = without_scheme(text);
    let host = host(rest)?;
    if web {
        return Some(Address { url: text.to_string(), file_type: None });
    }
    let address = |file_type| Some(Address { url: with_scheme(text, host), file_type });
    if is_local(host) {
        return address(None);
    }
    let (name, ending) = host.rsplit_once('.')?;
    let ending = ending.to_lowercase();
    if name.to_lowercase().starts_with("www.") {
        return address(None);
    }
    if !listed(COMMON, &ending) && !listed(COUNTRIES, &ending) {
        return None;
    }
    address(listed(FILE_TYPES, &ending).then_some(ending))
}

/// `text` as an address whatever it looks like: `yahoo` → `yahoo.com`, any
/// ending goes. `None` if it can't be one (several words).
pub fn force(text: &str) -> Option<String> {
    let text = text.trim();
    let (rest, web) = without_scheme(text);
    let host = host(rest)?;
    if web {
        return Some(text.to_string());
    }
    if host.contains('.') || is_local(host) {
        return Some(with_scheme(text, host));
    }
    let (name, tail) = rest.split_at(rest.find([':', '/', '?', '#']).unwrap_or(rest.len()));
    Some(format!("https://{name}.com{tail}"))
}

/// The address after `http(s)://`, and whether that was there.
fn without_scheme(text: &str) -> (&str, bool) {
    for scheme in ["https://", "http://"] {
        if text.get(..scheme.len()).is_some_and(|s| s.eq_ignore_ascii_case(scheme)) {
            return (&text[scheme.len()..], true);
        }
    }
    (text, false)
}

fn with_scheme(text: &str, host: &str) -> String {
    // A server on your own machine or network rarely has a certificate.
    format!("{}://{text}", if is_local(host) { "http" } else { "https" })
}

/// `localhost` or an IPv4 address.
fn is_local(host: &str) -> bool {
    host.eq_ignore_ascii_case("localhost") || host.parse::<std::net::Ipv4Addr>().is_ok()
}

/// The host at the start of `rest` (an address without its scheme), if all of
/// it could be an address.
fn host(rest: &str) -> Option<&str> {
    if rest.contains(char::is_whitespace) {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next()?;
    let host = match authority.split_once(':') {
        Some((h, port)) => {
            port.parse::<u16>().ok()?;
            h
        }
        None => authority,
    };
    let label = |l: &str| !l.is_empty() && !l.starts_with('-') && !l.ends_with('-') && l.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_');
    host.split('.').all(label).then_some(host)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn url(text: &str) -> Option<String> {
        parse(text).map(|a| a.url)
    }

    #[test]
    fn addresses() {
        for (text, want) in [
            ("yahoo.com", "https://yahoo.com"),
            (" Yahoo.com/ ", "https://Yahoo.com/"),
            ("www.example.edu", "https://www.example.edu"),
            ("www.example.technology", "https://www.example.technology"),
            ("bbc.co.uk/news?x=1#top", "https://bbc.co.uk/news?x=1#top"),
            ("example.com:8080/a", "https://example.com:8080/a"),
            ("http://example.com", "http://example.com"),
            ("HTTPS://intranet/page", "HTTPS://intranet/page"),
            ("localhost:3000", "http://localhost:3000"),
            ("192.168.1.1", "http://192.168.1.1"),
            ("münchen.de", "https://münchen.de"),
        ] {
            assert_eq!(url(text).as_deref(), Some(want), "{text}");
        }
    }

    #[test]
    fn not_addresses() {
        for text in [
            "", ".", "yahoo", "yahoo.", ".com", "yahoo.c", "package.json", "budget.xlsx", "3.5", "1.2.3", "3.5/2", "~/a.com", "/a.com", "src/main.rs",
            "see yahoo.com", "me@example.com", "main.rs:fn", "a..com", "-a.com", "http://", "https://a b",
        ] {
            assert_eq!(url(text), None, "{text}");
        }
    }

    #[test]
    fn may_be_a_file() {
        let kind = |t| parse(t).unwrap().file_type;
        assert_eq!(kind("notes.MD").as_deref(), Some("md"));
        assert_eq!(kind("claude.ai/new").as_deref(), Some("ai"));
        assert_eq!(kind("yahoo.com"), None);
        assert_eq!(kind("https://notes.md"), None, "written as an address");
        assert_eq!(kind("www.notes.md"), None);
    }

    #[test]
    fn forced() {
        for (text, want) in [
            ("yahoo", Some("https://yahoo.com")),
            ("yahoo/news", Some("https://yahoo.com/news")),
            ("notes.md", Some("https://notes.md")),
            ("example.technology", Some("https://example.technology")),
            ("localhost", Some("http://localhost")),
            ("http://example.com", Some("http://example.com")),
            ("share buybacks", None),
            ("", None),
        ] {
            assert_eq!(force(text).as_deref(), want, "{text}");
        }
    }
}
