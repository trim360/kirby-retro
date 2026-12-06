//! Liens `kirbyretro://play?system=…&file=…` ouverts depuis le site.

use crate::catalog::safe_component;
use crate::error::{Error, Result};

fn percent_decode(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Valide strictement un lien de jeu : mêmes règles que le launcher C++.
pub fn parse_game_url(url: &str) -> Option<(String, String)> {
    let rest = url.trim().strip_prefix("kirbyretro://")?;
    if rest.contains('#') {
        return None;
    }
    let (head, query) = rest.split_once('?')?;
    if head != "play" && head != "play/" {
        return None; // autre hôte, identifiant, port ou chemin
    }
    let items: Vec<&str> = query.split('&').collect();
    if items.len() != 2 {
        return None;
    }
    let (mut system, mut file) = (None, None);
    for item in items {
        let (key, value) = item.split_once('=')?;
        let value = percent_decode(value)?;
        match key {
            "system" if system.is_none() => system = Some(value),
            "file" if file.is_none() => file = Some(value),
            _ => return None,
        }
    }
    let (system, file) = (system?, file?);
    (safe_component(&system) && safe_component(&file)).then_some((system, file))
}

pub fn is_game_url(text: &str) -> bool {
    text.trim().starts_with("kirbyretro:")
}

#[cfg(windows)]
pub fn install_protocol() -> Result<()> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    let exe = std::env::current_exe()?;
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (key, _) = hkcu.create_subkey("Software\\Classes\\kirbyretro").map_err(Error::Io)?;
    key.set_value("", &"URL:Kirby Retro").map_err(Error::Io)?;
    key.set_value("URL Protocol", &"").map_err(Error::Io)?;
    let (command, _) = key.create_subkey("shell\\open\\command").map_err(Error::Io)?;
    command.set_value("", &format!("\"{}\" \"%1\"", exe.display())).map_err(Error::Io)?;
    Ok(())
}

#[cfg(windows)]
pub fn uninstall_protocol() -> Result<()> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    match RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all("Software\\Classes\\kirbyretro") {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::Io(e)),
    }
}

/// Chemin enregistré pour le protocole (None s'il n'est pas associé).
#[cfg(windows)]
pub fn registered_command() -> Option<String> {
    use winreg::enums::HKEY_CURRENT_USER;
    use winreg::RegKey;
    RegKey::predef(HKEY_CURRENT_USER).open_subkey("Software\\Classes\\kirbyretro\\shell\\open\\command").ok()?.get_value::<String, _>("").ok()
}

#[cfg(not(windows))]
pub fn install_protocol() -> Result<()> {
    let exe = std::env::current_exe()?;
    let dir = crate::paths::home_dir().join(".local/share/applications");
    std::fs::create_dir_all(&dir)?;
    let escaped = exe.to_string_lossy().replace('\\', "\\\\").replace('"', "\\\"").replace('%', "%%").replace('`', "\\`").replace('$', "\\$");
    std::fs::write(
        dir.join("kirby-retro.desktop"),
        format!("[Desktop Entry]\nType=Application\nName=Kirby Retro\nExec=\"{escaped}\" %u\nTerminal=false\nMimeType=x-scheme-handler/kirbyretro;\nCategories=Game;\n"),
    )?;
    let ok = std::process::Command::new("xdg-mime").args(["default", "kirby-retro.desktop", "x-scheme-handler/kirbyretro"]).status().map(|s| s.success()).unwrap_or(false);
    if ok { Ok(()) } else { Err(Error::Invalid("Impossible d'associer les liens (xdg-mime requis).".into())) }
}

#[cfg(not(windows))]
pub fn uninstall_protocol() -> Result<()> {
    let _ = std::fs::remove_file(crate::paths::home_dir().join(".local/share/applications/kirby-retro.desktop"));
    Ok(())
}

#[cfg(not(windows))]
pub fn registered_command() -> Option<String> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_the_links_the_site_builds() {
        let ok = parse_game_url("kirbyretro://play?system=nes&file=Super%20Mario%20Bros.%203%20(Europe).zip").unwrap();
        assert_eq!(ok, ("nes".into(), "Super Mario Bros. 3 (Europe).zip".into()));
        assert!(parse_game_url("kirbyretro://play/?system=nds&file=A.nds").is_some());
    }

    #[test]
    fn rejects_every_malformed_or_hostile_link() {
        for bad in [
            "http://play?system=nes&file=a",
            "kirbyretro://evil?system=nes&file=a",
            "kirbyretro://user@play?system=nes&file=a",
            "kirbyretro://play:80?system=nes&file=a",
            "kirbyretro://play/x?system=nes&file=a",
            "kirbyretro://play?system=nes&file=a#frag",
            "kirbyretro://play?system=nes",
            "kirbyretro://play?system=nes&file=a&x=1",
            "kirbyretro://play?system=nes&system=nds",
            "kirbyretro://play?system=nes&file=..",
            "kirbyretro://play?system=nes&file=a%2Fb",
            "kirbyretro://play?system=nes&file=a%5Cb",
            "kirbyretro://play?system=nes&file=a%00b",
            "kirbyretro://play?system=nes&file=%ZZ",
            "kirbyretro://play?system=&file=a",
        ] {
            assert!(parse_game_url(bad).is_none(), "{bad}");
        }
    }
}
