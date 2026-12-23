//! Optional release channel. No built-in account or remote; explicit owner-pinned
//! manifest and artifact URLs. Android, not a zip signature, validates the application.
use std::io::{self, Read, Write};
use url::Url;

pub const MAX_JSON: u64 = 64 * 1024;
pub const MAX_APK: u64 = 96 * 1024 * 1024;
#[derive(Clone, Debug)]
pub struct Release {
    pub name: String,
    pub url: Url,
}

pub fn endpoint(raw: &str) -> Result<Url, &'static str> {
    let url = Url::parse(raw).map_err(|_| "неверный адрес")?;
    if url.scheme() != "https"
        || url.host().is_none()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
    {
        return Err("нужен HTTPS-адрес без логина и фрагмента");
    }
    Ok(url)
}

/// A partially configured build is deliberately equivalent to an unconfigured one.
pub fn owner_endpoints(manifest: Option<&str>, apk: Option<&str>) -> Option<(Url, Url)> {
    Some((endpoint(manifest?).ok()?, endpoint(apk?).ok()?))
}

pub fn release(json: &[u8], current: i64, pinned: &Url) -> Result<Option<Release>, &'static str> {
    let value: serde_json::Value = serde_json::from_slice(json).map_err(|_| "неверный JSON")?;
    let code = value["versionCode"]
        .as_i64()
        .filter(|n| (1..=i32::MAX as i64).contains(n))
        .ok_or("неверный versionCode")?;
    let name = value["versionName"]
        .as_str()
        .filter(|n| {
            !n.trim().is_empty() && n.chars().count() <= 64 && !n.chars().any(char::is_control)
        })
        .ok_or("неверная версия")?;
    let url = endpoint(value["apkUrl"].as_str().ok_or("нет apkUrl")?)?;
    if &url != pinned {
        return Err("APK не из настроенного канала");
    }
    Ok((code > current).then(|| Release {
        name: name.into(),
        url,
    }))
}

/// Never copies more than the configured maximum, even without Content-Length.
pub fn copy_bounded(mut source: impl Read, mut dest: impl Write, limit: u64) -> io::Result<u64> {
    let n = io::copy(&mut (&mut source).take(limit), &mut dest)?;
    if n == limit && source.read(&mut [0])? > 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "превышен размер файла",
        ));
    }
    Ok(n)
}

pub fn get(url: &Url, seconds: u64) -> Result<ureq::Response, &'static str> {
    let response = ureq::AgentBuilder::new()
        .redirects(0)
        .timeout(std::time::Duration::from_secs(seconds))
        .build()
        .get(url.as_str())
        .call()
        .map_err(|_| "нет ответа сервера")?;
    if response.status() != 200 {
        return Err("требуется прямой ответ HTTP 200");
    }
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn pin() -> Url {
        endpoint("https://example.test/a.apk").unwrap()
    }
    fn doc(code: &str, url: &str) -> Vec<u8> {
        format!(r#"{{"versionCode":{code},"versionName":"1.2","apkUrl":"{url}"}}"#).into_bytes()
    }
    #[test]
    fn release_channel_requires_two_explicit_valid_pins() {
        let manifest = Some("https://owner.example/releases.json");
        let apk = Some("https://owner.example/app.apk");
        for (m, a) in [(None, None), (manifest, None), (None, apk),
                       (Some(""), apk), (manifest, Some("http://owner.example/app.apk"))] {
            assert!(owner_endpoints(m, a).is_none());
        }
        let (m, a) = owner_endpoints(manifest, apk).unwrap();
        assert_eq!(Some(m.as_str()), manifest);
        assert_eq!(Some(a.as_str()), apk);
    }
    #[test]
    fn exact_pin_only() {
        let p = pin();
        assert!(release(&doc("5", p.as_str()), 4, &p).unwrap().is_some());
        assert!(release(&doc("5", "https://example.test/b.apk"), 4, &p).is_err());
    }
    #[test]
    fn version_validation() {
        let p = pin();
        for c in ["null", "0", "-1", "1.5", "2147483648"] {
            assert!(release(&doc(c, p.as_str()), 4, &p).is_err());
        }
        assert!(release(&doc("4", p.as_str()), 4, &p).unwrap().is_none());
    }
    #[test]
    fn rejects_plaintext_and_credentials() {
        for url in [
            "",
            "http://host/t",
            "file:///tmp/x",
            "https://a:b@host/t",
            "https://host/t#f",
        ] {
            assert!(endpoint(url).is_err());
        }
    }
    #[test]
    fn size_boundary() {
        for n in [0, 2, 3, 4, 10] {
            let mut out = Vec::new();
            let bytes = vec![7u8; n];
            let r = copy_bounded(&bytes[..], &mut out, 3);
            assert_eq!(r.is_ok(), n <= 3);
            assert_eq!(out.len(), n.min(3));
        }
    }
}
