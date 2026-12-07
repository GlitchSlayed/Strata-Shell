//! GNOME Shell 51.1 relative timestamps for notification history.
use gio::glib;
use std::ffi::{CString, c_char};

const DOMAIN: &str = "strata-notifications";

pub fn bind_catalog() {
    // These libintl functions are provided by libc on Linux. Gettext copies their arguments.
    unsafe extern "C" {
        fn bindtextdomain(domain: *const c_char, path: *const c_char) -> *mut c_char;
        fn bind_textdomain_codeset(domain: *const c_char, codeset: *const c_char) -> *mut c_char;
    }
    if let Some(dir) = crate::session_data::bundled_dir()
        && let Ok(path) = CString::new(dir.join("locale").as_os_str().as_encoded_bytes())
    {
        unsafe {
            bindtextdomain(c"strata-notifications".as_ptr(), path.as_ptr());
            bind_textdomain_codeset(c"strata-notifications".as_ptr(), c"UTF-8".as_ptr());
        }
    }
}

pub fn label(seconds: i64) -> String {
    let minutes = seconds.max(0) / 60;
    let hours = minutes / 60;
    let days = hours / 24;
    let (count, singular, plural) = match (minutes, hours, days) {
        (0..5, _, _) => return glib::dgettext(Some(DOMAIN), "Just now").into(),
        (_, 0, _) => (minutes, "%d minute ago", "%d minutes ago"),
        (_, _, 0) => (hours, "%d hour ago", "%d hours ago"),
        (_, _, 1) => return glib::dgettext(Some(DOMAIN), "Yesterday").into(),
        (_, _, 2..15) => (days, "%d day ago", "%d days ago"),
        (_, _, 15..56) => (days / 7, "%d week ago", "%d weeks ago"),
        (_, _, 56..364) => (days / 30, "%d month ago", "%d months ago"),
        _ => (days / 364, "%d year ago", "%d years ago"),
    };
    let n = count.try_into().unwrap_or(libc::c_ulong::MAX);
    let pattern = glib::dngettext(Some(DOMAIN), singular, plural, n);
    if pattern.contains("%Id") {
        // GNOME’s Persian catalog requests the locale’s alternative decimal digits.
        let mut buf = [0u8; 96];
        let written = unsafe {
            libc::snprintf(
                buf.as_mut_ptr().cast(),
                buf.len(),
                c"%Illd".as_ptr(),
                count as libc::c_longlong,
            )
        };
        if let Ok(len) = usize::try_from(written)
            && let Some(digits) = buf.get(..len)
            && let Ok(digits) = std::str::from_utf8(digits)
        {
            return pattern.replace("%Id", digits);
        }
        return pattern.replace("%Id", &count.to_string());
    }
    pattern.replace("%d", &count.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[ignore = "requires Arabic, Persian and Polish system locales"]
    fn plural_forms_and_alternative_digits() {
        // Each locale needs a fresh process because gettext and LC_CTYPE are process-wide.
        if let Ok(locale) = std::env::var("STRATA_TEST_TIME_LOCALE") {
            unsafe {
                assert!(!libc::setlocale(libc::LC_ALL, c"".as_ptr()).is_null());
            }
            bind_catalog();
            let day = 86400;
            match locale.as_str() {
                "ar_EG.utf8" => {
                    assert_eq!(label(15 * day), "منذ أسبوعين");
                    assert_eq!(label(21 * day), "منذ 3 أسابيع");
                }
                "fa_IR" => assert!(label(21 * day).contains("۳")),
                "pl_PL.utf8" => {
                    assert_eq!(label(21 * day), "3 tygodnie temu");
                    assert_eq!(label(35 * day), "5 tygodni temu");
                }
                _ => panic!("unexpected test locale"),
            }
            return;
        }
        for locale in ["ar_EG.utf8", "fa_IR", "pl_PL.utf8"] {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--ignored",
                    "--exact",
                    "notification_time::tests::plural_forms_and_alternative_digits",
                ])
                .env("STRATA_TEST_TIME_LOCALE", locale)
                .env("LC_ALL", locale)
                .env_remove("LANGUAGE")
                .status()
                .unwrap();
            assert!(status.success(), "{locale}");
        }
    }

    #[test]
    fn thresholds_follow_gnome_shell() {
        for (seconds, expected) in [
            (-1, "Just now"),
            (299, "Just now"),
            (300, "5 minutes ago"),
            (3599, "59 minutes ago"),
            (3600, "1 hour ago"),
            (86399, "23 hours ago"),
            (86400, "Yesterday"),
            (2 * 86400, "2 days ago"),
            (14 * 86400, "14 days ago"),
            (15 * 86400, "2 weeks ago"),
            (56 * 86400, "1 month ago"),
            (364 * 86400, "1 year ago"),
            (728 * 86400, "2 years ago"),
        ] {
            assert_eq!(label(seconds), expected);
        }
    }
}
