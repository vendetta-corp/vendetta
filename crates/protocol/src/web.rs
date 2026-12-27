//! Web links to what a server has: a page an agent wrote, a chat, a change. With a `web_address` they
//! open in the web app there: `<web address>/#/at/HOST/ROUTE`. What follows `#` stays in the browser,
//! so no web server's log holds a pairing code. Without one they name the server's own address,
//! `https://HOST/?page=NAME`: the apps open them, and a browser is told how to run the web app.
use crate::pages::{encode, percent_decode, web_base};
use crate::reference::Reference;

const AT: &str = "#/at/";

/// Where one server's web links open.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WebClient {
    /// The server's own address, `https://HOST/`.
    own: String,
    /// The web app's, when it has one of its own.
    app: Option<String>,
}

impl WebClient {
    /// `public_url` is the server's, `wss://HOST/v1`; `web_address` the web app's,
    /// `[plugins.app] web_address`. None when the server's is no address.
    pub fn new(public_url: &str, web_address: Option<&str>) -> Option<Self> {
        let own = web_base(public_url)?;
        // The web app reaches a server over plain `ws://` on its own computer alone, and takes any
        // server there for a plain one.
        let app = web_address.and_then(web_base).filter(|app| {
            *app != own
                && (own
                    .strip_prefix("https://")
                    .map_or_else(|| local(&own) && local(app), |host| !on_loopback(host)))
        });
        Some(Self { own, app })
    }

    /// The server's own address, as [`linked_page`] names it.
    pub fn own(&self) -> &str {
        &self.own
    }

    /// A page by its name: its file's, without `.html`.
    pub fn page(&self, page: &str) -> String {
        let page = encode(page);
        self.link(&format!("view/{page}"), &format!("?page={page}"))
    }

    /// A chat, or one reply in it.
    pub fn conversation(&self, reference: &Reference) -> String {
        let hash = &reference.hash;
        let (mut route, mut own) = (
            format!("conversation/{hash}"),
            format!("?conversation={hash}"),
        );
        if let Some(anchor) = &reference.anchor {
            route.push_str(&format!("/reply/{anchor}"));
            own.push_str(&format!("&reply={anchor}"));
        }
        self.link(&route, &own)
    }

    /// A change's page, `ID` as in `vendetta://page/diff/ID`.
    pub fn change(&self, id: &str) -> String {
        let route = format!("p/diff/{id}");
        self.link(&route, &format!("#/{route}"))
    }

    /// Whether links open in the web app.
    pub fn has_app(&self) -> bool {
        self.app.is_some()
    }

    /// Where a browser pairs with the server by `code`; none without a web app.
    pub fn pair(&self, code: &str) -> Option<String> {
        self.app
            .as_ref()
            .map(|app| self.at(app, &format!("pair/{code}")))
    }

    /// The server itself.
    pub fn home(&self) -> String {
        self.link("", "")
    }

    fn link(&self, route: &str, own: &str) -> String {
        match &self.app {
            Some(app) => self.at(app, route),
            None => format!("{}{own}", self.own),
        }
    }

    fn at(&self, app: &str, route: &str) -> String {
        let (_, host) = self.own.split_once("://").unwrap_or_default();
        format!("{app}{AT}{host}{route}")
    }
}

/// Whether an address is plain `http://` on the computer that opens it.
fn local(base: &str) -> bool {
    base.strip_prefix("http://").is_some_and(on_loopback)
}

/// Whether `HOST[:PORT]/…` is the computer that opens it: a link's server there is at `ws://`.
fn on_loopback(host: &str) -> bool {
    let host = host.split([':', '/']).next().unwrap_or_default();
    matches!(host, "127.0.0.1" | "localhost")
}

/// A page a web link names, and the address of the server that has it (`https://HOST/`): of
/// `https://HOST/?page=NAME`, or of the web app's, wherever that is served. The name is one file name.
pub fn linked_page(link: &str) -> Option<(String, String)> {
    let base = web_base(link)?;
    let rest = link.get(base.len()..)?;
    let (server, name) = match rest.strip_prefix(AT) {
        Some(at) => {
            let (host, route) = at.split_once('/')?;
            let scheme = if on_loopback(host) { "http" } else { "https" };
            (
                web_base(&format!("{scheme}://{host}"))?,
                route.strip_prefix("view/")?,
            )
        }
        None => (base, rest.strip_prefix("?page=")?),
    };
    if name.contains(['&', '#', '?', '/']) {
        return None;
    }
    let page = percent_decode(name).filter(|page| {
        !page.is_empty()
            && !page.starts_with('.')
            && !page.chars().any(|ch| ch == '/' || ch.is_control())
    })?;
    Some((server, page))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOST: &str = "wss://desk.example.ts.net:8743/v1";
    const APP: &str = "https://vendetta.example.ts.net";

    fn reference(anchor: Option<&str>) -> Reference {
        Reference {
            hash: "69c1a6c47d33a90d320fe46e4b2c9105".into(),
            anchor: anchor.map(str::to_owned),
        }
    }

    #[test]
    fn links_name_the_servers_own_address_without_a_web_address() {
        let web = WebClient::new(HOST, None).unwrap();
        let own = "https://desk.example.ts.net:8743/";
        assert_eq!(web.home(), own);
        assert_eq!(
            web.page("tcp handshake+ä"),
            format!("{own}?page=tcp%20handshake%2B%C3%A4")
        );
        assert_eq!(
            web.conversation(&reference(Some("0123456789abcdef"))),
            format!("{own}?conversation=69c1a6c47d33a90d320fe46e4b2c9105&reply=0123456789abcdef")
        );
        assert_eq!(web.change("change-7"), format!("{own}#/p/diff/change-7"));
        assert_eq!(web.pair("CODE"), None);
        // Nor when the web app's address is the server's own, or can't reach it.
        assert_eq!(
            WebClient::new(HOST, Some("https://desk.example.ts.net:8743")),
            Some(web)
        );
        let plain = WebClient::new("ws://127.0.0.1:8743/v1?x#y", Some(APP)).unwrap();
        assert_eq!(plain.page("a"), "http://127.0.0.1:8743/?page=a");
        assert_eq!(WebClient::new("not a url", Some(APP)), None);
    }

    #[test]
    fn a_server_and_a_web_app_on_one_computer_link_to_each_other() {
        let server = "ws://127.0.0.1:8743/v1";
        for app in ["http://127.0.0.1:8742", "http://localhost:8742/"] {
            let link = WebClient::new(server, Some(app)).unwrap().page("plan b");
            let app = app.trim_end_matches('/');
            assert_eq!(link, format!("{app}/#/at/127.0.0.1:8743/view/plan%20b"));
            let named = ("http://127.0.0.1:8743/".into(), "plan b".into());
            assert_eq!(linked_page(&link), Some(named));
        }
        let elsewhere = WebClient::new("ws://desk.lan:8743/v1", Some("http://127.0.0.1:8742"));
        assert!(!elsewhere.unwrap().has_app());
        // One that speaks TLS there would be read back as a plain one.
        assert!(
            !WebClient::new("wss://localhost:8743/v1", Some(APP))
                .unwrap()
                .has_app()
        );
    }

    #[test]
    fn links_open_the_web_app_with_the_server_after_the_hash() {
        for address in [APP, "https://vendetta.example.ts.net/"] {
            let web = WebClient::new(HOST, Some(address)).unwrap();
            let at = |route: &str| format!("{APP}/#/at/desk.example.ts.net:8743/{route}");
            assert_eq!(web.home(), at(""));
            assert_eq!(web.page("build box~plan"), at("view/build%20box~plan"));
            assert_eq!(
                web.conversation(&reference(None)),
                at("conversation/69c1a6c47d33a90d320fe46e4b2c9105")
            );
            assert_eq!(
                web.conversation(&reference(Some("0123456789abcdef"))),
                at("conversation/69c1a6c47d33a90d320fe46e4b2c9105/reply/0123456789abcdef")
            );
            assert_eq!(web.change("change-7"), at("p/diff/change-7"));
            assert_eq!(web.pair("CODE").unwrap(), at("pair/CODE"));
        }
    }

    #[test]
    fn a_link_names_its_page_and_the_server_that_has_it() {
        let own = "https://desk.example.ts.net:8743/";
        for web in [None, Some(APP)] {
            let web = WebClient::new(HOST, web).unwrap();
            for page in ["2026-10-29-arms", "tcp handshake+ä", "a.b", "mini~plan"] {
                let link = web.page(page);
                assert_eq!(
                    linked_page(&link),
                    Some((own.into(), page.into())),
                    "{link}"
                );
            }
        }
        for other in [
            "https://host.ts.net:8743?page=x",
            "https://host.ts.net:8743/app?page=x",
            "https://host.ts.net:8743/?page=x&y=1",
            "https://host.ts.net:8743/?page=a%2Fb",
            "https://host.ts.net:8743/?page=%ZZ",
            "https://host.ts.net:8743/?page=%2E%2E",
            "https://host.ts.net:8743/?page=",
            "https://host.ts.net:8743/?other=x",
            "https://web.ts.net/#/at/host.ts.net:8743/view/",
            "https://web.ts.net/#/at/host.ts.net:8743/view/a%2Fb",
            "https://web.ts.net/#/at/host.ts.net:8743/view/a/b",
            "https://web.ts.net/#/at/host.ts.net:8743/topic/x",
            "https://web.ts.net/#/at/view/x",
            "https://web.ts.net/#/at//view/x",
            "https://web.ts.net/#/view/x",
            "not a url",
        ] {
            assert_eq!(linked_page(other), None, "{other}");
        }
    }
}
