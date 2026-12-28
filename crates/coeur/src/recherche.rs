//! Recherche de la palette de commandes.
use unicode_normalization::{UnicodeNormalization, char::is_combining_mark};

fn fold(s: &str) -> Vec<char> {
    s.nfd()
        .filter(|c| !is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .collect()
}

/// Les lettres tapées se suivent dans le texte, pas forcément côte à côte ; accents et majuscules sont ignorés.
/// Plus haut = meilleur ; `None` = ne correspond pas.
pub fn score(query: &str, text: &str) -> Option<i64> {
    let mut q = fold(query);
    q.retain(|c| !c.is_whitespace());
    let t = fold(text);
    let Some(&first) = q.first() else {
        return Some(0);
    };
    // Chaque départ possible : « ser » doit préférer « Mon serveur » à « Systèmes en réseau ».
    (0..t.len())
        .filter(|&start| t[start] == first)
        .filter_map(|start| {
            let (mut score, mut i, mut last) = (0, 0, None);
            for j in start..t.len() {
                if i < q.len() && t[j] == q[i] {
                    score += if last.is_none_or(|l| j == l + 1) {
                        8
                    } else {
                        1
                    };
                    if j == 0 || !t[j - 1].is_alphanumeric() {
                        score += 6;
                    }
                    last = Some(j);
                    i += 1;
                }
            }
            let spread = (last? - start) as i64;
            (i == q.len()).then(|| score * 4 - spread - start.min(20) as i64)
        })
        .max()
}

#[cfg(test)]
mod tests {
    use super::score;

    #[test]
    fn ranking() {
        assert!(score("ser", "Mon serveur") > score("ser", "Systèmes en réseau"));
        assert!(score("ser", "Systèmes en réseau").is_some());
        assert!(score("evi", "Éviter").is_some());
        assert_eq!(score("zz", "a"), None);
        assert_eq!(score(" ", "a"), Some(0));
    }
}
