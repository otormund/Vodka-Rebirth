use super::*;
use ring::signature::{Ed25519KeyPair, KeyPair};
use serde_json::{Value, json};

const TAG: &str = "v0.0.2";

#[test]
fn unconfigured_channel_fails_before_constructing_a_network_client() {
    // Once a real release key is pinned this test remains offline. It only
    // exercises entry points if the build's reviewed trust root is absent.
    if pinned_key().is_err() {
        for error in [check_authenticated().unwrap_err().to_string(), previous_authenticated().unwrap_err().to_string(), confirm_authenticated(TAG, &"0".repeat(64)).unwrap_err().to_string()] {
            assert!(error.contains("signing key is configured"), "{error}");
        }
    }
}

fn fixture(tag: &str) -> Value {
    let url = format!("https://github.com/{REPOSITORY}/releases");
    json!({
        "tag_name": tag, "draft": false, "prerelease": false,
        "name": null, "body": null, "html_url": format!("{url}/tag/{tag}"),
        "assets": [
            {"name": ZIP_NAME, "size": 1234, "state": "uploaded", "browser_download_url": format!("{url}/download/{tag}/{ZIP_NAME}")},
            {"name": MANIFEST_NAME, "size": 512, "state": "uploaded", "browser_download_url": format!("{url}/download/{tag}/{MANIFEST_NAME}")},
            {"name": SIGNATURE_NAME, "size": 64, "state": "uploaded", "browser_download_url": format!("{url}/download/{tag}/{SIGNATURE_NAME}")},
        ]
    })
}

fn parse(value: &Value, expected: Option<&str>) -> Result<Release> { parse_release(&serde_json::to_vec(value)?, expected) }

#[test]
fn metadata_and_asset_urls_are_exactly_the_rebirth_github_repository() {
    assert_eq!(metadata_url(MetadataRequest::Latest).unwrap().as_str(), "https://api.github.com/repos/otormund/Vodka-Rebirth/releases/latest");
    assert_eq!(metadata_url(MetadataRequest::Tag(TAG)).unwrap().as_str(), "https://api.github.com/repos/otormund/Vodka-Rebirth/releases/tags/v0.0.2");
    assert_eq!(metadata_url(MetadataRequest::History).unwrap().as_str(), "https://api.github.com/repos/otormund/Vodka-Rebirth/releases?per_page=20&page=1");
    assert_eq!(asset_url(TAG, ZIP_NAME).unwrap().as_str(), "https://github.com/otormund/Vodka-Rebirth/releases/download/v0.0.2/vodka-rebirth-win64.zip");
    for tag in ["v0.0.2/../v0.0.3", "v0.0.2?x=1", "v0.0.2-beta.1", "v0.0.02"] {
        assert!(metadata_url(MetadataRequest::Tag(tag)).is_err()); assert!(asset_url(tag, ZIP_NAME).is_err());
    }
    for name in ["vodka-win64.zip", "SHA256SUMS.txt", "../rebirth-update.sig", "https://other.example/x", "REBIRTH-UPDATE.JSON"] {
        assert!(asset_url(TAG, name).is_err());
    }
}

#[test]
fn only_one_exact_github_asset_redirect_is_eligible_never_metadata_or_mirrors() {
    let asset = asset_url(TAG, ZIP_NAME).unwrap();
    let cdn = Url::parse("https://release-assets.githubusercontent.com/github-production-release-asset/123/12345678-abcd-4321-abcd-123456789012?sp=r&jwt=fixture").unwrap();
    assert!(allowed_asset_redirect(&asset, &cdn));
    assert!(!allowed_asset_redirect(&metadata_url(MetadataRequest::Latest).unwrap(), &cdn));
    assert!(!allowed_asset_redirect(&cdn, &cdn));
    let other = Url::parse("https://github.com/skuza-oss/vodka/releases/download/v0.0.2/vodka-rebirth-win64.zip").unwrap();
    assert!(!allowed_asset_redirect(&other, &cdn));
    for url in [
        "https://git.gtahub.st/skuza/vodka/releases/download/v0.0.2/vodka-win64.zip",
        "https://objects.githubusercontent.com/github-production-release-asset/123/opaque?token=fixture",
        "http://release-assets.githubusercontent.com/github-production-release-asset/123/opaque?token=fixture",
        "https://release-assets.githubusercontent.com.evil.example/github-production-release-asset/123/opaque?token=fixture",
        "https://name@release-assets.githubusercontent.com/github-production-release-asset/123/opaque?token=fixture",
        "https://release-assets.githubusercontent.com:8443/github-production-release-asset/123/opaque?token=fixture",
        "https://release-assets.githubusercontent.com/other/123/opaque?token=fixture",
        "https://release-assets.githubusercontent.com/github-production-release-asset/123/opaque",
        "https://release-assets.githubusercontent.com/github-production-release-asset/123/opaque?token=fixture#frag",
    ] { assert!(!allowed_asset_redirect(&asset, &Url::parse(url).unwrap()), "{url}"); }
}

#[test]
fn release_metadata_refuses_ambiguous_mislabeled_incomplete_or_foreign_assets() {
    let good = fixture(TAG);
    let release = parse(&good, Some(TAG)).unwrap();
    assert_eq!((&release.tag[..], &release.name[..], &release.notes[..]), (TAG, TAG, ""));
    assert_eq!(release.archive.size, 1234);
    assert!(parse(&good, Some("v0.0.3")).is_err());
    for flag in ["draft", "prerelease"] { let mut bad = good.clone(); bad[flag] = json!(true); assert!(parse(&bad, None).is_err()); }
    for replacement in ["https://git.gtahub.st/skuza/vodka/releases/tag/v0.0.2", "https://github.com/other/Vodka-Rebirth/releases/tag/v0.0.2"] {
        let mut bad = good.clone(); bad["html_url"] = json!(replacement); assert!(parse(&bad, None).is_err());
    }
    for replacement in ["https://github.com/otormund/Vodka-Rebirth/releases/download/v0.0.3/vodka-rebirth-win64.zip", "https://git.gtahub.st/x", "https://github.com/otormund/Vodka-Rebirth/releases/download/v0.0.2/vodka-rebirth-win64.zip?token=bad"] {
        let mut bad = good.clone(); bad["assets"][0]["browser_download_url"] = json!(replacement); assert!(parse(&bad, None).is_err());
    }
    for (index, size) in [(0, MAX_RELEASE_ZIP + 1), (1, MANIFEST_LIMIT + 1), (2, 63), (2, 65), (0, 0)] {
        let mut bad = good.clone(); bad["assets"][index]["size"] = json!(size); assert!(parse(&bad, None).is_err());
    }
    let mut bad = good.clone(); bad["assets"][0]["state"] = json!("new"); assert!(parse(&bad, None).is_err());
    let mut bad = good.clone(); bad["assets"].as_array_mut().unwrap().pop(); assert!(parse(&bad, None).is_err());
    let mut bad = good.clone(); let mut duplicate = bad["assets"][0].clone(); duplicate["name"] = json!("VODKA-REBIRTH-WIN64.ZIP");
    bad["assets"].as_array_mut().unwrap().push(duplicate); assert!(parse(&bad, None).is_err());
}

#[test]
fn empty_public_release_feed_does_not_claim_up_to_date_or_follow_redirects() {
    use reqwest::StatusCode;
    assert!(metadata_status(StatusCode::OK, MetadataRequest::Latest).is_ok());
    let error = metadata_status(StatusCode::NOT_FOUND, MetadataRequest::Latest).unwrap_err().to_string();
    assert!(error.contains("No published"), "{error}");
    for status in [StatusCode::FOUND, StatusCode::MOVED_PERMANENTLY, StatusCode::TOO_MANY_REQUESTS, StatusCode::FORBIDDEN] {
        assert!(metadata_status(status, MetadataRequest::Latest).is_err());
    }
}

#[test]
fn history_is_bounded_and_orders_only_eligible_rebirth_versions() {
    let mut rows = vec![fixture("v0.0.1"), fixture("v0.0.2"), fixture("v0.0.10"), fixture("v0.0.20"), fixture("v0.0.0"), fixture("v0.0.11-beta.1")];
    let mut malformed = fixture("v0.0.3"); malformed["assets"].as_array_mut().unwrap().pop(); rows.push(malformed);
    let history = parse_history(&serde_json::to_vec(&rows).unwrap(), "0.0.20").unwrap();
    assert_eq!(history.iter().map(|r| r.tag.as_str()).collect::<Vec<_>>(), ["v0.0.10", "v0.0.2", "v0.0.1"]);
    rows.push(fixture("v0.0.2")); assert!(parse_history(&serde_json::to_vec(&rows).unwrap(), "0.0.20").is_err());
    let many: Vec<_> = (1..=20).map(|n| fixture(&format!("v0.0.{n}"))).collect();
    assert_eq!(parse_history(&serde_json::to_vec(&many).unwrap(), "0.0.21").unwrap().len(), HISTORY_LIMIT);
}

#[test]
fn check_authenticates_only_small_assets_and_binds_explicit_confirmation() {
    // The archive is not fetched during a check, nor is an unauthenticated
    // candidate reported. A deterministic fixture-only key signs metadata.
    let digest = |path: &str| FileDigest { path: path.into(), size: 123, sha256: "1".repeat(64) };
    let files = ["vodka.exe", LAUNCHER_NAME, "LICENSE", "README.md", "CHANGELOG.md",
        "licenses/Archivo-OFL.txt", "licenses/D3D12MA-LICENSE.txt", "licenses/D3D12MA-NOTICES.txt",
        "licenses/NIS-LICENSE.txt", "licenses/VI-Ultrawide-CREDITS.txt", "shader-replace/0123456789abcdef.pixel.dxil"]
        .into_iter().map(digest).collect();
    let manifest = Manifest { schema: 1, product: PRODUCT.into(), repository: REPOSITORY.into(), target: TARGET.into(), tag: TAG.into(), build_id: "abcdef123456-20261225000000".into(), archive: FileDigest { path: ZIP_NAME.into(), size: 1234, sha256: "2".repeat(64) }, files };
    let raw = serde_json::to_vec(&manifest).unwrap();
    let pair = Ed25519KeyPair::from_seed_unchecked(&[7; 32]).unwrap();
    let key = pair.public_key().as_ref().try_into().unwrap();
    let sig = pair.sign(&raw).as_ref().to_vec();
    let mut metadata = fixture(TAG); metadata["assets"][1]["size"] = json!(raw.len());
    let release = parse(&metadata, Some(TAG)).unwrap();
    let mut calls = Vec::new();
    let accepted = verify_release(release.clone(), &key, |asset| {
        calls.push(asset.name.clone());
        match asset.name.as_str() { MANIFEST_NAME => Ok(raw.clone()), SIGNATURE_NAME => Ok(sig.clone()), _ => panic!("archive fetched before approval") }
    }).unwrap();
    assert_eq!(calls, [MANIFEST_NAME, SIGNATURE_NAME]);
    let info = accepted.info();
    let digest = format!("{:x}", Sha256::digest(&raw));
    assert_eq!(info.tag.as_deref(), Some(TAG));
    assert_eq!(info.manifest_sha256.as_deref(), Some(digest.as_str()));
    let wire = serde_json::to_value(&info).unwrap();
    assert_eq!(wire["tag"], TAG);
    assert_eq!(wire["manifestSha256"], digest);
    assert_eq!(wire["source"], "api.github.com");
    assert_eq!(info.update_available, is_newer(CURRENT_VERSION, "0.0.2"));
    assert!(confirmed(&accepted, TAG, &digest).is_ok());
    assert!(confirmed(&accepted, "v0.0.3", &digest).is_err());
    assert!(confirmed(&accepted, TAG, &"0".repeat(64)).is_err());
    assert!(verify_release(release, &key, |asset| match asset.name.as_str() {
        MANIFEST_NAME => Ok(raw.clone()), SIGNATURE_NAME => Ok(vec![0; 64]), _ => panic!("archive fetched")
    }).is_err());
}
