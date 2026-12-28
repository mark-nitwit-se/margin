//! The address of the server and the token: where they come from, and the file that `margin login` writes.

use crate::text::one_line;
use reqwest::header::HeaderValue;
use reqwest::Url;
use std::fs;
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

/// An API token. It has no `Debug` and no `Display`, so that nothing can print it by mistake.
#[derive(Clone)]
pub struct Token(String);

impl Token {
    pub fn new(text: &str) -> Result<Token, String> {
        let text = text.trim();
        if text.is_empty() {
            return Err("The token is empty.".into());
        }
        if !text.bytes().all(|b| b.is_ascii_graphic()) {
            return Err("This is not a token: it has a space or a character that no token has.".into());
        }
        Ok(Token(text.to_string()))
    }

    /// The token on the first line of a file.
    pub fn read(path: &str) -> Result<Token, String> {
        let text = fs::read_to_string(path).map_err(|e| format!("Cannot read the token from {}: {e}", one_line(path)))?;
        Token::new(text.lines().next().unwrap_or("")).map_err(|e| format!("{}: {e}", one_line(path)))
    }

    pub fn header(&self) -> HeaderValue {
        let mut value = HeaderValue::from_str(&format!("Bearer {}", self.0)).expect("checked in `new`");
        value.set_sensitive(true);
        value
    }

    /// Takes the token out of a text that somebody else wrote.
    pub fn hide(&self, text: &str) -> String {
        text.replace(&self.0, "[token]")
    }
}

/// The address of a server, without a slash at its end.
pub fn server_address(text: &str) -> Result<Url, String> {
    let text = text.trim();
    let wrong = || "The address of the server must start with http:// or https://, such as https://margin.example.com.".to_string();
    let mut url = Url::parse(text).ok().filter(|u| matches!(u.scheme(), "http" | "https") && u.has_host()).ok_or_else(wrong)?;
    if !url.username().is_empty() || url.password().is_some() || url.query().is_some() || url.fragment().is_some() {
        return Err("The address of the server cannot have a user name, a password, a ? or a #.".into());
    }
    let path = url.path().trim_end_matches('/').to_string();
    url.set_path(&path);
    Ok(url)
}

/// True for this computer itself.
pub fn is_here(server: &Url) -> bool {
    let host = server.host_str().unwrap_or("").trim_matches(['[', ']']);
    host == "localhost" || host.ends_with(".localhost") || host.parse::<std::net::IpAddr>().is_ok_and(|ip| ip.is_loopback())
}

/// A warning if the token goes over a network that others can read.
pub fn warning(server: &Url) -> Option<String> {
    (server.scheme() == "http" && !is_here(server))
        .then(|| format!("Warning: {} has no encryption, so others in the network can read the token.", shown(server)))
}

pub fn shown(server: &Url) -> String {
    server.as_str().trim_end_matches('/').to_string()
}

pub struct Config {
    pub server: Url,
    pub token: Token,
    /// Where the token came from, for messages.
    pub source: &'static str,
    /// The file that has the token, if others on this computer can read it.
    pub open_file: Option<PathBuf>,
    /// The address did not come from the file, whose address got its warning in `margin login`.
    pub new_server: bool,
}

type Env<'a> = &'a dyn Fn(&str) -> Option<String>;

/// A flag wins over a variable, and a variable over the file.
pub fn resolve(server: Option<&str>, token_file: Option<&str>, env: Env, path: Option<&Path>) -> Result<Config, String> {
    let given = server.map(str::to_string).or_else(|| env("MARGIN_SERVER"));
    let given = given.map(|s| server_address(&s)).transpose()?;
    let (token, mut source) = match token_file {
        Some(path) => (Some(Token::read(path)?), "--token-file"),
        None => {
            (env("MARGIN_API_TOKEN").map(|t| Token::new(&t).map_err(|e| format!("MARGIN_API_TOKEN: {e}"))).transpose()?, "MARGIN_API_TOKEN")
        }
    };
    let mut open_file = None;
    let (new_server, no_login) = (given.is_some(), "Run margin login first, or set MARGIN_SERVER and MARGIN_API_TOKEN.");
    let (server, token) = match (given, token) {
        (Some(server), Some(token)) => (server, token),
        (given, token) => {
            let (stored, stored_token) = path.map(login_of).transpose()?.flatten().ok_or_else(|| {
                format!("The tool does not know {} yet. {no_login}", if given.is_some() { "a token" } else { "your server" })
            })?;
            let server = given.unwrap_or_else(|| stored.clone());
            // A token must not go to another server than the one it was stored for.
            let token = match token {
                Some(token) => token,
                None if server == stored => {
                    source = "the config file";
                    open_file = path.filter(|p| is_open(p)).map(Path::to_path_buf);
                    stored_token
                }
                None => {
                    return Err(format!(
                        "The stored token is for {}, not for {}. Give the other one with --token-file or MARGIN_API_TOKEN.",
                        shown(&stored),
                        shown(&server)
                    ))
                }
            };
            (server, token)
        }
    };
    Ok(Config { server, token, source, open_file, new_server })
}

#[cfg(unix)]
fn is_open(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|m| std::os::unix::fs::PermissionsExt::mode(&m.permissions()) & 0o044 != 0)
}

/// Windows has no such mode. The file has the permissions of the user's folder.
#[cfg(not(unix))]
fn is_open(_: &Path) -> bool {
    false
}

/// The file of `margin login`. `MARGIN_CONFIG_DIR` is the folder itself.
pub fn file(env: Env, windows: bool) -> Option<PathBuf> {
    let folder = |name: &str| env(name).map(PathBuf::from).filter(|p| p.is_absolute());
    let dir = match env("MARGIN_CONFIG_DIR") {
        Some(dir) => PathBuf::from(dir),
        None if windows => folder("APPDATA")?.join("margin"),
        None => folder("XDG_CONFIG_HOME").or_else(|| Some(folder("HOME")?.join(".config")))?.join("margin"),
    };
    Some(dir.join("config.toml"))
}

/// What the settings file has.
#[derive(Default)]
struct Stored {
    server: Option<Url>,
    token: Option<Token>,
    organize_command: Option<String>,
}

/// The address and the token of the file. Nothing if there is no file.
fn login_of(path: &Path) -> Result<Option<(Url, Token)>, String> {
    match read_file(path)? {
        None => Ok(None),
        Some(Stored { server: Some(server), token: Some(token), .. }) => Ok(Some((server, token))),
        Some(_) => Err(format!("{} has no server or no token. Run margin login again.", one_line(&path.display().to_string()))),
    }
}

/// The program that `margin organize run` asks, if the file names one.
pub fn organize_command(path: &Path) -> Result<Option<String>, String> {
    Ok(read_file(path)?.and_then(|stored| stored.organize_command))
}

/// Nothing if there is no file. The file has a few lines of TOML and no more, so this reads only that. No message shows a
/// line of the file, because it can be the one with the token.
fn read_file(path: &Path) -> Result<Option<Stored>, String> {
    let name = one_line(&path.display().to_string());
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("Cannot read {name}: {e}")),
    };
    let mut stored = Stored::default();
    for (i, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let wrong = || format!("Line {} of {name} is not server = \"...\", token = \"...\" or organize_command = \"...\".", i + 1);
        let (key, value) = line.split_once('=').ok_or_else(wrong)?;
        let value = value.trim();
        let quote = value.chars().next().filter(|c| matches!(c, '"' | '\'')).ok_or_else(wrong)?;
        let (value, rest) = value[1..].split_once(quote).filter(|(v, _)| !v.contains('\\')).ok_or_else(wrong)?;
        if !rest.trim().is_empty() && !rest.trim().starts_with('#') {
            return Err(wrong());
        }
        match key.trim() {
            "server" => stored.server = Some(server_address(value).map_err(|e| format!("{name}: {e}"))?),
            "token" => stored.token = Some(Token::new(value).map_err(|e| format!("{name}: {e}"))?),
            "organize_command" => stored.organize_command = Some(value.to_string()).filter(|v| !v.is_empty()),
            _ => return Err(wrong()),
        }
    }
    Ok(Some(stored))
}

/// Makes a folder that only the user can open, if it is not there.
pub fn make_folder(dir: &Path) -> std::io::Result<()> {
    let mut folders = fs::DirBuilder::new();
    folders.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut folders, 0o700);
    folders.create(dir)
}

/// Only the user can read the file, from its first moment on. The command for `margin organize run` stays in it.
pub fn write_file(path: &Path, server: &Url, token: &Token) -> std::io::Result<()> {
    let dir = path.parent().unwrap_or(Path::new("."));
    make_folder(dir)?;
    let command = organize_command(path)
        .ok()
        .flatten()
        .map_or(String::new(), |c| format!("organize_command = {0}{c}{0}\n", if c.contains('"') { '\'' } else { '"' }));
    // A new file that takes the place of the old one: that one can be open to others.
    let new = dir.join(format!(".config-{}.tmp", std::process::id()));
    let _ = fs::remove_file(&new);
    let mut options = fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    // A quote in an address is `%22` or not possible, and a token with one is refused here.
    if token.0.contains(['"', '\\']) {
        return Err(std::io::Error::other("this is not a token of Margin"));
    }
    let mut file = options.open(&new)?;
    let text = format!(
        "# Written by margin login. The token opens your library: keep this file to yourself.\nserver = \"{}\"\ntoken = \"{}\"\n{command}",
        shown(server),
        token.0
    );
    let done = file.write_all(text.as_bytes()).and_then(|()| file.sync_all()).and_then(|()| fs::rename(&new, path));
    if done.is_err() {
        let _ = fs::remove_file(&new);
    }
    done
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("margin-cli-config-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    fn env<'a>(values: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| values.iter().find(|(n, _)| *n == name).map(|(_, v)| v.to_string())
    }

    #[test]
    fn a_flag_then_a_variable_then_the_file() {
        let dir = temp("order");
        let path = dir.join("config.toml");
        let none = env(&[]);
        assert!(resolve(None, None, &none, Some(&path)).is_err());
        write_file(&path, &server_address("https://file.test").unwrap(), &Token::new("file").unwrap()).unwrap();
        let token_file = dir.join("token");
        fs::write(&token_file, "flag\nmore\n").unwrap();
        let token_file = token_file.to_str();
        let both = [("MARGIN_SERVER", "https://env.test"), ("MARGIN_API_TOKEN", "env")];
        let get = |server, token, values: &[(&str, &str)]| {
            resolve(server, token, &env(values), Some(&path)).map(|c| (shown(&c.server), c.token.0, c.new_server, c.source))
        };
        assert_eq!(get(None, None, &[]).unwrap(), ("https://file.test".into(), "file".into(), false, "the config file"));
        assert_eq!(get(None, None, &both).unwrap(), ("https://env.test".into(), "env".into(), true, "MARGIN_API_TOKEN"));
        assert_eq!(
            get(Some("https://flag.test/"), token_file, &both).unwrap(),
            ("https://flag.test".into(), "flag".into(), true, "--token-file")
        );
        assert_eq!(get(None, token_file, &both[..1]).unwrap(), ("https://env.test".into(), "flag".into(), true, "--token-file"));
        assert_eq!(get(None, None, &both[1..]).unwrap(), ("https://file.test".into(), "env".into(), false, "MARGIN_API_TOKEN"));
        // The old name of the setup token of the server means nothing here.
        assert!(get(None, None, &[("MARGIN_SERVER", "https://env.test"), ("MARGIN_TOKEN", "env")]).is_err());
        // The token of the file goes only to the server of the file.
        assert_eq!(get(Some("https://file.test"), None, &[]).unwrap().1, "file");
        let e = get(Some("https://other.test"), None, &[]).err().unwrap();
        assert!(e.contains("https://file.test") && e.contains("https://other.test"), "{e}");
        assert!(get(None, None, &both[..1]).is_err());
        fs::remove_dir_all(dir).unwrap();
    }

    // On Windows, `/h` is not a whole path.
    #[cfg(unix)]
    #[test]
    fn where_the_file_is() {
        let at = |values: &[(&str, &str)], windows| file(&env(values), windows).map(|p| p.to_string_lossy().replace('\\', "/"));
        assert_eq!(at(&[("HOME", "/h")], false).unwrap(), "/h/.config/margin/config.toml");
        assert_eq!(at(&[("HOME", "/h"), ("XDG_CONFIG_HOME", "/x")], false).unwrap(), "/x/margin/config.toml");
        assert_eq!(at(&[("HOME", "/h"), ("XDG_CONFIG_HOME", "not/absolute")], false).unwrap(), "/h/.config/margin/config.toml");
        assert_eq!(at(&[("HOME", "/h"), ("APPDATA", "/a")], true).unwrap(), "/a/margin/config.toml");
        assert_eq!(at(&[("HOME", "/h"), ("MARGIN_CONFIG_DIR", "/m")], false).unwrap(), "/m/config.toml");
        assert_eq!(at(&[], false), None);
    }

    #[test]
    fn a_file_with_a_mistake_does_not_show_its_lines() {
        let dir = temp("mistake");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        for text in [
            "token = margin_secret",
            "token = \"margin_secret",
            "margin_secret",
            "server = \"https://a.test\"\ntoken = \"margin_secret\" x",
            "tokens = \"margin_secret\"",
            "token = \"margin_secret\"",
            "server = \"margin_secret\"",
        ] {
            fs::write(&path, text).unwrap();
            let e = login_of(&path).err().unwrap();
            assert!(!e.contains("secret"), "{text}: {e}");
        }
        fs::write(&path, "\u{20}# mine\n\nserver='https://a.test/m/' # here\r\n token = \"t\"\r\n").unwrap();
        let (server, token) = login_of(&path).unwrap().unwrap();
        assert_eq!((shown(&server), token.0), ("https://a.test/m".into(), "t".into()));
        // With the program for `organize run`, which stays after another login.
        fs::write(&path, "organize_command = '/a b/\"c\"'").unwrap();
        assert!(login_of(&path).is_err());
        write_file(&path, &server, &Token::new("new").unwrap()).unwrap();
        assert_eq!(
            (organize_command(&path).unwrap().unwrap(), login_of(&path).unwrap().unwrap().1 .0),
            ("/a b/\"c\"".into(), "new".into())
        );
        fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn only_the_user_can_read_the_file() {
        use std::os::unix::fs::PermissionsExt;
        let dir = temp("mode");
        let path = dir.join("config.toml");
        fs::create_dir_all(&dir).unwrap();
        fs::write(&path, "old").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        write_file(&path, &server_address("https://a.test").unwrap(), &Token::new("t").unwrap()).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(fs::read_dir(&dir).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn addresses() {
        for bad in [
            "margin.example.com",
            "ftp://a.test",
            "file:///etc",
            "https://",
            "https://u:p@a.test",
            "https://a.test/?a=1",
            "https://a.test/#x",
            "",
        ] {
            assert!(server_address(bad).is_err(), "{bad}");
        }
        let warned = |a: &str| warning(&server_address(a).unwrap()).is_some();
        for safe in
            ["https://a.test", "http://localhost:7879", "http://127.0.0.1", "http://127.1.2.3:1", "http://[::1]:80", "http://m.localhost"]
        {
            assert!(!warned(safe), "{safe}");
        }
        for open in ["http://a.test", "http://192.168.1.4:3030", "http://localhost.a.test", "http://[::2]"] {
            assert!(warned(open), "{open}");
        }
    }
}
