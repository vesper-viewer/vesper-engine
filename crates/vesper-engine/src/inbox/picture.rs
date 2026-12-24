// SPDX-License-Identifier: MPL-2.0
use super::{Uuid, agni_origin, child, endpoint, field, login};
use roxmltree::{Document, Node};
use std::time::Duration;

const MAX_BYTES: u64 = 2 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);
const ASSET_ORIGIN: &str = "https://asset-cdn.glb.agni.lindenlab.com";
const REQUEST: &str = "<llsd><array><string>AgentProfile</string><string>GetTexture</string><string>ViewerAsset</string></array></llsd>";

pub(crate) struct Source {
    origin: String,
    seed: String,
}

fn sl_image(body: &str, avatar: Uuid) -> Option<Uuid> {
    let doc = Document::parse(body).ok()?;
    let map = child(doc.root_element(), "map")?;
    let uuid = |key| {
        let value = field(map, key)?;
        if !(value.has_tag_name("uuid") || value.has_tag_name("string"))
            || value.first_element_child().is_some()
        {
            return None;
        }
        Uuid::parse_str(value.text()?).ok()
    };
    if uuid("id")? != avatar {
        return None;
    }
    uuid("sl_image_id").filter(|id| !id.is_nil())
}

impl Source {
    pub fn new(origin: &str, seed: &str) -> Option<Self> {
        super::validate_seed(origin, seed)?;
        Some(Self {
            origin: origin.to_owned(),
            seed: seed.to_owned(),
        })
    }

    fn profile_url(&self, map: Node, avatar: Uuid) -> Option<String> {
        let cap = field(map, "AgentProfile")?;
        if !cap.has_tag_name("uri") && !cap.has_tag_name("string") {
            return None;
        }
        let url = cap.text()?;
        if agni_origin(&self.seed).is_some() {
            agni_origin(url)?;
        } else {
            endpoint(url, &self.origin)?;
        }
        Some(format!("{}/{avatar}", url.trim_end_matches('/')))
    }

    fn thumbnail(&self, image: Uuid) -> String {
        let origin = if agni_origin(&self.seed).is_some() {
            "https://picture-service.secondlife.com"
        } else {
            &self.origin
        };
        format!("{origin}/{image}/100x100.jpg")
    }

    fn texture_url(&self, map: Node) -> Option<String> {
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

    pub fn load(
        &self,
        avatar: Uuid,
        current: impl Fn() -> bool,
        legacy: impl FnOnce() -> Option<Uuid>,
    ) -> Option<Vec<u8>> {
        if !current() {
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
        let doc = Document::parse(&body).ok()?;
        let map = child(doc.root_element(), "map")?;
        if !current() {
            return None;
        }
        let modern = map
            .children()
            .any(|n| n.has_tag_name("key") && n.text() == Some("AgentProfile"));
        let request = if modern {
            let mut profile = agent
                .get(self.profile_url(map, avatar)?)
                .config()
                .timeout_global(Some(TIMEOUT))
                .build()
                .header("accept", "application/llsd+xml")
                .call()
                .ok()?;
            if profile.status() != 200 {
                return None;
            }
            let xml = profile
                .body_mut()
                .with_config()
                .limit(512 * 1024)
                .read_to_string()
                .ok()?;
            let image = sl_image(&xml, avatar)?;
            agent
                .get(self.thumbnail(image))
                .header("accept", "image/jpeg")
        } else {
            let url = self.texture_url(map)?;
            let image = legacy().filter(|id| !id.is_nil())?;
            agent
                .get(url)
                .query("texture_id", image.to_string())
                .header("accept", "image/x-j2c")
        };
        if !current() {
            return None;
        }
        let mut response = request
            .config()
            .timeout_global(Some(TIMEOUT))
            .build()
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
        if modern {
            return bytes.starts_with(&[0xff, 0xd8, 0xff]).then_some(bytes);
        }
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
    use super::*;

    impl Source {
        fn asset(&self, body: &str) -> Option<String> {
            let doc = Document::parse(body).ok()?;
            self.texture_url(child(doc.root_element(), "map")?)
        }
    }

    fn cap(key: &str, url: &str) -> String {
        format!("<llsd><map><key>{key}</key><uri>{url}</uri></map></llsd>")
    }

    #[test]
    fn only_an_agni_profile_can_select_the_fixed_thumbnail_service() {
        let origin = "https://simhost-test.agni.secondlife.io:12043";
        let grid = Source::new(origin, &format!("{origin}/cap/seed")).unwrap();
        let local = Source::new("https://127.0.0.1:9443", "https://127.0.0.1:9443/seed").unwrap();
        let avatar = Uuid::from_u128(4);
        let image = Uuid::from_u128(7);
        let url = |source: &Source, cap_url| {
            let xml = cap("AgentProfile", cap_url);
            let doc = Document::parse(&xml).unwrap();
            source.profile_url(child(doc.root_element(), "map").unwrap(), avatar)
        };
        let sim = "https://sim1234.agni.lindenlab.com:12043/cap/profile";
        assert_eq!(url(&grid, sim), Some(format!("{sim}/{avatar}")));
        assert_eq!(
            grid.thumbnail(image),
            format!("https://picture-service.secondlife.com/{image}/100x100.jpg")
        );
        assert_eq!(
            local.thumbnail(image),
            format!("https://127.0.0.1:9443/{image}/100x100.jpg")
        );
        assert!(url(&local, sim).is_none());
        for denied in [
            "https://127.0.0.1:9443/profile",
            "https://picture-service.secondlife.com/profile",
            "https://asset-cdn.glb.agni.lindenlab.com/",
            "https://sim1234.agni.lindenlab.com.invalid/cap",
            "https://sim1234.agni.lindenlab.com/cap?extra",
            "http://sim1234.agni.lindenlab.com/cap",
        ] {
            assert!(url(&grid, denied).is_none());
        }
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
            assert!(source.asset(&cap("ViewerAsset", root)).as_deref() == Some(cdn));
        }
        assert!(source.asset(&cap("GetTexture", sim)).as_deref() == Some(sim));
        assert!(source.asset(&cap("GetDisplayNames", sim)).is_none());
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
            assert!(source.asset(&cap("GetTexture", url)).is_none());
        }
        let fixture = Source::new("https://127.0.0.1:9443", "https://127.0.0.1:9443/seed").unwrap();
        for url in [cdn, sim, "https://127.0.0.1:9444/image"] {
            assert!(fixture.asset(&cap("ViewerAsset", url)).is_none());
        }
    }
}
