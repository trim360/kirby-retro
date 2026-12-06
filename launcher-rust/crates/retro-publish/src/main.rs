//! retro-publish keygen <fichier-clé-privée>
//! retro-publish build --key <privée> --out <dossier> --sequence N [options]
//!   --launcher <zip> --installer <exe> --version <x.y.z> --notes <texte>
//!   --ra-archive <7z> --ra-version <v> --ra-url <https://…> --ra-strip <préfixe/>
//!   --core-base <https://…/latest/>
//! retro-publish verify <manifest.json> <manifest.json.sig>

use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use ed25519_dalek::{Signer, SigningKey};
use retro_core::download::sha256_file;
use retro_core::manifest::{CoreSource, Manifest, Release, RetroArchPackage, SCHEMA};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::{env, fs, process};

/// Dossier officiel des cores libretro (Windows x64), celui qu'utilise RetroArch lui-même.
const DEFAULT_CORE_BASE: &str = "https://buildbot.libretro.com/nightly/windows/x86_64/latest/";

fn die(message: &str) -> ! {
    eprintln!("erreur : {message}");
    process::exit(1);
}

fn flags(args: &[String]) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match (a.strip_prefix("--"), it.next()) {
            (Some(name), Some(value)) => {
                map.insert(name.to_string(), value.clone());
            }
            _ => die(&format!("option invalide : {a}")),
        }
    }
    map
}

fn load_key(path: &str) -> SigningKey {
    let text = fs::read_to_string(path).unwrap_or_else(|e| die(&format!("clé illisible : {e}")));
    let bytes: [u8; 32] = STANDARD.decode(text.trim()).ok().and_then(|b| b.try_into().ok()).unwrap_or_else(|| die("clé privée invalide"));
    SigningKey::from_bytes(&bytes)
}

fn release(file: &str, version: &str, notes: &str) -> Release {
    let path = Path::new(file);
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_else(|| die("nom de fichier invalide"));
    let size = fs::metadata(path).unwrap_or_else(|e| die(&format!("{file} : {e}"))).len();
    let sha256 = sha256_file(path).unwrap_or_else(|e| die(&e.to_string()));
    Release { version: version.into(), url: format!("/downloads/{name}"), sha256, size, notes: notes.into() }
}

fn keygen(path: &str) {
    if Path::new(path).exists() {
        die("ce fichier existe déjà : refus d'écraser une clé");
    }
    let mut seed = [0u8; 32];
    getrandom::fill(&mut seed).unwrap_or_else(|e| die(&format!("aléa indisponible : {e}")));
    let key = SigningKey::from_bytes(&seed);
    fs::write(path, STANDARD.encode(seed)).unwrap_or_else(|e| die(&e.to_string()));
    let public = STANDARD.encode(key.verifying_key().to_bytes());
    fs::write(format!("{path}.pub"), &public).unwrap_or_else(|e| die(&e.to_string()));
    println!("Clé privée : {path}  (À SAUVEGARDER HORS DU SERVEUR ; sa perte interdit toute mise à jour signée)");
    println!("Clé publique : {public}");
    println!("Copiez-la dans crates/retro-core/src/manifest_key.pub puis recompilez.");
}

fn build(o: &BTreeMap<String, String>) {
    let get = |k: &str| o.get(k).map(String::as_str);
    let key = load_key(get("key").unwrap_or_else(|| die("--key manquant")));
    let out = PathBuf::from(get("out").unwrap_or_else(|| die("--out manquant")));
    let sequence: u64 = get("sequence").and_then(|s| s.parse().ok()).unwrap_or_else(|| die("--sequence manquant"));
    let version = get("version").unwrap_or("0.0.0");
    let notes = get("notes").unwrap_or("");
    let retroarch = get("ra-archive").map(|file| {
        let size = fs::metadata(file).unwrap_or_else(|e| die(&format!("{file} : {e}"))).len();
        RetroArchPackage {
            version: get("ra-version").unwrap_or_else(|| die("--ra-version manquant")).into(),
            url: get("ra-url").unwrap_or_else(|| die("--ra-url manquant")).into(),
            sha256: sha256_file(Path::new(file)).unwrap_or_else(|e| die(&e.to_string())),
            size,
            strip_prefix: get("ra-strip").unwrap_or("").into(),
        }
    });
    let manifest = Manifest {
        schema: SCHEMA,
        sequence,
        generated: get("generated").unwrap_or("").into(),
        launcher: get("launcher").map(|f| release(f, version, notes)),
        installer: get("installer").map(|f| release(f, version, notes)),
        retroarch,
        cores: CoreSource { base_url: get("core-base").unwrap_or(DEFAULT_CORE_BASE).into() },
        systems: BTreeMap::new(),
        runtimes: Vec::new(),
    };
    manifest.validate().unwrap_or_else(|e| die(&e.to_string()));
    let bytes = serde_json::to_vec_pretty(&manifest).unwrap_or_else(|e| die(&e.to_string()));
    let signature = STANDARD.encode(key.sign(&bytes).to_bytes());
    fs::create_dir_all(&out).unwrap_or_else(|e| die(&e.to_string()));
    fs::write(out.join("manifest.json"), &bytes).unwrap_or_else(|e| die(&e.to_string()));
    fs::write(out.join("manifest.json.sig"), &signature).unwrap_or_else(|e| die(&e.to_string()));
    let public = STANDARD.encode(key.verifying_key().to_bytes());
    retro_core::sign::verify_with(&bytes, &signature, &public).unwrap_or_else(|e| die(&e.to_string()));
    println!("Manifeste signé (séquence {sequence}) : {}", out.join("manifest.json").display());
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("keygen") if args.len() == 2 => keygen(&args[1]),
        Some("build") => build(&flags(&args[1..])),
        Some("verify") if args.len() == 3 => {
            let bytes = fs::read(&args[1]).unwrap_or_else(|e| die(&e.to_string()));
            let sig = fs::read_to_string(&args[2]).unwrap_or_else(|e| die(&e.to_string()));
            match retro_core::manifest::Manifest::parse_signed(&bytes, &sig) {
                Ok(m) => println!("Signature valide pour la clé intégrée (séquence {}).", m.sequence),
                Err(e) => die(&e.to_string()),
            }
        }
        _ => die("usage : retro-publish keygen <clé> | build --key … --out … --sequence N [options] | verify <manifest> <sig>"),
    }
}
