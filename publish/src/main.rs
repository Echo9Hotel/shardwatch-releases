//! Publishes the newest Shard Watch build to the public downloads page. For the maintainer only.
//!
//! The first run makes the signing key. The private half stays on this PC, outside the project folder.
//! Shard Watch installs only files signed with it. Every later run signs the newest build that is
//! not published yet, shows what players will see, and asks before anything goes out.
use minisign::{KeyPair, PublicKey, SecretKey};
use serde_json::{json, Value};
use std::{env, fs, io::{self, Write}, path::{Path, PathBuf}, process::Command};

const REPO: &str = "Echo9Hotel/shardwatch-releases";
type Res<T> = Result<T, String>;

fn key_file() -> Res<PathBuf> {
    let base = env::var_os("LOCALAPPDATA").or_else(|| env::var_os("HOME")).ok_or("Windows did not say where to keep the key.")?;
    Ok(PathBuf::from(base).join("Shard Watch Publisher").join("update-signing.key"))
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    let t = text.trim();
    if t.len() % 2 != 0 || !t.is_ascii() { return None }
    (0..t.len()).step_by(2).map(|i| u8::from_str_radix(&t[i..i + 2], 16).ok()).collect()
}

fn make_key(file: &Path, public: &Path) -> Res<()> {
    let pair = KeyPair::generate_unencrypted_keypair().map_err(|e| e.to_string())?;
    fs::create_dir_all(file.parent().unwrap()).map_err(|e| e.to_string())?;
    let hex: String = pair.sk.to_bytes().iter().map(|b| format!("{b:02x}")).collect();
    // create_new: an existing key must never be replaced, or players could not update any more.
    let mut f = fs::OpenOptions::new().write(true).create_new(true).open(file).map_err(|e| format!("Could not save the key: {e}"))?;
    f.write_all(hex.as_bytes()).and_then(|_| f.sync_all()).map_err(|e| format!("Could not save the key: {e}"))?;
    save_public(&pair.pk, public)
}

fn save_public(key: &PublicKey, file: &Path) -> Res<()> {
    fs::write(file, key.to_base64()).map_err(|e| format!("Could not write {}: {e}", file.display()))
}

fn load_key(file: &Path) -> Res<(SecretKey, PublicKey)> {
    let bytes = from_hex(&fs::read_to_string(file).map_err(|e| e.to_string())?).ok_or("The key file is damaged. Restore your backup of it.")?;
    let secret = SecretKey::from_bytes(&bytes).map_err(|e| e.to_string())?;
    let public = PublicKey::from_secret_key(&secret).map_err(|e| e.to_string())?;
    Ok((secret, public))
}

/// "2.0.0-alpha.27" sorts by its numbers, and a finished version after its alphas.
fn order(version: &str) -> Vec<u64> {
    let (main, alpha) = version.split_once("-alpha.").map_or((version, u64::MAX), |(m, a)| (m, a.parse().unwrap_or(0)));
    main.split('.').map(|n| n.parse().unwrap_or(0)).chain([alpha]).collect()
}

/// Every folder in `build` with a release.json, newest first.
fn builds(root: &Path) -> Vec<(PathBuf, Value)> {
    let mut all: Vec<(PathBuf, Value)> = fs::read_dir(root.join("build")).into_iter().flatten().flatten().filter_map(|d| {
        let info: Value = serde_json::from_slice(&fs::read(d.path().join("release.json")).ok()?).ok()?;
        info["version"].as_str()?;
        Some((d.path(), info))
    }).collect();
    all.sort_by_key(|(_, i)| std::cmp::Reverse(order(i["version"].as_str().unwrap())));
    all
}

/// Signs the setup file, and writes it and latest.json, ready to upload.
fn prepare(build: &Path, info: &Value, secret: &SecretKey, public: &PublicKey, to: &Path) -> Res<Vec<PathBuf>> {
    let version = info["version"].as_str().unwrap();
    if info["key"].as_str() != Some(public.to_base64().as_str()) {
        return Err("This build expects a different signing key, so players could not update after it. Nothing was published. Ask Claude to check the key.".into());
    }
    let setup = build.join(format!("Shard Watch {version} setup.exe"));
    let bytes = fs::read(&setup).map_err(|e| format!("Could not read {}: {e}", setup.display()))?;
    // The signed comment holds the version, so an old file can never be passed off as a new one.
    let signature = minisign::sign(Some(public), secret, &bytes[..], Some(version), Some("Shard Watch update")).map_err(|e| e.to_string())?.into_string();
    fs::create_dir_all(to).map_err(|e| e.to_string())?;
    let name = format!("Shard-Watch-{version}-setup.exe");
    let latest = json!({ "version": version, "notes": info["notes"], "file": name, "signature": signature });
    let files = [to.join(&name), to.join("latest.json")];
    fs::write(&files[0], &bytes).map_err(|e| e.to_string())?;
    fs::write(&files[1], serde_json::to_vec_pretty(&latest).unwrap()).map_err(|e| e.to_string())?;
    let mut files = files.to_vec();
    let zip = build.join(format!("Shard Watch {version} playtest.zip"));
    if zip.exists() {
        let to = to.join(format!("Shard-Watch-{version}-playtest.zip"));
        fs::copy(&zip, &to).map_err(|e| e.to_string())?;
        files.push(to);
    }
    Ok(files)
}

/// `publish sign <folder with a build> <output folder>`, for GitHub's own machine: the key comes from a secret,
/// and the workflow in package/releases-repo uploads the result.
fn sign_only(build: &Path, to: &Path) -> Res<()> {
    let bytes = env::var("SHARDWATCH_SIGNING_KEY").ok().filter(|k| !k.trim().is_empty()).and_then(|k| from_hex(&k)).ok_or("The secret SHARDWATCH_SIGNING_KEY is missing or damaged.")?;
    let secret = SecretKey::from_bytes(&bytes).map_err(|_| "The secret SHARDWATCH_SIGNING_KEY is not a signing key.")?;
    let public = PublicKey::from_secret_key(&secret).map_err(|e| e.to_string())?;
    let info: Value = fs::read(build.join("release.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).ok_or("release.json could not be read.")?;
    info["version"].as_str().ok_or("release.json has no version.")?;
    prepare(build, &info, &secret, &public, to).map(|_| ())
}

fn gh(args: &[&str]) -> Res<std::process::Output> {
    Command::new("gh").args(args).output().map_err(|_| "GitHub's command line tool, gh, was not found on this PC.".to_string())
}
fn gh_ok(args: &[&str]) -> Res<()> {
    let out = gh(args)?;
    if out.status.success() { Ok(()) } else { Err(format!("GitHub said: {}", String::from_utf8_lossy(&out.stderr).trim())) }
}

fn ask(question: &str) -> String {
    print!("{question} ");
    let _ = io::stdout().flush();
    let mut answer = String::new();
    let _ = io::stdin().read_line(&mut answer);
    answer.trim().to_lowercase()
}

fn run() -> Res<()> {
    // Next to the program, in the project folder.
    let root = env::var_os("SHARDWATCH_ROOT").map(PathBuf::from)
        .or_else(|| env::current_exe().ok()?.parent().map(Path::to_path_buf)).ok_or("Could not find the project folder.")?;
    let (file, public_file) = (key_file()?, root.join("update-key.pub"));
    if !file.exists() {
        if public_file.exists() {
            return Err(format!("The signing key is missing, but one was made before. Restore your backup to:\n{}\nDo not make a new one: players could not update any more.", file.display()));
        }
        make_key(&file, &public_file)?;
        println!("The signing key is ready.\n\nBACK UP THIS FILE, and never share it:\n{}\n\nWithout it you cannot publish updates. Anyone who has it could.\n\nNow tell Claude the key is ready.", file.display());
        return Ok(());
    }
    let (secret, public) = load_key(&file)?;
    save_public(&public, &public_file)?;

    let all = builds(&root);
    let Some((build, info)) = all.first() else { return Err("There is no build to publish yet. The key is ready, so tell Claude.".into()) };
    let version = info["version"].as_str().unwrap();
    let tag = format!("v{version}");

    gh_ok(&["auth", "status"])?;
    let there = gh(&["repo", "view", REPO, "--json", "visibility", "--jq", ".visibility"])?;
    let exists = there.status.success();
    if exists && String::from_utf8_lossy(&there.stdout).trim() != "PUBLIC" {
        return Err(format!("{REPO} is private, so players cannot download from it. Nothing was published."));
    }
    if exists && gh(&["release", "view", &tag, "--repo", REPO])?.status.success() {
        println!("Version {version} is already published. There is nothing newer to publish.");
        return Ok(());
    }
    println!("Version {version}\n\nWhat players will read:\n{}\n", info["notes"].as_str().unwrap_or_default());
    if !exists { println!("This also creates the public page github.com/{REPO}, for downloads only.\n") }
    if ask("Publish this to every player? Type yes:") != "yes" {
        println!("Nothing was published.");
        return Ok(());
    }
    let work = env::temp_dir().join(format!("shardwatch-publish-{version}"));
    let files = prepare(build, info, &secret, &public, &work)?;
    if !exists {
        gh_ok(&["repo", "create", REPO, "--public", "--add-readme", "--description", "Downloads for Shard Watch, an unofficial Star Citizen companion"])?;
    }
    println!("Uploading.");
    let title = format!("Shard Watch {version}");
    let mut args = vec!["release", "create", &tag, "--repo", REPO, "--title", &title, "--notes", info["notes"].as_str().unwrap_or_default(), "--latest"];
    let names: Vec<_> = files.iter().map(|f| f.to_string_lossy().into_owned()).collect();
    args.extend(names.iter().map(String::as_str));
    gh_ok(&args)?;
    println!("Published. Players see it within a few hours, or as soon as they press Check for updates.\nhttps://github.com/{REPO}/releases/latest");
    Ok(())
}

fn main() {
    let args: Vec<String> = env::args().collect();
    if let [_, mode, build, to] = &args[..] {
        if mode == "sign" {
            if let Err(e) = sign_only(Path::new(build), Path::new(to)) { eprintln!("{e}"); std::process::exit(1) }
            return;
        }
    }
    if let Err(e) = run() { println!("{e}") }
    ask("\nPress Enter to close.");
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn newest_version_comes_first() {
        assert!(order("2.0.0-alpha.100") > order("2.0.0-alpha.27"));
        assert!(order("2.0.0") > order("2.0.0-alpha.100"));
        assert!(order("2.0.1-alpha.1") > order("2.0.0"));
    }
    #[test]
    fn a_key_survives_being_saved_and_is_never_replaced() {
        let dir = env::temp_dir().join(format!("sw2-key-{}", std::process::id()));
        let (file, public) = (dir.join("a").join("k"), dir.join("k.pub"));
        fs::create_dir_all(&dir).unwrap();
        make_key(&file, &public).unwrap();
        assert_eq!(load_key(&file).unwrap().1.to_base64(), fs::read_to_string(&public).unwrap());
        assert!(make_key(&file, &public).is_err());
        fs::remove_dir_all(dir).unwrap();
    }
}
