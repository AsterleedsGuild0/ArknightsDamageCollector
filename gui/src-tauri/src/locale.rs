//! The system's preferred UI languages, most preferred first, which "Follow system" detects from.
//! The WebView's `navigator.languages` is not enough: WebKitGTK exposes only the first language.

/// Language tags such as `zh-CN` (Windows) or `zh_CN` (Linux); the frontend's `detectLocale`
/// reads either separator. Empty if the system names none.
#[cfg(all(unix, not(target_os = "macos")))]
pub fn preferred() -> Vec<String> {
    from_env(|name| std::env::var(name).ok())
}

/// gettext's order: the colon-separated `LANGUAGE` list, which gettext ignores under the C or
/// POSIX locale, then the locale itself from the first of `LC_ALL`, `LC_MESSAGES` and `LANG`.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn from_env(var: impl Fn(&str) -> Option<String>) -> Vec<String> {
    let var = |name: &str| var(name).filter(|value| !value.is_empty());
    let locale = var("LC_ALL")
        .or_else(|| var("LC_MESSAGES"))
        .or_else(|| var("LANG"));
    let mut tags = Vec::new();
    if let Some(locale) = &locale
        && !matches!(language(locale), "C" | "POSIX")
        && let Some(list) = var("LANGUAGE")
    {
        tags.extend(
            list.split(':')
                .map(language)
                .filter(|tag| !tag.is_empty())
                .map(str::to_owned),
        );
    }
    tags.extend(locale.as_deref().map(|locale| language(locale).to_owned()));
    tags
}

/// A POSIX locale without its codeset and modifier: `zh_CN.UTF-8@euro` → `zh_CN`.
#[cfg(any(all(unix, not(target_os = "macos")), test))]
fn language(locale: &str) -> &str {
    locale.split(['.', '@']).next().unwrap_or(locale)
}

#[cfg(target_os = "macos")]
pub fn preferred() -> Vec<String> {
    std::process::Command::new("/usr/bin/defaults")
        .args(["read", "-g", "AppleLanguages"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .map(|output| apple_languages(&String::from_utf8_lossy(&output.stdout)))
        .unwrap_or_default()
}

#[cfg(any(target_os = "macos", test))]
fn apple_languages(text: &str) -> Vec<String> {
    text.split([',', '(', ')', '\n'])
        .map(|value| {
            let trimmed = value.trim().trim_matches('"');
            trimmed.split('@').next().unwrap_or(trimmed)
        })
        .filter(|value| {
            !value.is_empty()
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        })
        .map(str::to_owned)
        .collect()
}

/// The user's Windows display languages, the list the overlay's `text::system` reads too.
#[cfg(windows)]
pub fn preferred() -> Vec<String> {
    use std::ptr::null_mut;
    use windows_sys::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
    let (mut count, mut length) = (0u32, 0u32);
    // SAFETY: A null buffer asks for the length, in characters, of the NUL-separated list.
    if unsafe {
        GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, null_mut(), &mut length)
    } == 0
    {
        return Vec::new();
    }
    let mut names = vec![0u16; length as usize];
    // SAFETY: `names` holds `length` characters.
    if unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            names.as_mut_ptr(),
            &mut length,
        )
    } == 0
    {
        return Vec::new();
    }
    String::from_utf16_lossy(&names)
        .split('\0')
        .filter(|name| !name.is_empty())
        .map(str::to_owned)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_macos_preferred_languages_in_order() {
        assert_eq!(
            apple_languages("(\n    \"zh-Hans-CN\",\n    en-CN\n)"),
            ["zh-Hans-CN", "en-CN"]
        );
        assert_eq!(
            apple_languages(
                "(\n    \"zh-Hans-CN@calendar=gregorian\",\n    \"en-US@rg=cnzzzz\"\n)"
            ),
            ["zh-Hans-CN", "en-US"]
        );
        assert!(apple_languages("()").is_empty());
    }

    fn env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        }
    }

    #[test]
    fn lists_languages_in_gettext_order() {
        // A Japanese desktop with Simplified Chinese second.
        let vars = [("LANGUAGE", "ja:zh_CN"), ("LANG", "ja_JP.UTF-8")];
        assert_eq!(from_env(env(&vars)), ["ja", "zh_CN", "ja_JP"]);
        // A Chinese desktop on an English locale, common on GNOME: LANGUAGE comes before it.
        let vars = [("LANGUAGE", "zh_CN:en"), ("LANG", "en_US.UTF-8")];
        assert_eq!(from_env(env(&vars)), ["zh_CN", "en", "en_US"]);
        // LC_ALL wins over LC_MESSAGES and LANG; codeset and modifier are dropped.
        let vars = [
            ("LC_ALL", "zh_CN.GB18030@pinyin"),
            ("LC_MESSAGES", "en_US.UTF-8"),
            ("LANG", "de_DE.UTF-8"),
        ];
        assert_eq!(from_env(env(&vars)), ["zh_CN"]);
        // gettext ignores LANGUAGE under the C locale, and without any locale.
        assert_eq!(
            from_env(env(&[("LANGUAGE", "zh_CN"), ("LANG", "C.UTF-8")])),
            ["C"]
        );
        assert!(from_env(env(&[("LANGUAGE", "zh_CN")])).is_empty());
        assert!(from_env(env(&[("LANG", "")])).is_empty());
    }
}
