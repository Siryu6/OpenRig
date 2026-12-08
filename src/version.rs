//! Version numbers, compared the same way everywhere: app releases
//! (updates) and the packages of the plugin catalog (store, plugins
//! shipped with the app).

/// True if `candidate` is a newer version than `current`: dotted numbers
/// compared one by one (`0.10.0` > `0.9.1`, `4.5` = `4.5.0`), a `v`
/// prefix and build metadata (`+…`) ignored, a pre-release before its
/// release (`1.0.0-rc.1` < `1.0.0`). A version that is not numbers (a
/// development build, `0dc5263-dirty`) is never newer, nor older.
pub fn is_newer(candidate: &str, current: &str) -> bool {
    match (parse(candidate), parse(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}

/// A version in the order of semantic versioning: its numbers (trailing
/// zeros dropped, so `4.5` = `4.5.0`), then a release after its
/// pre-releases, pre-releases by their identifiers (numbers before words,
/// numbers by value)
type Version = (Vec<u64>, bool, Vec<(u64, String)>);

fn parse(v: &str) -> Option<Version> {
    let v = v.trim();
    let v = v.strip_prefix('v').unwrap_or(v);
    let v = v.split('+').next()?;
    let (core, pre) = match v.split_once('-') {
        Some((core, pre)) => (core, Some(pre)),
        None => (v, None),
    };
    let mut numbers = core
        .split('.')
        .map(|p| p.parse::<u64>().ok())
        .collect::<Option<Vec<u64>>>()?;
    while numbers.last() == Some(&0) {
        numbers.pop();
    }
    let identifiers = pre
        .unwrap_or_default()
        .split('.')
        .filter(|i| !i.is_empty())
        .map(|i| match i.parse::<u64>() {
            Ok(n) => (n, String::new()),
            Err(_) => (u64::MAX, i.to_string()),
        })
        .collect();
    Some((numbers, pre.is_none(), identifiers))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert!(is_newer("0.2.0", "0.1.9"));
        assert!(is_newer("v1.0.0", "0.9.0"));
        assert!(is_newer("0.10.0", "0.9.1"));
        assert!(is_newer("4.5.1", "4.5"));
        assert!(!is_newer("4.5", "4.5.0"));
        assert!(!is_newer("4.5.0", "4.5"));
        assert!(is_newer("1.0.0", "1.0.0-rc.1"));
        assert!(!is_newer("1.0.0-rc.1", "1.0.0"));
        assert!(is_newer("1.0.0-rc.10", "1.0.0-rc.2"));
        assert!(is_newer("1.0.0-rc.1", "1.0.0-alpha"));
        assert!(!is_newer("1.0.0+build.2", "1.0.0"));
        assert!(!is_newer("0.1.0", "0.1.0"));
        assert!(!is_newer("0.1.0", "0.2.0"));
        // A development version is never compared
        assert!(!is_newer("0.2.0", "0dc5263-dirty"));
        assert!(!is_newer("garbage", "0.1.0"));
        assert!(!is_newer("0.3.0", "latest"));
    }
}
