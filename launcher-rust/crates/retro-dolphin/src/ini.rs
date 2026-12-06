//! Édition minimale d'un fichier INI de Dolphin : on change une clé sans toucher au reste.

/// Écrit `key = value` dans `[section]` (section et clé créées si besoin) en gardant les fins de ligne du fichier.
pub fn set(text: &str, section: &str, key: &str, value: &str) -> String {
    let eol = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let header = format!("[{section}]");
    let entry = format!("{key} = {value}");
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();

    match lines.iter().position(|l| l.trim() == header) {
        None => {
            lines.push(header);
            lines.push(entry);
        }
        Some(start) => {
            let mut end = lines[start + 1..]
                .iter()
                .position(|l| l.trim_start().starts_with('['))
                .map_or(lines.len(), |i| start + 1 + i);
            let existing = lines[start + 1..end]
                .iter()
                .position(|l| l.split_once('=').is_some_and(|(k, _)| k.trim() == key));
            if let Some(i) = existing {
                lines[start + 1 + i] = entry;
            } else {
                while end > start + 1 && lines[end - 1].trim().is_empty() {
                    end -= 1;
                }
                lines.insert(end, entry);
            }
        }
    }
    lines.join(eol) + eol
}

#[cfg(test)]
mod tests {
    use super::set;

    #[test]
    fn replaces_existing_key_and_keeps_the_rest() {
        let src = "[Core]\r\nA = 1\r\n[Input]\r\nBackgroundInput = True\r\nB = 2\r\n";
        let out = set(src, "Input", "BackgroundInput", "False");
        assert_eq!(out, "[Core]\r\nA = 1\r\n[Input]\r\nBackgroundInput = False\r\nB = 2\r\n");
    }

    #[test]
    fn adds_key_at_end_of_section_before_next_one() {
        let out = set("[Display]\nX = 1\n\n[Core]\nA = 1\n", "Display", "RenderToMain", "False");
        assert_eq!(out, "[Display]\nX = 1\nRenderToMain = False\n\n[Core]\nA = 1\n");
    }

    #[test]
    fn creates_missing_section() {
        assert_eq!(set("[Core]\nA = 1\n", "Interface", "ConfirmStop", "False"), "[Core]\nA = 1\n[Interface]\nConfirmStop = False\n");
    }

    #[test]
    fn key_match_is_exact_not_prefix() {
        let out = set("[Input]\nBackgroundInputX = 1\n", "Input", "BackgroundInput", "True");
        assert_eq!(out, "[Input]\nBackgroundInputX = 1\nBackgroundInput = True\n");
    }
}
