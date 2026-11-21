use crate::merge::Envelope;
use anyhow::{Context, Result, bail, ensure};
use chrono::Utc;
use hmac::{Hmac, Mac};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use url::Url;

#[derive(Clone, Deserialize)]
pub struct Config {
    pub endpoint: String,
    #[serde(default)]
    pub bucket: String,
    #[serde(default = "prefix")]
    pub prefix: String,
    #[serde(default = "direct")]
    pub direct: bool,
    #[serde(default)]
    pub access_key: String,
    #[serde(default)]
    pub secret: String,
}
fn prefix() -> String {
    "vocaloom/sync/v2".into()
}
fn direct() -> bool {
    true
}
pub fn digest(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}
fn hmac(key: &[u8], data: &str) -> Vec<u8> {
    let mut h = Hmac::<Sha256>::new_from_slice(key).expect("HMAC accepts any key length");
    h.update(data.as_bytes());
    h.finalize().into_bytes().to_vec()
}
impl Config {
    pub fn url(&self, name: &str) -> Result<Url> {
        let mut url = Url::parse(&self.endpoint)?;
        ensure!(
            url.scheme() == "https"
                && url.host_str().is_some()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "需要 HTTPS 存储地址"
        );
        let mut path = url
            .path_segments_mut()
            .map_err(|_| anyhow::anyhow!("无效路径"))?;
        path.pop_if_empty();
        let bucket = self.direct.then_some(self.bucket.as_str()).into_iter();
        for s in bucket
            .chain(self.prefix.split('/').filter(|s| !s.is_empty()))
            .chain([name])
        {
            ensure!(
                !s.is_empty()
                    && s != "."
                    && s != ".."
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-_.~".contains(&b)),
                "无效对象路径"
            );
            path.push(s);
        }
        drop(path);
        Ok(url)
    }
    pub fn headers(
        &self,
        url: &Url,
        method: &str,
        data: &[u8],
        mut h: BTreeMap<String, String>,
        stamp: &str,
    ) -> Result<BTreeMap<String, String>> {
        if !self.direct {
            if !self.secret.is_empty() {
                h.insert("authorization".into(), format!("Bearer {}", self.secret));
            }
            return Ok(h);
        }
        ensure!(
            !self.access_key.is_empty() && !self.secret.is_empty(),
            "缺少 R2 凭据"
        );
        let mut host = url.host_str().context("缺少主机名")?.to_owned();
        if let Some(p) = url.port() {
            host.push_str(&format!(":{p}"));
        }
        h.insert("host".into(), host);
        h.insert("x-amz-content-sha256".into(), digest(data));
        h.insert("x-amz-date".into(), stamp.into());
        let keys = h.keys().cloned().collect::<Vec<_>>().join(";");
        let headers = h
            .iter()
            .map(|(k, v)| format!("{k}:{v}\n"))
            .collect::<String>();
        let canonical = format!(
            "{method}\n{}\n\n{headers}\n{keys}\n{}",
            url.path(),
            digest(data)
        );
        let day = &stamp[..8];
        let scope = format!("{day}/auto/s3/aws4_request");
        let key = hmac(
            &hmac(
                &hmac(
                    &hmac(format!("AWS4{}", self.secret).as_bytes(), day),
                    "auto",
                ),
                "s3",
            ),
            "aws4_request",
        );
        let sig = hex::encode(hmac(
            &key,
            &format!(
                "AWS4-HMAC-SHA256\n{stamp}\n{scope}\n{}",
                digest(canonical.as_bytes())
            ),
        ));
        h.insert(
            "authorization".into(),
            format!(
                "AWS4-HMAC-SHA256 Credential={}/{scope}, SignedHeaders={keys}, Signature={sig}",
                self.access_key
            ),
        );
        Ok(h)
    }
    fn request(
        &self,
        name: &str,
        method: &str,
        data: &[u8],
        h: BTreeMap<String, String>,
    ) -> Result<ureq::Request> {
        let url = self.url(name)?;
        let stamp = Utc::now().format("%Y%m%dT%H%M%SZ").to_string();
        let mut req = ureq::AgentBuilder::new()
            .redirects(0)
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .request(method, url.as_str());
        for (key, value) in self.headers(&url, method, data, h, &stamp)? {
            req = req.set(&key, &value);
        }
        Ok(req)
    }
    pub fn get(&self, name: &str) -> Result<(Envelope, Option<String>)> {
        match self.request(name, "GET", &[], BTreeMap::new())?.call() {
            Err(ureq::Error::Status(404, _)) => Ok((Envelope::default(), None)),
            Ok(resp) if resp.status() == 200 => {
                let tag = resp
                    .header("ETag")
                    .filter(|s| s.starts_with('"') && s.ends_with('"'))
                    .context("响应缺少强 ETag")?
                    .to_owned();
                let env: Envelope = serde_json::from_reader(resp.into_reader())?;
                env.validate()?;
                Ok((env, Some(tag)))
            }
            Ok(resp) => bail!("GET HTTP {}", resp.status()),
            Err(e) => Err(e.into()),
        }
    }
    pub fn legacy_seed(&self, name: &str) -> Result<Envelope> {
        if self.prefix != "vocaloom/sync/v2" {
            return Ok(Envelope::default());
        }
        let mut old = self.clone();
        old.prefix = "vocaloom/sync/v1".into();
        #[derive(Deserialize)]
        #[serde(rename_all = "camelCase")]
        struct Legacy {
            schema_version: u32,
            items: crate::merge::Rows,
            tombstones: BTreeMap<String, String>,
        }
        match old.request(name, "GET", &[], BTreeMap::new())?.call() {
            Err(ureq::Error::Status(404, _)) => Ok(Envelope::default()),
            Ok(resp) if resp.status() == 200 => {
                let seed: Legacy = serde_json::from_reader(resp.into_reader())?;
                ensure!(seed.schema_version == 1, "旧信封的版本不匹配");
                let mut out = Envelope::default();
                let stamp = crate::merge::Revision {
                    counter: 1,
                    device: "v1-import".into(),
                };
                out.tombstones = seed
                    .tombstones
                    .into_keys()
                    .map(|k| (k, stamp.clone()))
                    .collect();
                for row in seed.items {
                    let id = crate::merge::id(&row)?.to_owned();
                    if out.tombstones.contains_key(&id) {
                        out.conflicts.entry(id).or_default().push(row);
                    } else {
                        out.item_meta.insert(id, stamp.clone());
                        out.items.push(row);
                    }
                }
                out.validate()?;
                Ok(out)
            }
            Ok(resp) => bail!("旧版对象 GET HTTP {}", resp.status()),
            Err(e) => Err(e.into()),
        }
    }
    pub fn put(&self, name: &str, env: &Envelope, etag: Option<&str>) -> Result<bool> {
        let bytes = serde_json::to_vec(env)?;
        let mut h = BTreeMap::new();
        match etag {
            Some(t) => h.insert("if-match".into(), t.into()),
            None => h.insert("if-none-match".into(), "*".into()),
        };
        match self.request(name, "PUT", &bytes, h)?.send_bytes(&bytes) {
            Err(ureq::Error::Status(412, _)) => Ok(false),
            Ok(r) if (200..300).contains(&r.status()) => Ok(true),
            Ok(r) => bail!("PUT HTTP {}", r.status()),
            Err(e) => Err(e.into()),
        }
    }
}
