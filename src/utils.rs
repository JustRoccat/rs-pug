pub fn natural_compare(a: &str, b: &str) -> std::cmp::Ordering {
    let mut a_chars = a.chars().peekable();
    let mut b_chars = b.chars().peekable();
    loop {
        match (a_chars.peek(), b_chars.peek()) {
            (Some(&a_char), Some(&b_char)) => {
                if a_char.is_ascii_digit() && b_char.is_ascii_digit() {
                    let mut a_digits = String::new();
                    while let Some(&c) = a_chars.peek() {
                        if !c.is_ascii_digit() {
                            break;
                        }
                        a_digits.push(c);
                        a_chars.next();
                    }
                    let mut b_digits = String::new();
                    while let Some(&c) = b_chars.peek() {
                        if !c.is_ascii_digit() {
                            break;
                        }
                        b_digits.push(c);
                        b_chars.next();
                    }
                    // compare by significant length, then lexicographically: no overflow at any run length
                    let a_trim = a_digits.trim_start_matches('0');
                    let b_trim = b_digits.trim_start_matches('0');
                    let ord = a_trim
                        .len()
                        .cmp(&b_trim.len())
                        .then_with(|| a_trim.cmp(b_trim));
                    if ord != std::cmp::Ordering::Equal {
                        return ord;
                    }
                } else {
                    if a_char != b_char {
                        return a_char.cmp(&b_char);
                    }
                    a_chars.next();
                    b_chars.next();
                }
            }
            (None, Some(_)) => return std::cmp::Ordering::Less,
            (Some(_), None) => return std::cmp::Ordering::Greater,
            (None, None) => return std::cmp::Ordering::Equal,
        }
    }
}
pub fn is_local_song_id(id: &str) -> bool {
    (id.contains('/') || id.contains('\\'))
        && !id.starts_with("http://")
        && !id.starts_with("https://")
}

pub const AUDIO_EXTENSIONS: &[&str] = &["mp3", "flac", "wav", "ogg", "opus", "m4a"];
pub fn expand_tilde(path: &str) -> String {
    if path != "~" && !path.starts_with("~/") {
        return path.to_owned();
    }
    match std::env::var("HOME") {
        Ok(home) => format!("{home}{}", &path[1..]),
        Err(_) => path.to_owned(),
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn audio_extensions_cover_common_lossy_and_lossless() {
        for ext in ["mp3", "flac", "wav", "ogg", "opus", "m4a"] {
            assert!(AUDIO_EXTENSIONS.contains(&ext), "missing {ext}");
        }
    }
    #[test]
    fn expand_tilde_leaves_plain_paths_alone() {
        assert_eq!(expand_tilde("/home/you/Music"), "/home/you/Music");
        assert_eq!(expand_tilde("relative/dir"), "relative/dir");
        assert_eq!(expand_tilde("~Music"), "~Music");
        assert_eq!(expand_tilde("~other/Music"), "~other/Music");
    }
    #[test]
    fn natural_compare_handles_huge_digit_runs() {
        assert_eq!(
            natural_compare("a10000000000000000000000002", "a10000000000000000000000010"),
            std::cmp::Ordering::Less
        );
        assert_eq!(
            natural_compare("a10000000000000000000000010", "a10000000000000000000000002"),
            std::cmp::Ordering::Greater
        );
        assert_eq!(
            natural_compare("track01", "track1"),
            std::cmp::Ordering::Equal
        );
        assert_eq!(
            natural_compare("track2", "track10"),
            std::cmp::Ordering::Less
        );
    }
    #[test]
    fn expand_tilde_resolves_home_prefix() {
        let dir = tempfile::tempdir().unwrap();
        let key = "HOME";
        let old = std::env::var(key).ok();
        unsafe {
            std::env::set_var(key, dir.path());
        }
        assert_eq!(
            expand_tilde("~/Music"),
            format!("{}/Music", dir.path().display())
        );
        unsafe {
            match old {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
    }
}
