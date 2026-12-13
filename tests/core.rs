//! Integration tests for the pablock core library.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Once;

use pablock::envparse::parse_env;
use pablock::project::{
    FileStatus, SyncState, detect_project, find_root, normalize_remote, read_git_remote, restore_to_dir,
    save_dir_to_vault, scan_env_files, sync_status,
};
use pablock::vault::{ProjectPatch, Vault, validate_rel_path};
use pablock::{Error, EnvFile};
use tempfile::TempDir;

const PW: &str = "correct horse battery";

fn fast_kdf() {
    static ONCE: Once = Once::new();
    // SAFETY: executed exactly once, before any test in this binary reads the
    // environment through pablock (every test calls this first).
    ONCE.call_once(|| unsafe { std::env::set_var("PABLOCK_KDF_FAST", "1") });
}

fn new_vault() -> (TempDir, PathBuf, Vault) {
    fast_kdf();
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("store").join("vault.json");
    let v = Vault::create(&path, PW).unwrap();
    (tmp, path, v)
}

fn write(path: &Path, content: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, content).unwrap();
}

fn fake_repo(dir: &Path, url: &str) {
    write(
        &dir.join(".git/config"),
        &format!(
            "[core]\n\trepositoryformatversion = 0\n[remote \"upstream\"]\n\turl = https://example.com/other/repo.git\n\
             [remote \"origin\"]\n\turl = {url}\n\tfetch = +refs/heads/*:refs/remotes/origin/*\n"
        ),
    );
}

#[test]
fn create_open_round_trip() {
    let (_t, path, mut v) = new_vault();
    let id = v.create_project("web").unwrap();
    v.set_file(&id, ".env", "A=1\n").unwrap();
    v.set_auto_lock(5);
    v.save().unwrap();

    let v2 = Vault::open(&path, PW).unwrap();
    let p = v2.find("WEB").expect("case-insensitive name lookup");
    assert_eq!(p.id, id);
    assert_eq!(p.files[0].content, "A=1\n");
    assert_eq!(v2.settings().auto_lock_minutes, 5);

    let raw: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(raw["format"], "pablock-vault");
    assert_eq!(raw["version"], 1);
    assert_eq!(raw["cipher"], "xchacha20poly1305");
    assert_eq!(raw["kdf"]["alg"], "argon2id");
    assert_eq!(raw["kdf"]["m_kib"], 1024);
    assert!(!fs::read_to_string(&path).unwrap().contains("A=1"));
}

#[test]
fn create_twice_and_missing_vault() {
    let (_t, path, _v) = new_vault();
    assert!(matches!(Vault::create(&path, PW), Err(Error::Exists(_))));
    let missing = path.with_file_name("nope.json");
    assert!(matches!(Vault::open(&missing, PW), Err(Error::NoVault(_))));
}

#[cfg(unix)]
#[test]
fn permissions_and_backup() {
    use std::os::unix::fs::PermissionsExt;
    let (_t, path, mut v) = new_vault();
    let mode = |p: &Path| fs::metadata(p).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode(&path), 0o600);
    assert_eq!(mode(path.parent().unwrap()), 0o700);
    let first = fs::read(&path).unwrap();
    v.create_project("x").unwrap();
    v.save().unwrap();
    let bak = path.with_file_name("vault.json.bak");
    assert_eq!(fs::read(&bak).unwrap(), first);
    assert_eq!(mode(&bak), 0o600);
    assert!(!path.with_file_name("vault.json.tmp").exists());
}

#[test]
fn wrong_password_is_bad_password() {
    let (_t, path, _v) = new_vault();
    assert!(matches!(Vault::open(&path, "not the password"), Err(Error::BadPassword)));
}

#[test]
fn tampered_ciphertext_is_bad_password() {
    let (_t, path, _v) = new_vault();
    let mut doc: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let ct = doc["ct"].as_str().unwrap().to_string();
    // flip one base64 character in the middle
    let mut chars: Vec<char> = ct.chars().collect();
    let i = chars.len() / 2;
    chars[i] = if chars[i] == 'A' { 'B' } else { 'A' };
    doc["ct"] = serde_json::Value::String(chars.into_iter().collect());
    fs::write(&path, serde_json::to_vec(&doc).unwrap()).unwrap();
    assert!(matches!(Vault::open(&path, PW), Err(Error::BadPassword)));
}

#[test]
fn garbage_file_is_corrupt() {
    let (_t, path, _v) = new_vault();
    fs::write(&path, b"{ not json").unwrap();
    assert!(matches!(Vault::open(&path, PW), Err(Error::Corrupt(_))));
}

#[test]
fn history_on_set_file() {
    let (_t, _p, mut v) = new_vault();
    let id = v.create_project("h").unwrap();
    v.set_file(&id, ".env", "V=0").unwrap();
    let t0 = v.project(&id).unwrap().files[0].updated_at;
    v.set_file(&id, ".env", "V=0").unwrap();
    let f = &v.project(&id).unwrap().files[0];
    assert!(f.history.is_empty(), "same content is a no-op");
    assert_eq!(f.updated_at, t0);

    for i in 1..=25 {
        v.set_file(&id, ".env", &format!("V={i}")).unwrap();
    }
    let f: &EnvFile = &v.project(&id).unwrap().files[0];
    assert_eq!(f.content, "V=25");
    assert_eq!(f.history.len(), 20);
    assert_eq!(f.history[0].content, "V=24", "newest first");
    assert_eq!(f.history[19].content, "V=5");

    v.restore_version(&id, ".env", 3).unwrap(); // V=21
    let f = &v.project(&id).unwrap().files[0];
    assert_eq!(f.content, "V=21");
    assert_eq!(f.history[0].content, "V=25");
    assert!(matches!(v.restore_version(&id, ".env", 99), Err(Error::NotFound(_))));
}

#[test]
fn file_crud_and_validation() {
    let (_t, _p, mut v) = new_vault();
    assert!(matches!(v.create_project("  "), Err(Error::Invalid(_))));
    let id = v.create_project("p").unwrap();
    for bad in ["", "/etc/passwd", "../x", "a/../../x", "a\\b", "C:/x", "a//b", "./.env", "a\0b"] {
        assert!(matches!(v.set_file(&id, bad, "x"), Err(Error::Invalid(_))), "{bad:?} must be rejected");
        assert!(validate_rel_path(bad).is_err());
    }
    v.set_file(&id, "b/.env", "B").unwrap();
    v.set_file(&id, ".env", "A").unwrap();
    let paths: Vec<_> = v.project(&id).unwrap().files.iter().map(|f| f.path.clone()).collect();
    assert_eq!(paths, [".env", "b/.env"], "sorted by path");
    v.rename_file(&id, "b/.env", "a/.env").unwrap();
    assert!(matches!(v.rename_file(&id, "a/.env", ".env"), Err(Error::Invalid(_))));
    v.delete_file(&id, ".env").unwrap();
    assert!(matches!(v.delete_file(&id, ".env"), Err(Error::NotFound(_))));
    v.update_project(
        &id,
        ProjectPatch {
            name: Some("renamed".into()),
            remotes: Some(vec!["git@GitHub.com:Acme/Web.git".into(), "https://github.com/Acme/Web".into()]),
            notes: Some("hello".into()),
            ..Default::default()
        },
    )
    .unwrap();
    let p = v.find("renamed").unwrap();
    assert_eq!(p.remotes, ["github.com/Acme/Web"]);
    assert_eq!(p.notes, "hello");
    let id2 = p.id.clone();
    v.delete_project(&id2).unwrap();
    assert!(v.summaries().is_empty());
}

#[test]
fn remote_normalization() {
    let cases = [
        ("https://github.com/A/b.git", "github.com/A/b"),
        ("git@github.com:A/b.git", "github.com/A/b"),
        ("ssh://git@github.com:22/A/b", "github.com/A/b"),
        ("https://user:tok@gitlab.com/x/y/", "gitlab.com/x/y"),
        ("HTTPS://GitHub.COM/Acme/Web", "github.com/Acme/Web"),
        ("git://example.org/team/repo.git/", "example.org/team/repo"),
        ("github.com/acme/web", "github.com/acme/web"),
        ("  https://bitbucket.org/a/b.git \n", "bitbucket.org/a/b"),
    ];
    for (input, want) in cases {
        assert_eq!(normalize_remote(input), want, "input {input:?}");
        assert_eq!(normalize_remote(want), want, "idempotent for {want:?}");
    }
}

#[test]
fn scan_rules() {
    let t = TempDir::new().unwrap();
    let r = t.path();
    write(&r.join(".env"), "A=1");
    write(&r.join(".env.local"), "B=2");
    write(&r.join("prod.env"), "C=3");
    write(&r.join("apps/web/.env.local"), "D=4");
    write(&r.join("a/b/c/d/.env"), "DEPTH4=1");
    write(&r.join("a/b/c/d/e/.env"), "DEPTH5=1");
    write(&r.join(".env.example"), "X=");
    write(&r.join(".env.sample"), "X=");
    write(&r.join(".env.template"), "X=");
    write(&r.join(".env.dist"), "X=");
    write(&r.join(".env.defaults"), "X=");
    write(&r.join("config.example.env"), "X=");
    write(&r.join("node_modules/pkg/.env"), "X=");
    write(&r.join("target/.env"), "X=");
    write(&r.join(".envrc"), "use nix");
    write(&r.join("README.md"), "hi");
    fs::write(r.join(".env.big"), vec![b'a'; 1024 * 1024 + 1]).unwrap();
    fs::write(r.join(".env.bin"), [0xff, 0xfe, 0x00]).unwrap();
    let names: Vec<_> = scan_env_files(r).into_iter().map(|f| f.path).collect();
    assert_eq!(names, [".env", ".env.local", "a/b/c/d/.env", "apps/web/.env.local", "prod.env"]);
}

#[test]
fn find_root_and_git_remote() {
    let t = TempDir::new().unwrap();
    let repo = t.path().join("repo");
    fake_repo(&repo, "git@github.com:Acme/Web.git");
    fs::create_dir_all(repo.join("apps/web")).unwrap();
    assert_eq!(find_root(&repo.join("apps/web")), fs::canonicalize(&repo).unwrap());
    assert_eq!(read_git_remote(&repo).as_deref(), Some("github.com/Acme/Web"));

    // linked worktree: `.git` file → gitdir with commondir
    let wt = t.path().join("wt");
    fs::create_dir_all(&wt).unwrap();
    fs::create_dir_all(repo.join(".git/worktrees/wt")).unwrap();
    fs::write(repo.join(".git/worktrees/wt/commondir"), "../..\n").unwrap();
    fs::write(wt.join(".git"), format!("gitdir: {}\n", repo.join(".git/worktrees/wt").display())).unwrap();
    assert_eq!(read_git_remote(&wt).as_deref(), Some("github.com/Acme/Web"));

    // submodule: relative gitdir with its own config
    let sub = repo.join("libs/sub");
    fs::create_dir_all(&sub).unwrap();
    write(&repo.join(".git/modules/sub/config"), "[remote \"origin\"]\n\turl = https://gitlab.com/x/sub.git\n");
    fs::write(sub.join(".git"), "gitdir: ../../.git/modules/sub\n").unwrap();
    assert_eq!(read_git_remote(&sub).as_deref(), Some("gitlab.com/x/sub"));
    assert_eq!(find_root(&sub), fs::canonicalize(&sub).unwrap());

    // only non-origin remote → first one
    let other = t.path().join("other");
    write(&other.join(".git/config"), "[remote \"fork\"]\n  url = https://github.com/me/fork\n");
    assert_eq!(read_git_remote(&other).as_deref(), Some("github.com/me/fork"));

    let plain = t.path().join("plain");
    fs::create_dir_all(&plain).unwrap();
    assert_eq!(read_git_remote(&plain), None);
}

#[test]
fn find_project_for_dir_by_remote_and_path() {
    let (t, _p, mut v) = new_vault();
    let repo = t.path().join("clone1");
    fake_repo(&repo, "https://github.com/Acme/Web.git");
    write(&repo.join(".env"), "K=1");
    let id = save_dir_to_vault(&mut v, &repo, None, None).unwrap();
    let p = v.project(&id).unwrap();
    assert_eq!(p.name, "clone1");
    assert_eq!(p.remotes, ["github.com/Acme/Web"]);

    // a fresh clone somewhere else with the scp-style URL matches by remote
    let clone2 = t.path().join("elsewhere/web");
    fake_repo(&clone2, "git@github.com:Acme/Web.git");
    fs::create_dir_all(clone2.join("src")).unwrap();
    assert_eq!(v.find_project_for_dir(&clone2.join("src")), Some(id.clone()));

    // no git: matched by remembered path
    let plain = t.path().join("plain");
    write(&plain.join(".env"), "P=1");
    let pid = save_dir_to_vault(&mut v, &plain, None, None).unwrap();
    assert_ne!(pid, id);
    assert_eq!(v.find_project_for_dir(&plain), Some(pid));
    assert_eq!(v.find_project_for_dir(t.path()), None);

    // same folder name, different repo → unique project name
    let dup = t.path().join("x/clone1");
    fake_repo(&dup, "https://github.com/Other/thing");
    write(&dup.join(".env"), "Z=1");
    let did = save_dir_to_vault(&mut v, &dup, None, None).unwrap();
    assert_eq!(v.project(&did).unwrap().name, "clone1-2");
}

#[test]
fn save_dir_only_and_detect() {
    let (t, _p, mut v) = new_vault();
    let repo = t.path().join("r");
    fake_repo(&repo, "https://github.com/a/r");
    write(&repo.join(".env"), "A=1");
    write(&repo.join(".env.local"), "B=1");
    write(&repo.join(".env.example"), "A=");
    let det = detect_project(&repo.join(".git")).unwrap();
    assert_eq!(det.files.len(), 2);
    assert_eq!(det.remote.as_deref(), Some("github.com/a/r"));
    let only = vec![".env.local".to_string(), ".env.example".to_string()];
    let id = save_dir_to_vault(&mut v, &repo, None, Some(&only)).unwrap();
    let paths: Vec<_> = v.project(&id).unwrap().files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(paths, [".env.example", ".env.local"], "explicit --only may include templates");
    let missing = vec!["nope.env".to_string()];
    assert!(matches!(save_dir_to_vault(&mut v, &repo, Some(&id), Some(&missing)), Err(Error::NotFound(_))));
}

#[test]
fn sync_status_all_states() {
    let (t, _p, mut v) = new_vault();
    let root = t.path().join("proj");
    write(&root.join(".env"), "SAME=1");
    write(&root.join(".env.local"), "CHANGED=old");
    write(&root.join(".env.test"), "NEW=1");
    let id = v.create_project("proj").unwrap();
    v.set_file(&id, ".env", "SAME=1").unwrap();
    v.set_file(&id, ".env.local", "CHANGED=new").unwrap();
    v.set_file(&id, "api/.env", "GONE=1").unwrap();
    let st = sync_status(v.project(&id), &root);
    let want = [
        (".env", SyncState::Synced),
        (".env.local", SyncState::Modified),
        (".env.test", SyncState::Untracked),
        ("api/.env", SyncState::MissingLocal),
    ];
    let want: Vec<FileStatus> =
        want.iter().map(|(p, s)| FileStatus { path: p.to_string(), state: *s }).collect();
    assert_eq!(st, want);

    let none = sync_status(None, &root);
    assert!(none.iter().all(|f| f.state == SyncState::Untracked));
    assert_eq!(none.len(), 3);
}

#[test]
fn restore_overwrite_skip_unchanged() {
    let (t, _p, mut v) = new_vault();
    let id = v.create_project("r").unwrap();
    v.set_file(&id, ".env", "A=vault").unwrap();
    v.set_file(&id, ".env.local", "B=same").unwrap();
    v.set_file(&id, "apps/web/.env", "C=new").unwrap();
    let dir = t.path().join("clone");
    write(&dir.join(".env"), "A=local");
    write(&dir.join(".env.local"), "B=same");

    let rep = restore_to_dir(&mut v, &id, &dir, false, None).unwrap();
    assert_eq!(rep.written, ["apps/web/.env"]);
    assert_eq!(rep.skipped, [".env"]);
    assert_eq!(rep.unchanged, [".env.local"]);
    assert_eq!(fs::read_to_string(dir.join(".env")).unwrap(), "A=local");
    assert_eq!(fs::read_to_string(dir.join("apps/web/.env")).unwrap(), "C=new");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let m = fs::metadata(dir.join("apps/web/.env")).unwrap().permissions().mode() & 0o777;
        assert_eq!(m, 0o600);
    }

    let rep = restore_to_dir(&mut v, &id, &dir, true, None).unwrap();
    assert_eq!(rep.written, [".env"]);
    assert!(rep.skipped.is_empty());
    assert_eq!(rep.unchanged.len(), 2);
    assert_eq!(fs::read_to_string(dir.join(".env")).unwrap(), "A=vault");

    let canon = fs::canonicalize(&dir).unwrap().to_string_lossy().into_owned();
    assert_eq!(v.project(&id).unwrap().paths[0], canon);

    let only = vec!["nope".to_string()];
    assert!(matches!(restore_to_dir(&mut v, &id, &dir, true, Some(&only)), Err(Error::NotFound(_))));
}

#[test]
fn restore_rejects_traversal() {
    let (t, _p, mut v) = new_vault();
    let id = v.create_project("evil").unwrap();
    let dir = t.path().join("target");
    fs::create_dir_all(&dir).unwrap();
    for bad in ["../escape.env", "/tmp/abs.env", "a/../../escape.env"] {
        // bypass set_file validation, as a tampered/hand-edited payload would
        let p = v.data.projects.iter_mut().find(|p| p.id == id).unwrap();
        p.files = vec![EnvFile {
            path: bad.into(),
            content: "PWNED=1".into(),
            updated_at: chrono::Utc::now(),
            history: vec![],
        }];
        let r = restore_to_dir(&mut v, &id, &dir, true, None);
        assert!(matches!(r, Err(Error::Invalid(_))), "{bad:?} must be rejected, got {r:?}");
    }
    assert!(!t.path().join("escape.env").exists());
}

#[cfg(unix)]
#[test]
fn restore_refuses_symlinks() {
    use std::os::unix::fs::symlink;
    let (t, _p, mut v) = new_vault();
    let id = v.create_project("s").unwrap();
    v.set_file(&id, "linkdir/.env", "X=1").unwrap();
    let dir = t.path().join("target");
    let outside = t.path().join("outside");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(&outside).unwrap();

    // symlinked parent directory
    symlink(&outside, dir.join("linkdir")).unwrap();
    assert!(matches!(restore_to_dir(&mut v, &id, &dir, true, None), Err(Error::Invalid(_))));
    assert!(!outside.join(".env").exists());

    // symlinked target file
    v.delete_file(&id, "linkdir/.env").unwrap();
    v.set_file(&id, ".env", "X=1").unwrap();
    let victim = outside.join("victim");
    fs::write(&victim, "keep").unwrap();
    symlink(&victim, dir.join(".env")).unwrap();
    assert!(matches!(restore_to_dir(&mut v, &id, &dir, true, None), Err(Error::Invalid(_))));
    assert_eq!(fs::read_to_string(&victim).unwrap(), "keep");
}

#[test]
fn parse_env_cases() {
    let text = "\
# comment
\u{feff}
PLAIN=value
export EXPORTED=yes
SPACED = padded value
INLINE=abc # a comment
HASH=abc#not-comment
SINGLE='literal $HOME \\n # kept'
DOUBLE=\"line1\\nline2 \\\"q\\\" # kept\"
MULTI=\"first
second\"
EMPTY=
QEMPTY=''
URL=postgres://u:p@h:5432/db?x=1
no equals line
BAD KEY=1
PLAIN=override
";
    let got = parse_env(text);
    let want: Vec<(String, String)> = [
        ("PLAIN", "override"),
        ("EXPORTED", "yes"),
        ("SPACED", "padded value"),
        ("INLINE", "abc"),
        ("HASH", "abc#not-comment"),
        ("SINGLE", "literal $HOME \\n # kept"),
        ("DOUBLE", "line1\nline2 \"q\" # kept"),
        ("MULTI", "first\nsecond"),
        ("EMPTY", ""),
        ("QEMPTY", ""),
        ("URL", "postgres://u:p@h:5432/db?x=1"),
    ]
    .iter()
    .map(|(k, v)| (k.to_string(), v.to_string()))
    .collect();
    assert_eq!(got, want);
    assert!(parse_env("").is_empty());
    assert_eq!(parse_env("A=\"unterminated"), [("A".to_string(), "\"unterminated".to_string())]);
}

#[test]
fn save_conflict_between_instances() {
    let (_t, path, mut a) = new_vault();
    let mut b = Vault::open(&path, PW).unwrap();
    b.create_project("from-b").unwrap();
    b.save().unwrap();
    a.create_project("from-a").unwrap();
    assert!(matches!(a.save(), Err(Error::Conflict)));
    // after reloading, a can save again (its unsaved change is replaced by disk state)
    assert!(a.reload_if_changed().unwrap());
    assert!(a.find("from-b").is_some());
    a.create_project("from-a").unwrap();
    a.save().unwrap();
    let c = Vault::open(&path, PW).unwrap();
    assert!(c.find("from-a").is_some() && c.find("from-b").is_some());
}

#[test]
fn reload_if_changed_picks_up_external_change() {
    let (_t, path, mut a) = new_vault();
    assert!(!a.reload_if_changed().unwrap(), "nothing changed yet");
    let mut b = Vault::open(&path, PW).unwrap();
    let id = b.create_project("ext").unwrap();
    b.set_file(&id, ".env", "E=1").unwrap();
    b.save().unwrap();
    assert!(a.reload_if_changed().unwrap());
    assert_eq!(a.project(&id).unwrap().files[0].content, "E=1");
    assert!(!a.reload_if_changed().unwrap());

    // password changed elsewhere → BadPassword so the caller locks
    b.change_password("another password").unwrap();
    assert!(matches!(a.reload_if_changed(), Err(Error::BadPassword)));
    assert!(Vault::open(&path, PW).is_err());
    assert!(Vault::open(&path, "another password").is_ok());
}

#[test]
fn summaries_sorted_by_update() {
    let (_t, _p, mut v) = new_vault();
    let a = v.create_project("a").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    v.create_project("b").unwrap();
    std::thread::sleep(std::time::Duration::from_millis(5));
    v.set_file(&a, ".env", "X=1").unwrap();
    let names: Vec<_> = v.summaries().into_iter().map(|s| s.name).collect();
    assert_eq!(names, ["a", "b"]);
    assert_eq!(v.summaries()[0].file_count, 1);
}

#[test]
fn clone_urls_and_clone_into_missing_folder() {
    use pablock::project::{clone_repo, clone_urls};
    assert_eq!(
        clone_urls("github.com/acme/web"),
        ["https://github.com/acme/web.git", "git@github.com:acme/web.git"]
    );
    assert!(clone_urls("nonsense").is_empty());

    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("src");
    let ok = std::process::Command::new("git").args(["init", "--quiet"]).arg(&src).status().unwrap();
    assert!(ok.success());
    let dest = tmp.path().join("gone/deeper/web");
    clone_repo(src.to_str().unwrap(), &dest).unwrap();
    assert!(dest.join(".git").is_dir());
    assert!(clone_repo(src.to_str().unwrap(), &dest).is_err(), "non-empty folder is refused");
}

#[test]
fn icon_detection_prefers_root_then_web_members_and_respects_lock() {
    use pablock::project::{find_icon, refresh_icon};
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    // monorepo: icon only inside apps/*, `web` should win over `api` / alphabetical order
    std::fs::create_dir_all(root.join("apps/api/public")).unwrap();
    std::fs::create_dir_all(root.join("apps/web/public")).unwrap();
    std::fs::write(root.join("apps/api/public/favicon.ico"), b"api-ico").unwrap();
    std::fs::write(root.join("apps/web/public/favicon.svg"), b"<svg/>").unwrap();
    let icon = find_icon(root).unwrap();
    assert_eq!(icon.source, "apps/web/public/favicon.svg");
    assert_eq!(icon.mime, "image/svg+xml");

    // a root-level icon beats workspace members
    std::fs::create_dir_all(root.join("public")).unwrap();
    std::fs::write(root.join("public/favicon.png"), b"png").unwrap();
    assert_eq!(find_icon(root).unwrap().source, "public/favicon.png");

    // oversized files are ignored
    std::fs::write(root.join("public/favicon.png"), vec![0u8; 300 * 1024]).unwrap();
    assert_eq!(find_icon(root).unwrap().source, "apps/web/public/favicon.svg");

    // refresh_icon honours icon_locked
    let (_vt, _vp, mut v) = new_vault();
    let id = v.create_project("p").unwrap();
    let p = v.project_mut(&id).unwrap();
    assert!(refresh_icon(p, root));
    assert!(!refresh_icon(p, root), "unchanged icon reports no change");
    p.icon = None;
    p.icon_locked = true;
    assert!(!refresh_icon(p, root));
    assert!(p.icon.is_none());
}
