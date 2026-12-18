//! What each error code means: one text per code, in `errors/<code>.md`
//! (a title, what's wrong, an example, how to fix it). `oxeon explain`
//! prints them, and the website's error index is made of them. A test
//! checks that every code the compiler gives has one, and that its
//! examples give that code and compile once fixed.

/// Each code with its explanation, in order.
pub const EXPLANATIONS: &[(&str, &str)] = &[
    ("E0004", include_str!("../errors/E0004.md")),
    ("E0005", include_str!("../errors/E0005.md")),
    ("E0040", include_str!("../errors/E0040.md")),
    ("E0054", include_str!("../errors/E0054.md")),
    ("E0061", include_str!("../errors/E0061.md")),
    ("E0063", include_str!("../errors/E0063.md")),
    ("E0106", include_str!("../errors/E0106.md")),
    ("E0107", include_str!("../errors/E0107.md")),
    ("E0133", include_str!("../errors/E0133.md")),
    ("E0184", include_str!("../errors/E0184.md")),
    ("E0204", include_str!("../errors/E0204.md")),
    ("E0255", include_str!("../errors/E0255.md")),
    ("E0271", include_str!("../errors/E0271.md")),
    ("E0277", include_str!("../errors/E0277.md")),
    ("E0282", include_str!("../errors/E0282.md")),
    ("E0284", include_str!("../errors/E0284.md")),
    ("E0308", include_str!("../errors/E0308.md")),
    ("E0317", include_str!("../errors/E0317.md")),
    ("E0366", include_str!("../errors/E0366.md")),
    ("E0367", include_str!("../errors/E0367.md")),
    ("E0369", include_str!("../errors/E0369.md")),
    ("E0373", include_str!("../errors/E0373.md")),
    ("E0381", include_str!("../errors/E0381.md")),
    ("E0382", include_str!("../errors/E0382.md")),
    ("E0384", include_str!("../errors/E0384.md")),
    ("E0390", include_str!("../errors/E0390.md")),
    ("E0408", include_str!("../errors/E0408.md")),
    ("E0412", include_str!("../errors/E0412.md")),
    ("E0423", include_str!("../errors/E0423.md")),
    ("E0425", include_str!("../errors/E0425.md")),
    ("E0428", include_str!("../errors/E0428.md")),
    ("E0432", include_str!("../errors/E0432.md")),
    ("E0433", include_str!("../errors/E0433.md")),
    ("E0435", include_str!("../errors/E0435.md")),
    ("E0451", include_str!("../errors/E0451.md")),
    ("E0499", include_str!("../errors/E0499.md")),
    ("E0500", include_str!("../errors/E0500.md")),
    ("E0501", include_str!("../errors/E0501.md")),
    ("E0502", include_str!("../errors/E0502.md")),
    ("E0503", include_str!("../errors/E0503.md")),
    ("E0505", include_str!("../errors/E0505.md")),
    ("E0506", include_str!("../errors/E0506.md")),
    ("E0507", include_str!("../errors/E0507.md")),
    ("E0509", include_str!("../errors/E0509.md")),
    ("E0515", include_str!("../errors/E0515.md")),
    ("E0521", include_str!("../errors/E0521.md")),
    ("E0525", include_str!("../errors/E0525.md")),
    ("E0532", include_str!("../errors/E0532.md")),
    ("E0560", include_str!("../errors/E0560.md")),
    ("E0593", include_str!("../errors/E0593.md")),
    ("E0594", include_str!("../errors/E0594.md")),
    ("E0596", include_str!("../errors/E0596.md")),
    ("E0597", include_str!("../errors/E0597.md")),
    ("E0599", include_str!("../errors/E0599.md")),
    ("E0603", include_str!("../errors/E0603.md")),
    ("E0604", include_str!("../errors/E0604.md")),
    ("E0605", include_str!("../errors/E0605.md")),
    ("E0606", include_str!("../errors/E0606.md")),
    ("E0607", include_str!("../errors/E0607.md")),
    ("E0609", include_str!("../errors/E0609.md")),
    ("E0616", include_str!("../errors/E0616.md")),
    ("E0618", include_str!("../errors/E0618.md")),
    ("E0631", include_str!("../errors/E0631.md")),
    ("E0635", include_str!("../errors/E0635.md")),
    ("E0658", include_str!("../errors/E0658.md")),
    ("E0689", include_str!("../errors/E0689.md")),
    ("E0716", include_str!("../errors/E0716.md")),
];

/// The explanation of `code` (`E0308`, or `0308`), if it has one.
pub fn explanation(code: &str) -> Option<&'static str> {
    let code = code.trim();
    let code = if code.starts_with('E') || code.starts_with('e') {
        code[1..].to_owned()
    } else {
        code.to_owned()
    };
    EXPLANATIONS
        .iter()
        .find(|(c, _)| c[1..] == code)
        .map(|(_, text)| *text)
}

#[cfg(test)]
mod tests {
    /// Every file in `errors/` is listed, and every one listed is there.
    #[test]
    fn every_explanation_is_listed() {
        let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/errors");
        let mut files: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| {
                e.file_name()
                    .to_string_lossy()
                    .trim_end_matches(".md")
                    .to_owned()
            })
            .collect();
        files.sort();
        let listed: Vec<&str> = super::EXPLANATIONS.iter().map(|(c, _)| *c).collect();
        assert_eq!(files, listed);
        for (code, text) in super::EXPLANATIONS {
            assert!(text.starts_with(&format!("# {code}: ")), "{code}");
        }
        assert!(super::explanation("E0308").is_some());
        assert!(super::explanation("0308").is_some());
        // (Made here: a test scans the sources for the codes given.)
        assert!(super::explanation(&format!("E{}", 9999)).is_none());
    }
}
