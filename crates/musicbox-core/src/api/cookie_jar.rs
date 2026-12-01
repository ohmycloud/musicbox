use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::RwLock;
use std::time::{SystemTime, UNIX_EPOCH};

use reqwest::cookie::CookieStore;
use reqwest::header::HeaderValue;
use tempfile::NamedTempFile;
use url::Url;

use crate::error::Result;

#[derive(Debug, Clone)]
pub struct StoredCookie {
    pub domain: String,
    pub include_subdomains: bool,
    pub path: String,
    pub secure: bool,
    pub expires: Option<i64>,
    pub name: String,
    pub value: String,
}

impl StoredCookie {
    pub fn is_expired(&self) -> bool {
        let Some(exp) = self.expires else {
            return false;
        };
        if exp == 0 {
            return false;
        }
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs() as i64)
            .unwrap_or(0);
        exp <= now
    }

    pub fn matches_domain(&self, host: &str) -> bool {
        let dom = self.domain.trim_start_matches('.').to_ascii_lowercase();
        let h = host.to_ascii_lowercase();
        if dom.is_empty() {
            return true;
        }
        h == dom || h.ends_with(&format!(".{dom}"))
    }
}

/// Netscape/Mozilla `cookie.txt` compatible jar implementing `reqwest::cookie::CookieStore`.
#[derive(Debug)]
pub struct MozillaCookieJar {
    path: PathBuf,
    cookies: RwLock<BTreeMap<String, StoredCookie>>,
}

impl MozillaCookieJar {
    pub fn load(path: impl AsRef<Path>) -> Self {
        let path = path.as_ref().to_path_buf();
        let jar = Self {
            path,
            cookies: RwLock::new(BTreeMap::new()),
        };
        jar.reload();
        jar
    }

    pub fn reload(&self) {
        let Ok(content) = fs::read_to_string(&self.path) else {
            return;
        };
        let mut map = BTreeMap::new();
        for line in content.lines() {
            let trimmed = line.trim();
            if trimmed.is_empty() || (trimmed.starts_with('#') && !trimmed.starts_with("#HttpOnly_"))
            {
                continue;
            }
            let raw = trimmed.strip_prefix("#HttpOnly_").unwrap_or(trimmed);
            let parts: Vec<&str> = raw.split('\t').collect();
            if parts.len() < 7 {
                continue;
            }
            let domain = parts[0].to_owned();
            let include_subdomains = parts[1].eq_ignore_ascii_case("TRUE");
            let path = parts[2].to_owned();
            let secure = parts[3].eq_ignore_ascii_case("TRUE");
            let expires = parts[4].parse::<i64>().ok().filter(|&v| v > 0);
            let name = parts[5].to_owned();
            let value = parts[6].to_owned();
            map.insert(
                name.clone(),
                StoredCookie {
                    domain,
                    include_subdomains,
                    path,
                    secure,
                    expires,
                    name,
                    value,
                },
            );
        }
        if let Ok(mut guard) = self.cookies.write() {
            *guard = map;
        }
    }

    pub fn save(&self) -> Result<()> {
        let Some(parent) = self.path.parent() else {
            return Ok(());
        };
        fs::create_dir_all(parent)?;
        let mut out = String::from("# Netscape HTTP Cookie File\n# http://curl.haxx.se/rfc/cookie_spec.html\n# This is a generated file!  Do not edit.\n\n");
        if let Ok(guard) = self.cookies.read() {
            for c in guard.values() {
                let inc = if c.include_subdomains { "TRUE" } else { "FALSE" };
                let sec = if c.secure { "TRUE" } else { "FALSE" };
                let exp = c.expires.map(|e| e.to_string()).unwrap_or_default();
                out.push_str(&format!(
                    "{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                    c.domain, inc, c.path, sec, exp, c.name, c.value
                ));
            }
        }
        let mut tmp = NamedTempFile::new_in(parent)?;
        std::io::Write::write_all(&mut tmp, out.as_bytes())?;
        tmp.persist(&self.path).map_err(|e| e.error)?;
        Ok(())
    }

    pub fn get(&self, name: &str) -> Option<String> {
        self.cookies
            .read()
            .ok()
            .and_then(|g| g.get(name).map(|c| c.value.clone()))
    }

    pub fn set(&self, name: impl Into<String>, value: impl Into<String>) {
        let name = name.into();
        let value = value.into();
        if let Ok(mut guard) = self.cookies.write() {
            guard.insert(
                name.clone(),
                StoredCookie {
                    domain: "music.163.com".into(),
                    include_subdomains: false,
                    path: "/".into(),
                    secure: false,
                    expires: None,
                    name,
                    value,
                },
            );
        }
    }

    pub fn clear(&self) {
        if let Ok(mut guard) = self.cookies.write() {
            guard.clear();
        }
    }

    pub fn has_any_expired(&self) -> bool {
        self.cookies
            .read()
            .ok()
            .map(|g| g.values().any(StoredCookie::is_expired))
            .unwrap_or(false)
    }

    /// Parses a multi-cookie `Set-Cookie` style string returned in QR login `cookie` field.
    pub fn apply_cookie_string(&self, cookie_text: &str) {
        let ignored = [
            "path",
            "domain",
            "expires",
            "max-age",
            "secure",
            "httponly",
            "samesite",
            "version",
            "comment",
        ];
        // Split on `;;` or `;` / `,` carefully; NetEase separates multiple Set-Cookie entries with `;;` or `; `
        for part in cookie_text.split(';') {
            let trimmed = part.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some((k, v)) = trimmed.split_once('=') {
                let key = k.trim();
                let val = v.trim();
                if key.is_empty() || val.is_empty() {
                    continue;
                }
                if ignored.contains(&key.to_ascii_lowercase().as_str()) {
                    continue;
                }
                self.set(key, val);
            }
        }
    }

    fn ingest_set_cookie(&self, header_str: &str, default_domain: &str) {
        let mut parts = header_str.split(';');
        let Some(first) = parts.next() else {
            return;
        };
        let Some((name, value)) = first.trim().split_once('=') else {
            return;
        };
        let name = name.trim();
        let value = value.trim();
        if name.is_empty() {
            return;
        }
        let mut domain = default_domain.to_owned();
        let mut path = "/".to_owned();
        let mut secure = false;
        let mut expires: Option<i64> = None;

        for attr in parts {
            let attr = attr.trim();
            if attr.eq_ignore_ascii_case("secure") {
                secure = true;
            } else if let Some((k, v)) = attr.split_once('=') {
                match k.trim().to_ascii_lowercase().as_str() {
                    "domain" => domain = v.trim().to_owned(),
                    "path" => path = v.trim().to_owned(),
                    "max-age" => {
                        if let Ok(delta) = v.trim().parse::<i64>() {
                            let now = SystemTime::now()
                                .duration_since(UNIX_EPOCH)
                                .map(|d| d.as_secs() as i64)
                                .unwrap_or(0);
                            expires = Some(now + delta);
                        }
                    }
                    _ => {}
                }
            }
        }

        if let Ok(mut guard) = self.cookies.write() {
            if value.is_empty() {
                guard.remove(name);
            } else {
                guard.insert(
                    name.to_owned(),
                    StoredCookie {
                        include_subdomains: domain.starts_with('.'),
                        domain,
                        path,
                        secure,
                        expires,
                        name: name.to_owned(),
                        value: value.to_owned(),
                    },
                );
            }
        }
    }
}

impl CookieStore for MozillaCookieJar {
    fn set_cookies(&self, cookie_headers: &mut dyn Iterator<Item = &HeaderValue>, url: &Url) {
        let default_domain = url.host_str().unwrap_or("music.163.com");
        for hv in cookie_headers {
            if let Ok(s) = hv.to_str() {
                self.ingest_set_cookie(s, default_domain);
            }
        }
    }

    fn cookies(&self, url: &Url) -> Option<HeaderValue> {
        let host = url.host_str().unwrap_or("");
        let guard = self.cookies.read().ok()?;
        let pairs: Vec<String> = guard
            .values()
            .filter(|c| !c.is_expired() && c.matches_domain(host))
            .map(|c| format!("{}={}", c.name, c.value))
            .collect();
        if pairs.is_empty() {
            None
        } else {
            HeaderValue::from_str(&pairs.join("; ")).ok()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cookie_jar_save_and_reload() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("cookie.txt");
        let jar = MozillaCookieJar::load(&path);
        jar.set("MUSIC_U", "abc123");
        jar.set("__csrf", "tok456");
        jar.save().unwrap();

        let jar2 = MozillaCookieJar::load(&path);
        assert_eq!(jar2.get("MUSIC_U").as_deref(), Some("abc123"));
        assert_eq!(jar2.get("__csrf").as_deref(), Some("tok456"));
    }

    #[test]
    fn test_apply_cookie_string() {
        let dir = tempfile::tempdir().unwrap();
        let jar = MozillaCookieJar::load(dir.path().join("c.txt"));
        jar.apply_cookie_string("MUSIC_U=xyz; Path=/; HttpOnly;; __csrf=tok; Max-Age=100");
        assert_eq!(jar.get("MUSIC_U").as_deref(), Some("xyz"));
        assert_eq!(jar.get("__csrf").as_deref(), Some("tok"));
    }
}
