// SPDX-License-Identifier: MPL-2.0
use super::{Uuid, agni_origin, child, endpoint, field, login};
use roxmltree::Document;
use std::time::Duration;

const MAX_BYTES: u64 = 2 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);
const ASSET_ORIGIN: &str = "https://asset-cdn.glb.agni.lindenlab.com";
const REQUEST: &str =
    "<llsd><array><string>GetTexture</string><string>ViewerAsset</string></array></llsd>";

pub(crate) struct Source {
    origin: String,
    seed: String,
}

impl Source {
    pub fn new(origin: &str, seed: &str) -> Option<Self> {
        super::validate_seed(origin, seed)?;
        Some(Self {
            origin: origin.to_owned(),
            seed: seed.to_owned(),
        })
    }

    fn texture_url(&self, body: &str) -> Option<String> {
        let doc = Document::parse(body).ok()?;
        let map = child(doc.root_element(), "map")?;
        let agni = agni_origin(&self.seed).is_some();
        for key in ["GetTexture", "ViewerAsset"] {
            let Some(url) = field(map, key)
                .filter(|n| n.has_tag_name("string") || n.has_tag_name("uri"))
                .and_then(|n| n.text())
            else {
                continue;
            };
            if agni {
                if agni_origin(url).is_some() {
                    return Some(format!("{}/", url.trim_end_matches('/')));
                }
                // An empty path and the default port spell the same HTTPS root.
                let origin = url.strip_suffix('/').unwrap_or(url);
                let origin = origin.strip_suffix(":443").unwrap_or(origin);
                if origin.eq_ignore_ascii_case(ASSET_ORIGIN) {
                    return Some(format!("{ASSET_ORIGIN}/"));
                }
            } else if endpoint(url, &self.origin).is_some() {
                return Some(url.to_owned());
            }
        }
        None
    }

    pub fn load(&self, image: Uuid, current: impl Fn() -> bool) -> Option<Vec<u8>> {
        if image.is_nil() || !current() {
            return None;
        }
        let agent = login::agent(self.origin.split_once("://")?.0).ok()?;
        let mut response = agent
            .post(&self.seed)
            .config()
            .timeout_global(Some(TIMEOUT))
            .build()
            .content_type("application/llsd+xml")
            .header("accept", "application/llsd+xml")
            .send(REQUEST)
            .ok()?;
        if response.status() != 200 {
            return None;
        }
        let body = response
            .body_mut()
            .with_config()
            .limit(64 * 1024)
            .read_to_string()
            .ok()?;
        let url = self.texture_url(&body)?;
        if !current() {
            return None;
        }
        let mut response = agent
            .get(url)
            .config()
            .timeout_global(Some(TIMEOUT))
            .build()
            .query("texture_id", image.to_string())
            .header("accept", "image/x-j2c")
            .call()
            .ok()?;
        if response.status() != 200 {
            return None;
        }
        let bytes = response
            .body_mut()
            .with_config()
            .limit(MAX_BYTES)
            .read_to_vec()
            .ok()?;
        // ImageIO does the actual decode and downsampling in the app.
        if bytes.starts_with(&[0xff, 0x4f, 0xff, 0x51])
            || bytes.starts_with(b"\0\0\0\x0cjP  \r\n\x87\n")
        {
            Some(bytes)
        } else {
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::Source;

    fn cap(key: &str, url: &str) -> String {
        format!("<llsd><map><key>{key}</key><uri>{url}</uri></map></llsd>")
    }

    #[test]
    fn only_a_valid_grid_seed_can_delegate_to_the_image_service() {
        let origin = "https://simhost-test.agni.secondlife.io:12043";
        let seed = format!("{origin}/cap/seed");
        let source = Source::new(origin, &seed).unwrap();
        let cdn = "https://asset-cdn.glb.agni.lindenlab.com/";
        let sim = "https://sim1234.agni.lindenlab.com:12043/cap/asset/";
        for root in [
            cdn,
            "https://asset-cdn.glb.agni.lindenlab.com",
            "https://asset-cdn.glb.agni.lindenlab.com:443",
            "https://ASSET-CDN.glb.agni.lindenlab.com:443/",
        ] {
            assert!(source.texture_url(&cap("ViewerAsset", root)).as_deref() == Some(cdn));
        }
        assert!(source.texture_url(&cap("GetTexture", sim)).as_deref() == Some(sim));
        assert!(source.texture_url(&cap("GetDisplayNames", sim)).is_none());
        assert!(Source::new(origin, cdn).is_none());
        assert!(Source::new("https://127.0.0.1:9443", &seed).is_none());
        for url in [
            "http://asset-cdn.glb.agni.lindenlab.com/",
            "https://asset-cdn.glb.agni.lindenlab.com:8443/",
            "https://asset-cdn.glb.agni.lindenlab.com//",
            "https://asset-cdn.glb.agni.lindenlab.com/asset",
            "https://asset-cdn.glb.agni.lindenlab.com:443/#other",
            "https://asset-cdn.glb.agni.lindenlab.com.invalid/",
            "https://asset-cdn.glb.agni.lindenlab.com@other.invalid/",
            "https://asset-cdn.glb.agni.lindenlab.com/?texture_id=other",
            "https://simhost-test.agni.secondlife.io:12043/cap/asset?extra",
            "https://127.0.0.1:9443/image",
        ] {
            assert!(source.texture_url(&cap("GetTexture", url)).is_none());
        }
        let fixture = Source::new("https://127.0.0.1:9443", "https://127.0.0.1:9443/seed").unwrap();
        for url in [cdn, sim, "https://127.0.0.1:9444/image"] {
            assert!(fixture.texture_url(&cap("ViewerAsset", url)).is_none());
        }
    }
}
