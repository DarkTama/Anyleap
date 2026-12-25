//! File names that arrive from a phone are untrusted. Whatever comes, a name is made that
//! Windows accepts: a file is never refused because of its name.

/// Longest name kept, in UTF-16 units (Windows counts units, and a path is limited too).
const MAX_UNITS: usize = 150;
/// The longest extension kept when a long name is cut.
const MAX_EXT_UNITS: usize = 20;

const RESERVED: [&str; 4] = ["CON", "PRN", "AUX", "NUL"];

fn units(s: &str) -> usize {
    s.encode_utf16().count()
}

fn is_reserved(stem: &str) -> bool {
    let up = stem.trim_end_matches([' ', '.']).to_ascii_uppercase();
    let numbered = (up.starts_with("COM") || up.starts_with("LPT"))
        && up.len() == 4
        && matches!(up.as_bytes()[3], b'1'..=b'9');
    RESERVED.contains(&up.as_str()) || numbered
}

/// Cut `s` to at most `max` UTF-16 units, at a character boundary.
fn cut(s: &str, max: usize) -> String {
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        used += c.len_utf16();
        if used > max {
            break;
        }
        out.push(c);
    }
    out
}

/// The last path segment of `raw` as a name that is safe to create on Windows.
pub fn safe_name(raw: &str) -> String {
    let last = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let replaced: String = last
        .chars()
        .map(|c| {
            if c.is_control() || "<>:\"|?*".contains(c) {
                '_'
            } else {
                c
            }
        })
        .collect();
    // Windows drops trailing dots and spaces, which would make two names one.
    let trimmed = replaced.trim_end_matches([' ', '.']).trim_start();
    let mut name = if trimmed.is_empty() {
        "file".to_string()
    } else {
        trimmed.to_string()
    };
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 && units(&name[i..]) <= MAX_EXT_UNITS => {
            (name[..i].to_string(), name[i..].to_string())
        }
        _ => (name.clone(), String::new()),
    };
    if is_reserved(stem.split('.').next().unwrap_or("")) {
        name = format!("_{stem}{ext}");
    }
    if units(&name) > MAX_UNITS {
        let (stem, ext) = match name.rfind('.') {
            Some(i) if i > 0 && units(&name[i..]) <= MAX_EXT_UNITS => {
                (name[..i].to_string(), name[i..].to_string())
            }
            _ => (name.clone(), String::new()),
        };
        let room = MAX_UNITS.saturating_sub(units(&ext));
        let stem = cut(&stem, room);
        // Cutting can leave a trailing dot or space.
        let stem = stem.trim_end_matches([' ', '.']);
        name = format!("{stem}{ext}");
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_the_last_segment_of_any_separator() {
        assert_eq!(safe_name("a/b/c.txt"), "c.txt");
        assert_eq!(safe_name(r"C:\x\y\z.png"), "z.png");
        assert_eq!(safe_name("../../etc/passwd"), "passwd");
        assert_eq!(safe_name("dir/"), "file");
        assert_eq!(safe_name(".."), "file");
        assert_eq!(safe_name(""), "file");
    }

    #[test]
    fn replaces_what_windows_does_not_allow() {
        assert_eq!(safe_name("a<b>c:d\"e|f?g*h.txt"), "a_b_c_d_e_f_g_h.txt");
        assert_eq!(safe_name("tab\there.txt"), "tab_here.txt");
        assert_eq!(safe_name("stream.txt:hidden"), "stream.txt_hidden");
    }

    #[test]
    fn trailing_dots_and_spaces_go() {
        assert_eq!(safe_name("report.. "), "report");
        assert_eq!(safe_name("a. . "), "a");
        assert_eq!(safe_name("..."), "file");
        assert_eq!(safe_name("   "), "file");
    }

    #[test]
    fn reserved_names_are_made_safe_with_or_without_extension() {
        assert_eq!(safe_name("CON"), "_CON");
        assert_eq!(safe_name("nul.txt"), "_nul.txt");
        assert_eq!(safe_name("com1.tar.gz"), "_com1.tar.gz");
        assert_eq!(safe_name("LPT9.log"), "_LPT9.log");
        assert_eq!(safe_name("console.txt"), "console.txt");
        assert_eq!(safe_name("COM0"), "COM0");
    }

    #[test]
    fn a_long_name_is_cut_before_the_extension() {
        let long = format!("{}.jpeg", "x".repeat(300));
        let name = safe_name(&long);
        assert!(name.ends_with(".jpeg"), "{name}");
        assert_eq!(units(&name), MAX_UNITS);
        let emoji = format!("{}.mp4", "🎞".repeat(200));
        let name = safe_name(&emoji);
        assert!(name.ends_with(".mp4"));
        assert!(units(&name) <= MAX_UNITS);
        // A long "extension" is not one: the whole name is cut.
        let odd = format!("a.{}", "y".repeat(300));
        assert!(units(&safe_name(&odd)) <= MAX_UNITS);
    }

    #[test]
    fn a_name_that_is_fine_is_not_touched() {
        assert_eq!(safe_name("IMG 01 (2).jpg"), "IMG 01 (2).jpg");
        assert_eq!(safe_name(".gitignore"), ".gitignore");
    }
}
