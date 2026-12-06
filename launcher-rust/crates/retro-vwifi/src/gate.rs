//! Portillon de latence. Seuils issus des mesures de la Phase 1 (`retro-wifi-lab`) : le core attend 25 ms
//! la réponse de chaque client ; jusqu'à ~15 ms de RTT de base (≈18 ms avec la gigue) l'échange tient,
//! à 20 ms il échoue par endroits, à 30 ms jamais.

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Quality {
    /// Marge confortable sous l'échéance.
    Good,
    /// Possible mais à la limite : à afficher comme expérimental.
    Experimental,
    /// Hors de la fenêtre des 25 ms : la partie n'est pas lancée.
    Blocked,
}

pub const GOOD_MAX_MS: f64 = 12.0;
pub const EXPERIMENTAL_MAX_MS: f64 = 18.0;

/// Classe un chemin d'après son RTT au 95e centile.
pub fn classify(p95_ms: f64) -> Quality {
    if p95_ms <= GOOD_MAX_MS {
        Quality::Good
    } else if p95_ms <= EXPERIMENTAL_MAX_MS {
        Quality::Experimental
    } else {
        Quality::Blocked
    }
}

pub fn percentile(samples: &[f64], p: f64) -> Option<f64> {
    if samples.is_empty() {
        return None;
    }
    let mut s = samples.to_vec();
    s.sort_by(|a, b| a.total_cmp(b));
    Some(s[(((s.len() - 1) as f64) * p).round() as usize])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thresholds() {
        assert_eq!(classify(5.0), Quality::Good);
        assert_eq!(classify(12.0), Quality::Good);
        assert_eq!(classify(12.1), Quality::Experimental);
        assert_eq!(classify(18.0), Quality::Experimental);
        assert_eq!(classify(18.1), Quality::Blocked);
        assert_eq!(classify(80.0), Quality::Blocked);
    }

    #[test]
    fn percentiles() {
        let v: Vec<f64> = (1..=100).map(f64::from).collect();
        assert_eq!(percentile(&v, 0.5), Some(51.0));
        assert_eq!(percentile(&v, 0.95), Some(95.0));
        assert_eq!(percentile(&[], 0.5), None);
    }
}
