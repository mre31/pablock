//! Offscreen renders of the main screens (wgpu, no window).
//! Run: `PABLOCK_SNAPSHOT_DIR=/some/dir cargo test --bin pablock snapshots -- --ignored --nocapture`

use std::path::{Path, PathBuf};

use egui_kittest::Harness;
use pablock::vault::Vault;

use super::app::{PablockApp, TestScreen};
use super::theme;

fn demo_vault(root: &Path) -> Vault {
    // SAFETY: tests in this module run single-threaded (see `snapshots` below).
    unsafe {
        std::env::set_var("PABLOCK_KDF_FAST", "1");
    }
    let vault_path = root.join("vault.json");
    let mut v = Vault::create(&vault_path, "correct horse battery").unwrap();

    // a project that exists on disk with a git remote
    let web = root.join("code/acme-web");
    std::fs::create_dir_all(web.join(".git")).unwrap();
    std::fs::create_dir_all(web.join("apps/api")).unwrap();
    std::fs::write(
        web.join(".git/config"),
        "[remote \"origin\"]\n\turl = git@github.com:acme/web.git\n",
    )
    .unwrap();
    std::fs::write(
        web.join(".env"),
        "# Database\nDATABASE_URL=postgres://app:s3cret@db.internal:5432/acme\nREDIS_URL=redis://cache:6379\n\n# Payments\nSTRIPE_SECRET_KEY=sk_live_51H8xQ2abc\nSTRIPE_WEBHOOK_SECRET=whsec_9f8a7b6c\nNEXT_PUBLIC_API_URL=https://api.acme.dev\nSENTRY_DSN=\n",
    )
    .unwrap();
    std::fs::write(web.join("apps/api/.env.local"), "JWT_SECRET=dev-only\nPORT=4000\n").unwrap();
    std::fs::write(web.join(".env.production"), "NODE_ENV=production\n").unwrap();
    std::fs::create_dir_all(web.join("public")).unwrap();
    std::fs::write(
        web.join("public/favicon.svg"),
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32"><rect width="32" height="32" rx="7" fill="#0070f3"/><path d="M9 22 16 9l7 13z" fill="#fff"/></svg>"##,
    )
    .unwrap();
    let id = pablock::project::save_dir_to_vault(&mut v, &web, None, Some(&[".env".into(), "apps/api/.env.local".into()])).unwrap();
    // make history + a modified-on-disk state
    v.set_file(&id, ".env", "DATABASE_URL=postgres://old\nSTRIPE_SECRET_KEY=sk_test_old\n").unwrap();
    v.set_file(
        &id,
        ".env",
        &std::fs::read_to_string(web.join(".env")).unwrap(),
    )
    .unwrap();
    std::fs::write(web.join("apps/api/.env.local"), "JWT_SECRET=dev-only\nPORT=4001\n").unwrap();

    // projects that are no longer on disk
    for (name, remote, body) in [
        ("billing-service", "github.com/acme/billing", "STRIPE_KEY=sk_live_x\nDB_URL=postgres://b\n"),
        ("landing", "gitlab.com/acme/landing", "PLAUSIBLE_DOMAIN=acme.dev\n"),
        ("mobile-app", "github.com/acme/mobile", "EXPO_TOKEN=abc\nAPI_URL=https://api\nSENTRY=1\n"),
    ] {
        let pid = v.create_project(name).unwrap();
        v.update_project(&pid, pablock::vault::ProjectPatch { remotes: Some(vec![remote.into()]), ..Default::default() }).unwrap();
        v.set_file(&pid, ".env", body).unwrap();
    }
    // icons for the other projects: a dark transparent SVG logo and an opaque PNG
    use base64::Engine;
    let b64 = |b: &[u8]| base64::engine::general_purpose::STANDARD.encode(b);
    let dark_svg = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24"><circle cx="12" cy="12" r="9" fill="#111"/><circle cx="12" cy="12" r="4" fill="#fff"/></svg>"##;
    let mut png = Vec::new();
    let img = image::RgbaImage::from_fn(64, 64, |x, y| image::Rgba([(x * 4) as u8, 120, (y * 4) as u8, 255]));
    image::DynamicImage::ImageRgba8(img).write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png).unwrap();
    for (name, mime, data, src) in [
        ("landing", "image/svg+xml", b64(dark_svg), "public/logo.svg"),
        ("billing-service", "image/png", b64(&png), "custom"),
    ] {
        let pid = v.find(name).unwrap().id.clone();
        v.project_mut(&pid).unwrap().icon =
            Some(pablock::model::ProjectIcon { mime: mime.into(), data, source: src.into() });
    }
    v.save().unwrap();
    v
}

fn out_dir() -> PathBuf {
    std::env::var_os("PABLOCK_SNAPSHOT_DIR").map(PathBuf::from).unwrap_or_else(|| std::env::temp_dir().join("pablock-snapshots"))
}

fn shoot(name: &str, dark: bool, screen: TestScreen, vault: Option<Vault>) {
    let theme_ = if dark { egui::Theme::Dark } else { egui::Theme::Light };
    let mut vault = vault;
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1180.0, 760.0))
        .with_pixels_per_point(1.5)
        .with_theme(theme_)
        .with_accessibility_check(false)
        .wgpu()
        .build_eframe(|cc| {
            theme::install_fonts(&cc.egui_ctx);
            theme::apply(&cc.egui_ctx);
            cc.egui_ctx.set_theme(theme_);
            PablockApp::for_test(&cc.egui_ctx, vault.take(), screen)
        });
    harness.run_steps(6);
    let img = harness.render().expect("render");
    let dir = out_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(format!("{name}.png"));
    img.save(&path).unwrap();
    println!("wrote {}", path.display());
}

#[test]
#[ignore = "renders PNGs; run explicitly"]
fn snapshots() {
    let tmp = tempfile::tempdir().unwrap();
    // SAFETY: single test, no concurrent env access.
    unsafe {
        std::env::set_var("PABLOCK_VAULT", tmp.path().join("vault.json"));
        std::env::set_var("HOME", tmp.path());
    }
    shoot("01-setup-dark", true, TestScreen::Setup, None);
    let v = demo_vault(tmp.path());
    drop(v);
    shoot("02-unlock-dark", true, TestScreen::Locked, None);
    let open = || Vault::open(&tmp.path().join("vault.json"), "correct horse battery").unwrap();
    shoot("03-main-dark", true, TestScreen::Main, Some(open()));
    shoot("04-main-light", false, TestScreen::Main, Some(open()));
    shoot("05-raw-dark", true, TestScreen::Raw, Some(open()));
    shoot("06-restore-dark", true, TestScreen::Restore, Some(open()));
    shoot("11-clone-dark", true, TestScreen::Clone, Some(open()));
    shoot("07-settings-tab-light", false, TestScreen::ProjectSettings, Some(open()));
    shoot("08-history-dark", true, TestScreen::History, Some(open()));
    shoot("10-import-light", false, TestScreen::Import, Some(open()));
    shoot("09-empty-light", false, TestScreen::Empty, Some(Vault::create(&tmp.path().join("empty.json"), "pw-pw-pw-pw").unwrap()));
}
