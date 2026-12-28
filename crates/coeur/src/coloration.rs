//! Mots importants d'une ligne de terminal. L'affichage ne teinte que les caractères sans couleur choisie par le programme distant.
use regex::Regex;
use std::{collections::HashMap, ops::Range, sync::LazyLock};

pub type Rgb = [u8; 3];

// Teintes moyennes, lisibles sur fond clair et sombre.
pub const RED: Rgb = [224, 82, 77];
pub const GREEN: Rgb = [61, 163, 93];
pub const YELLOW: Rgb = [201, 139, 31];
pub const BLUE: Rgb = [70, 137, 226];
pub const PURPLE: Rgb = [177, 103, 214];
pub const CYAN: Rgb = [38, 158, 175];

const WORDS: [(Rgb, &str); 4] = [
    (
        RED,
        "error errors erreur erreurs fail failed fails failure failures échec échoué fatal critical critique panic denied refuse refused refusé invalid unreachable segfault timeout",
    ),
    (
        YELLOW,
        "warn warning warnings avertissement attention deprecated obsolète skipped pending retry retrying",
    ),
    (
        GREEN,
        "ok success successful successfully succès succeeded passed réussi done terminé active running enabled connected established listening",
    ),
    (CYAN, "info notice debug trace"),
];

static TABLE: LazyLock<HashMap<&str, Rgb>> = LazyLock::new(|| {
    WORDS
        .iter()
        .flat_map(|(c, l)| l.split(' ').map(move |w| (w, *c)))
        .collect()
});

static MATCH: LazyLock<Regex> = LazyLock::new(|| {
    let words = TABLE.keys().copied().collect::<Vec<_>>().join("|");
    Regex::new(&format!(
        r#"(?i)\b(?:(?<url>(?:https?|ftps?|ssh)://[^\s"'<>]+)|(?<ip>[0-9]{{1,3}}(?:\.[0-9]{{1,3}}){{3}}(?:[:/][0-9]{{1,5}})?\b)|(?<phrase>(?:not found|no such file|timed? out)\b)|(?:{words})\b)"#
    ))
    .unwrap()
});

/// Zones à teinter, en octets de `line`, dans l'ordre.
pub fn highlight(line: &str) -> Vec<(Range<usize>, Rgb)> {
    MATCH
        .captures_iter(line)
        .filter_map(|m| {
            let color = if m.name("url").is_some() {
                BLUE
            } else if m.name("ip").is_some() {
                PURPLE
            } else if m.name("phrase").is_some() {
                RED
            } else {
                *TABLE.get(m[0].to_lowercase().as_str())?
            };
            Some((m.get(0)?.range(), color))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn important_words() {
        let found = |line| {
            highlight(line)
                .into_iter()
                .map(|(r, c)| (&line[r], c))
                .collect::<Vec<_>>()
        };
        assert_eq!(
            found("un ERROR ici 10.0.0.1:22 terreur, Échec"),
            [("ERROR", RED), ("10.0.0.1:22", PURPLE), ("Échec", RED)]
        );
        assert_eq!(
            found("ok: https://a.fr/ok?x=1 No such file"),
            [
                ("ok", GREEN),
                ("https://a.fr/ok?x=1", BLUE),
                ("No such file", RED)
            ]
        );
        assert_eq!(
            found("token errors_total 1.2.3.4.5a broken"),
            [("1.2.3.4", PURPLE)]
        );
        assert_eq!(
            found("été warning/info"),
            [("warning", YELLOW), ("info", CYAN)]
        );
    }
}
