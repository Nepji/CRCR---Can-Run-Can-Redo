use crate::error::Args;
use crate::names::{PATH_PLACES, decode, show};
use std::collections::BTreeMap;
use std::sync::LazyLock;

type Catalogue = LazyLock<BTreeMap<String, String>>;
static EN: Catalogue = LazyLock::new(|| parse(include_str!("../texts/en.json")));
static UK: Catalogue = LazyLock::new(|| parse(include_str!("../texts/uk.json")));

fn parse(json: &str) -> BTreeMap<String, String> {
    serde_json::from_str(json).expect("built-in catalogue; checked by the tests")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lang {
    En,
    Uk,
}
/// `CRCR_LANG`, else the message locale: first non-empty of `LC_ALL`, `LC_MESSAGES`, `LANG`; ADR 3.4.
pub fn lang() -> Lang {
    let var = |name| std::env::var(name).ok().filter(|v| !v.is_empty());
    let locale = var("LC_ALL")
        .or_else(|| var("LC_MESSAGES"))
        .or_else(|| var("LANG"));
    choose(var("CRCR_LANG").as_deref(), locale.as_deref())
}
/// The pure part of `lang`, for tests.
pub fn choose(crcr_lang: Option<&str>, locale: Option<&str>) -> Lang {
    match crcr_lang {
        Some("en") => Lang::En,
        Some("uk") => Lang::Uk,
        _ if locale.and_then(|l| l.split(['_', '.', '@']).next()) == Some("uk") => Lang::Uk,
        _ => Lang::En,
    }
}
/// The catalogue's own copy of a key; None for an unknown one.
pub fn known(code: &str) -> Option<&'static str> {
    EN.get_key_value(code).map(|(key, _)| key.as_str())
}
/// Text with its places filled in and made safe. An unknown code gives the code itself, escaped.
pub fn text(lang: Lang, code: &str, args: &Args) -> String {
    let catalogue = match lang {
        Lang::En => &EN,
        Lang::Uk => &UK,
    };
    let Some(template) = catalogue.get(code) else {
        return show(code.as_bytes());
    };
    // One pass over the template: a filled-in value is never looked at again.
    let mut parts = template.split('{');
    let mut filled = parts.next().unwrap_or_default().to_string();
    for part in parts {
        let place = part.split_once('}').and_then(|(name, after)| {
            let (_, value) = args.iter().find(|(n, _)| *n == name)?;
            Some((name, value, after))
        });
        let Some((name, value, after)) = place else {
            filled.push('{');
            filled += part;
            continue;
        };
        let decoded = PATH_PLACES.contains(&name).then(|| decode(value)).flatten();
        let mut shown = show(decoded.as_deref().unwrap_or(value.as_bytes()));
        // A command to copy: the value must not end the quoting.
        if filled.ends_with('\'') && after.starts_with('\'') {
            shown = shown.replace('\'', r"'\''");
        }
        filled += &shown;
        filled += after;
    }
    filled
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    fn places(text: &str) -> BTreeSet<&str> {
        text.split('{')
            .skip(1)
            .filter_map(|part| part.split_once('}').map(|p| p.0))
            .filter(|name| !name.is_empty() && name.bytes().all(|b| b.is_ascii_lowercase()))
            .collect()
    }

    fn catalogue(json: &str) -> BTreeMap<String, String> {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn catalogues_match() {
        let en = catalogue(include_str!("../texts/en.json"));
        let uk = catalogue(include_str!("../texts/uk.json"));
        assert_eq!(en.len(), 197);
        assert!(en.keys().eq(uk.keys()));
        for (key, text) in &en {
            assert!(!text.is_empty() && !uk[key].is_empty(), "{key}");
            assert_eq!(places(text), places(&uk[key]), "{key}");
        }
    }

    #[test]
    fn chooses_language() {
        for (var, locale, lang) in [
            (Some("uk"), Some("en_US.UTF-8"), Lang::Uk),
            (Some("en"), Some("uk_UA.UTF-8"), Lang::En),
            (None, Some("uk_UA.UTF-8"), Lang::Uk),
            (None, Some("uk"), Lang::Uk),
            (None, Some("ukx"), Lang::En),
            (Some("de"), Some("uk_UA"), Lang::Uk),
            (None, None, Lang::En),
        ] {
            assert_eq!(choose(var, locale), lang, "{var:?} {locale:?}");
        }
    }

    #[test]
    fn knows_keys() {
        assert_eq!(known("not_built"), Some("not_built"));
        assert_eq!(known("nope"), None);
    }

    fn en(code: &str, name: &'static str, value: &str) -> String {
        text(Lang::En, code, &vec![(name, value.to_string())])
    }

    #[test]
    fn fills_places_safely() {
        let quoted = en("bad_place", "folder", "/a'b");
        assert!(
            quoted.starts_with(r"'/a'\''b' cannot be a sandbox"),
            "{quoted}"
        );
        assert!(en("bad_place", "folder", "/100%25").contains("/100%"));
        assert!(!en("bad_place", "folder", "/100%25").contains("%25"));
        // `net_failed` has both `{reason}` and `'{folder}'`.
        let both = text(
            Lang::En,
            "net_failed",
            &vec![("reason", "{folder}".into()), ("folder", "/f".into())],
        );
        assert!(both.contains(": {folder}."), "{both}");
        assert!(both.contains("'/f'"), "{both}");
        assert!(en("net_failed", "reason", "\x1b").contains(r"\x1b"));
        assert!(text(Lang::En, "net_failed", &vec![]).contains("{reason}"));
        assert_eq!(text(Lang::En, "x\n", &vec![]), r"x\x0a");
    }
}
